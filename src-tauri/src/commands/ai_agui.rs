//! Unified ColimaUI AG-UI v1.0 Agent Streamer (`gap-agui`).
//!
//! Routes every AI Chat turn through three ordered stages:
//! 1. **Slash Command 0-token Fast-Path** (`/ps`, `/instances`, `/mode`, `/status`, `/health`,
//!    `/diagnose`, `/logs`, `/clear`) — executes deterministically in <20ms via GAP.
//! 2. **System-1 `gap.decide` Intent Fast-Path** (0 output tokens, 120ms budget) — resolves clear
//!    operational intents directly through `ColimaGapGateway` (Cedar + W3C VC receipt).
//! 3. **LLM Agent Fallback** — enriches context with resolved `@mentions` and streams completion
//!    deltas from `ai_chat::stream_chat_to_channel` as canonical `TEXT_MESSAGE_CONTENT` frames.
//!
//! Mutating operations honor `Ask` (read-only preview) vs `Act` (`AgUiInterrupt` with
//! human-readable `diffLines` + `dry_run` / `approve` / `deny` resume).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use gap_agui::{AgUiEvent, AgUiInterrupt, RunOutcome};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::commands::agent_loop::{HeadlessChatRequest, resolve_ai_config};
use crate::commands::ai_chat::{AiChatRequest, AiStreamEvent, ChatMessage, stream_chat_to_channel};
use crate::commands::s1_offload::{
    S1IntentVerdict, build_pre_routed_ops_block, classify_chat_intent, is_fast_tier_in_cooldown,
    is_prompt_injection_suspected, record_fast_tier_failure, should_route_to_fast_llm,
};
use crate::gap::{
    ColimaGapGateway, GapExecuteRequest, GapExecuteResponse, active_gateway, try_active_gateway,
};

const MAX_PENDING_INTERRUPTS: usize = 128;
const MAX_MENTIONS_RESOLVED: usize = 4;
const MAX_MENTION_CHARS: usize = 2000;
const DEFAULT_LOG_LINES: u32 = 40;

fn default_thread_id() -> String {
    crate::commands::ai_chat::DEFAULT_CONVERSATION_ID.to_string()
}

/// Interactive resource mention attached to an AI chat turn (`@container:...`, `@instance:...`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgUiMention {
    pub kind: String,
    pub id: String,
    pub label: String,
}

/// Permission mode for a unified AG-UI run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentMode {
    Ask,
    Act,
}

impl AgentMode {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("act") => Self::Act,
            _ => Self::Ask,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Act => "act",
        }
    }
}

/// Unified AG-UI v1.0 run request accepted by `ai_agent_stream` IPC and `POST /api/ai/agui`.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgUiRunRequest {
    #[serde(default = "default_thread_id")]
    pub thread_id: String,
    #[serde(default)]
    pub run_id: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub mentions: Vec<AgUiMention>,
    #[serde(default)]
    pub context_snapshot: Option<String>,
    #[serde(default)]
    pub history: Vec<ChatMessage>,
    /// When true, client-hosted chat emits `CUSTOM("escalate_to_llm")` after Stage 2 misses so
    /// the caller can run its full multi-round tool-calling loop with S1 pre-routed ops & tier.
    #[serde(default)]
    pub defer_llm_to_client: bool,
}

// INV-15: never print raw API keys in Debug logs or panic formatting.
impl std::fmt::Debug for AgUiRunRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgUiRunRequest")
            .field("thread_id", &self.thread_id)
            .field("run_id", &self.run_id)
            .field("prompt_len", &self.prompt.len())
            .field("mode", &self.mode)
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field(
                "api_key",
                &self
                    .api_key
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|_| "[REDACTED]"),
            )
            .field("endpoint", &self.endpoint)
            .field("mentions_count", &self.mentions.len())
            .field("has_context_snapshot", &self.context_snapshot.is_some())
            .field("history_len", &self.history.len())
            .finish()
    }
}

/// Resolution sent to any waiting interrupt listener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterruptResolution {
    Approve,
    Deny,
}

struct PendingInterrupt {
    run_id: String,
    thread_id: String,
    operation: String,
    args: Value,
    title: String,
    summary: String,
    safety: String,
    diff_lines: Vec<String>,
    dry_run_supported: bool,
    created_at_ms: u64,
    notify_tx: Option<oneshot::Sender<InterruptResolution>>,
}

static PENDING_INTERRUPTS: OnceLock<Mutex<HashMap<String, PendingInterrupt>>> = OnceLock::new();

fn interrupts_map() -> &'static Mutex<HashMap<String, PendingInterrupt>> {
    PENDING_INTERRUPTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn store_pending_interrupt(interrupt_id: String, entry: PendingInterrupt) {
    let mut map = interrupts_map().lock().unwrap_or_else(|e| e.into_inner());
    let oldest_key = if map.len() >= MAX_PENDING_INTERRUPTS {
        map.iter()
            .min_by_key(|(_, v)| v.created_at_ms)
            .map(|(k, _)| k.clone())
    } else {
        None
    };
    if let Some(key) = oldest_key {
        map.remove(&key);
    }
    map.insert(interrupt_id, entry);
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SlashCommand {
    Ps { all: bool },
    Instances,
    ModeStatus,
    ModeSwitch { target_mode: String, profile: String },
    Status,
    Diagnose,
    Logs { container: String, lines: u32 },
    LogsUsage,
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FastOp {
    ListContainers { all: bool },
    ListInstances,
    ModeStatus { profile: String },
    ModeSwitch { target_mode: String, profile: String },
    Status,
    Diagnose,
    Logs { container: String, lines: u32 },
    LogsUsage,
    Clear,
}

fn normalize_container_mode(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "min" | "minimum" | "minimal" => Some("minimum"),
        "norm" | "normal" | "standard" | "default" => Some("normal"),
        "max" | "maximum" | "power" => Some("maximum"),
        _ => None,
    }
}

fn is_safe_identifier(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
}

fn parse_slash_command(prompt: &str) -> Option<SlashCommand> {
    let trimmed = prompt.trim();
    if !trimmed.starts_with('/') {
        return None;
    }
    let mut parts = trimmed.split_whitespace();
    let cmd = parts.next()?.to_ascii_lowercase();
    match cmd.as_str() {
        "/ps" => {
            let arg = parts.next().map(str::to_ascii_lowercase);
            let all = !matches!(arg.as_deref(), Some("running" | "up"));
            Some(SlashCommand::Ps { all })
        }
        "/instances" => Some(SlashCommand::Instances),
        "/mode" => {
            let arg = parts.next();
            let profile = parts
                .next()
                .filter(|s| is_safe_identifier(s))
                .unwrap_or("default")
                .to_string();
            match arg.map(str::to_ascii_lowercase).as_deref() {
                None | Some("status") => Some(SlashCommand::ModeStatus),
                Some(raw) => normalize_container_mode(raw).map(|target| SlashCommand::ModeSwitch {
                    target_mode: target.to_string(),
                    profile,
                }),
            }
        }
        "/status" | "/health" => Some(SlashCommand::Status),
        "/diagnose" => Some(SlashCommand::Diagnose),
        "/logs" => {
            let Some(container) = parts.next() else {
                return Some(SlashCommand::LogsUsage);
            };
            let lines = parts
                .next()
                .and_then(|n| n.parse::<u32>().ok())
                .map_or(DEFAULT_LOG_LINES, |n| n.clamp(1, 500));
            if is_safe_identifier(container) {
                Some(SlashCommand::Logs {
                    container: container.to_string(),
                    lines,
                })
            } else {
                Some(SlashCommand::LogsUsage)
            }
        }
        "/clear" => Some(SlashCommand::Clear),
        _ => None,
    }
}

impl SlashCommand {
    fn into_fast_op(self) -> FastOp {
        match self {
            Self::Ps { all } => FastOp::ListContainers { all },
            Self::Instances => FastOp::ListInstances,
            Self::ModeStatus => FastOp::ModeStatus {
                profile: "default".to_string(),
            },
            Self::ModeSwitch {
                target_mode,
                profile,
            } => FastOp::ModeSwitch {
                target_mode,
                profile,
            },
            Self::Status => FastOp::Status,
            Self::Diagnose => FastOp::Diagnose,
            Self::Logs { container, lines } => FastOp::Logs { container, lines },
            Self::LogsUsage => FastOp::LogsUsage,
            Self::Clear => FastOp::Clear,
        }
    }
}

fn s1_intent_to_fast_op(choice: &str) -> Option<FastOp> {
    match choice {
        "list_containers" => Some(FastOp::ListContainers { all: true }),
        "list_instances" => Some(FastOp::ListInstances),
        "mode_status" => Some(FastOp::ModeStatus {
            profile: "default".to_string(),
        }),
        "mode_minimum" => Some(FastOp::ModeSwitch {
            target_mode: "minimum".to_string(),
            profile: "default".to_string(),
        }),
        "mode_normal" => Some(FastOp::ModeSwitch {
            target_mode: "normal".to_string(),
            profile: "default".to_string(),
        }),
        "mode_maximum" => Some(FastOp::ModeSwitch {
            target_mode: "maximum".to_string(),
            profile: "default".to_string(),
        }),
        "health_status" => Some(FastOp::Status),
        "diagnose" => Some(FastOp::Diagnose),
        _ => None,
    }
}

#[async_trait]
trait GapOpRunner: Send + Sync {
    async fn execute(&self, req: GapExecuteRequest) -> GapExecuteResponse;
    async fn classify_intent(&self, prompt: &str) -> Option<S1IntentVerdict>;
    async fn pre_route_ops(&self, prompt: &str) -> (String, Vec<String>);
}

struct LiveGapRunner {
    gateway: Option<Arc<ColimaGapGateway>>,
}

#[async_trait]
impl GapOpRunner for LiveGapRunner {
    async fn execute(&self, req: GapExecuteRequest) -> GapExecuteResponse {
        let gw_res = match &self.gateway {
            Some(gw) => Ok(Arc::clone(gw)),
            None => active_gateway().await,
        };
        match gw_res {
            Ok(gw) => gw.execute_local(req).await,
            Err(message) => GapExecuteResponse {
                data: None,
                errors: vec![crate::gap::GapErrorView {
                    message,
                    code: Some("GAP_UNAVAILABLE".to_string()),
                    extensions: None,
                }],
                extensions: None,
            },
        }
    }

    async fn classify_intent(&self, prompt: &str) -> Option<S1IntentVerdict> {
        let gw = match &self.gateway {
            Some(gw) => Arc::clone(gw),
            None => try_active_gateway()?,
        };
        classify_chat_intent(gw.as_ref(), prompt).await
    }

    async fn pre_route_ops(&self, prompt: &str) -> (String, Vec<String>) {
        let gw = match &self.gateway {
            Some(gw) => Arc::clone(gw),
            None => match try_active_gateway() {
                Some(gw) => gw,
                None => return (String::new(), Vec::new()),
            },
        };
        build_pre_routed_ops_block(gw.as_ref(), prompt, 5).await
    }
}

fn gap_input_vars(input: Value) -> Map<String, Value> {
    let mut vars = Map::new();
    vars.insert("input".to_string(), input);
    vars
}

fn extract_op_data<'a>(resp: &'a GapExecuteResponse, op: &str) -> Option<&'a Value> {
    resp.data
        .as_ref()
        .and_then(|d| d.get(op))
        .and_then(|p| p.get("data"))
}

fn extract_receipt_id(resp: &GapExecuteResponse) -> Option<String> {
    let ext = resp.extensions.as_ref()?;
    ext.get("executionReceipt")
        .or_else(|| ext.get("receipt"))
        .and_then(|r| r.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn first_error_message(resp: &GapExecuteResponse) -> Option<String> {
    resp.errors.first().map(|e| e.message.clone())
}

fn str_list(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
}

fn build_mode_diff_lines(preview: Option<&Value>, target_mode: &str) -> Vec<String> {
    let Some(plan) = preview else {
        return vec![format!("~ Switch container mode -> {target_mode}")];
    };
    let current = plan
        .get("currentMode")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let mut lines = vec![format!("~ Mode: {current} -> {target_mode}")];

    let to_stop = str_list(plan.get("toStop"));
    if !to_stop.is_empty() {
        lines.push(format!("- Stop: {}", to_stop.join(", ")));
    }
    let to_start = str_list(plan.get("toStart"));
    if !to_start.is_empty() {
        lines.push(format!("+ Start: {}", to_start.join(", ")));
    }
    let unchanged = str_list(plan.get("unchanged"));
    if !unchanged.is_empty() {
        lines.push(format!("= Keep: {}", unchanged.join(", ")));
    }
    let missing = str_list(plan.get("missing"));
    if !missing.is_empty() {
        lines.push(format!("! Missing: {}", missing.join(", ")));
    }
    let vm_changed = plan
        .get("vmResourceChange")
        .filter(|vm| vm.get("willChange").and_then(Value::as_bool) == Some(true));
    if let Some(vm) = vm_changed {
        let cur_cpu = vm.get("currentCpu").and_then(Value::as_u64).unwrap_or(0);
        let cur_mem = vm
            .get("currentMemoryGib")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let tgt_cpu = vm.get("targetCpu").and_then(Value::as_u64).unwrap_or(0);
        let tgt_mem = vm
            .get("targetMemoryGib")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        lines.push(format!(
            "~ VM: {cur_cpu}C/{cur_mem}G -> {tgt_cpu}C/{tgt_mem}G"
        ));
    }
    if plan.get("needsInit").and_then(Value::as_bool) == Some(true) {
        lines.push(format!(
            "! Mode '{target_mode}' is not initialized yet (dry-run or approval will confirm plan)"
        ));
    }
    lines
}

fn format_containers_markdown(data: Option<&Value>, all: bool) -> String {
    let Some(arr) = data.and_then(Value::as_array) else {
        return "No container data returned by GAP.".to_string();
    };
    let filtered: Vec<&Value> = arr
        .iter()
        .filter(|c| {
            if all {
                return true;
            }
            let st = c
                .get("State")
                .or_else(|| c.get("state"))
                .and_then(Value::as_str)
                .unwrap_or("");
            st.eq_ignore_ascii_case("running")
        })
        .collect();

    if filtered.is_empty() {
        return if all {
            "No Docker containers found.".to_string()
        } else {
            "No running Docker containers found.".to_string()
        };
    }

    let running = filtered
        .iter()
        .filter(|c| {
            c.get("State")
                .or_else(|| c.get("state"))
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("running"))
        })
        .count();

    let mut out = format!("**Containers** ({running} running / {} total)\n", filtered.len());
    for c in filtered.iter().take(30) {
        let name = c
            .get("Names")
            .or_else(|| c.get("names"))
            .and_then(|v| match v {
                Value::String(s) => Some(s.trim_start_matches('/').to_string()),
                Value::Array(a) => a
                    .first()
                    .and_then(Value::as_str)
                    .map(|s| s.trim_start_matches('/').to_string()),
                _ => None,
            })
            .unwrap_or_else(|| "unnamed".to_string());
        let image = c
            .get("Image")
            .or_else(|| c.get("image"))
            .and_then(Value::as_str)
            .unwrap_or("-");
        let state = c
            .get("State")
            .or_else(|| c.get("state"))
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let status = c
            .get("Status")
            .or_else(|| c.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let icon = if state.eq_ignore_ascii_case("running") {
            "●"
        } else {
            "○"
        };
        out.push_str(&format!("\n- {icon} `{name}` ({image}) — **{state}** {status}"));
    }
    if filtered.len() > 30 {
        out.push_str(&format!("\n\n_...and {} more._", filtered.len() - 30));
    }
    out
}

fn format_instances_markdown(data: Option<&Value>) -> String {
    let Some(arr) = data.and_then(Value::as_array) else {
        return "No Colima instance data returned.".to_string();
    };
    if arr.is_empty() {
        return "No Colima VM instances configured.".to_string();
    }
    let mut out = format!("**Colima Instances** ({})\n", arr.len());
    for inst in arr {
        let name = inst.get("name").and_then(Value::as_str).unwrap_or("default");
        let status = inst
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let cpus = inst.get("cpus").and_then(Value::as_u64).unwrap_or(0);
        let mem = inst.get("memory").and_then(Value::as_u64).unwrap_or(0);
        let runtime = inst
            .get("runtime")
            .and_then(Value::as_str)
            .unwrap_or("docker");
        let mem_gib = if mem > 1024 * 1024 {
            mem / (1024 * 1024 * 1024)
        } else {
            mem
        };
        out.push_str(&format!(
            "\n- `{name}` — **{status}** · {cpus}C / {mem_gib}G · {runtime}"
        ));
    }
    out
}

fn format_mode_status_markdown(data: Option<&Value>) -> String {
    let Some(obj) = data.and_then(Value::as_object) else {
        return "Container modes status is currently unavailable.".to_string();
    };
    let profile = obj.get("profile").and_then(Value::as_str).unwrap_or("default");
    let active = obj
        .get("activeMode")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let in_sync = obj.get("inSync").and_then(Value::as_bool).unwrap_or(false);
    let live = obj
        .get("liveRunningCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let sync_label = if in_sync { "in sync" } else { "drift detected" };

    let mut out = format!(
        "**Container Mode** (`{profile}`): **{active}** · {live} running ({sync_label})\n"
    );
    if let Some(modes) = obj.get("modes").and_then(Value::as_array) {
        for m in modes {
            let name = m.get("mode").and_then(Value::as_str).unwrap_or("-");
            let saved = m.get("savedCount").and_then(Value::as_u64).unwrap_or(0);
            let init = m.get("initialized").and_then(Value::as_bool).unwrap_or(false);
            let marker = if name == active { " (active)" } else { "" };
            let init_label = if init {
                format!("{saved} saved")
            } else {
                "not initialized".to_string()
            };
            out.push_str(&format!("\n- `{name}`{marker}: {init_label}"));
        }
    }
    out
}

fn format_health_markdown(gap_status: Option<&Value>, sup_health: Option<&Value>) -> String {
    let mut out = String::from("**System & Gateway Health**\n");
    if let Some(gs) = gap_status {
        let ver = gs
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or("2.2.0");
        let ops = gs
            .get("operationCount")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let branches = gs.get("branchCount").and_then(Value::as_u64).unwrap_or(0);
        let receipts = gs.get("receiptCount").and_then(Value::as_u64).unwrap_or(0);
        out.push_str(&format!(
            "\n- **GAP v{ver}**: {branches} branches · {ops} ops · {receipts} receipts"
        ));
    }
    if let Some(sh) = sup_health {
        if let Some(workers) = sh
            .get("supervisor")
            .and_then(|s| s.get("workers"))
            .and_then(Value::as_array)
        {
            let healthy = workers
                .iter()
                .filter(|w| {
                    w.get("state")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.eq_ignore_ascii_case("running"))
                })
                .count();
            out.push_str(&format!(
                "\n- **OTP Supervisor**: {healthy}/{} workers running",
                workers.len()
            ));
        }
        if let Some(ring) = sh.get("eventRing") {
            let published = ring.get("published").and_then(Value::as_u64).unwrap_or(0);
            let cap = ring.get("capacity").and_then(Value::as_u64).unwrap_or(0);
            out.push_str(&format!(
                "\n- **Event Ring**: {published} published (capacity {cap})"
            ));
        }
        if let Some(cbs) = sh.get("circuitBreakers") {
            let count_slice = |arr: &[Value]| {
                let open = arr
                    .iter()
                    .filter(|b| {
                        b.get("state")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.eq_ignore_ascii_case("closed"))
                    })
                    .count();
                (arr.len(), open)
            };
            let (total, open) = if let Some(services) = cbs.get("services").and_then(Value::as_array)
            {
                count_slice(services)
            } else {
                match cbs {
                    Value::Array(arr) => count_slice(arr),
                    Value::Object(map) => (
                        map.len(),
                        map.values()
                            .filter(|b| {
                                b.get("state")
                                    .and_then(Value::as_str)
                                    .is_some_and(|s| !s.eq_ignore_ascii_case("closed"))
                            })
                            .count(),
                    ),
                    _ => (0, 0),
                }
            };
            if total > 0 {
                out.push_str(&format!(
                    "\n- **Circuit Breakers**: {total} registered ({open} non-closed)"
                ));
            }
        }
    } else {
        out.push_str("\n- **OTP Supervisor**: awaiting runtime snapshot");
    }
    out
}

fn format_diagnose_markdown(diag: Option<&Value>, containers: Option<&Value>) -> String {
    let mut out = String::from("**Docker Diagnostics**\n");
    if let Some(d) = diag {
        let summary = serde_json::to_string_pretty(d).unwrap_or_else(|_| d.to_string());
        let clipped: String = summary.chars().take(1200).collect();
        out.push_str(&format!("\n```json\n{clipped}\n```"));
    } else {
        out.push_str("\n- Docker diagnostics payload unavailable.");
    }

    if let Some(arr) = containers.and_then(Value::as_array) {
        let stopped: Vec<String> = arr
            .iter()
            .filter(|c| {
                c.get("State")
                    .or_else(|| c.get("state"))
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.eq_ignore_ascii_case("running"))
            })
            .filter_map(|c| {
                c.get("Names")
                    .or_else(|| c.get("names"))
                    .and_then(|v| match v {
                        Value::String(s) => Some(s.trim_start_matches('/').to_string()),
                        Value::Array(a) => a
                            .first()
                            .and_then(Value::as_str)
                            .map(|s| s.trim_start_matches('/').to_string()),
                        _ => None,
                    })
            })
            .take(15)
            .collect();
        if stopped.is_empty() {
            out.push_str("\n\nNo stopped containers detected.");
        } else {
            out.push_str(&format!(
                "\n\n**Stopped containers ({})**: {}",
                stopped.len(),
                stopped.join(", ")
            ));
        }
    }
    out
}

async fn emit(tx: &mpsc::Sender<AgUiEvent>, ev: AgUiEvent) {
    let _ = tx.send(ev).await;
}

async fn emit_markdown_reply(tx: &mpsc::Sender<AgUiEvent>, msg_id: &str, text: &str) {
    emit(tx, AgUiEvent::text_message_start(msg_id, "assistant", Some(now_ms()))).await;
    emit(tx, AgUiEvent::text_message_content(msg_id, text, Some(now_ms()))).await;
    emit(tx, AgUiEvent::text_message_end(msg_id, Some(now_ms()))).await;
}

#[allow(clippy::too_many_arguments)]
async fn execute_fast_op(
    runner: &dyn GapOpRunner,
    op: FastOp,
    source: &str,
    s1_verdict: Option<&S1IntentVerdict>,
    mode: AgentMode,
    thread_id: &str,
    run_id: &str,
    started_at: Instant,
    tx: &mpsc::Sender<AgUiEvent>,
) {
    let step_name = format!("{source}_fast_path");
    let msg_id = format!("msg-{}", Uuid::now_v7());
    emit(tx, AgUiEvent::step_started(&step_name, Some(now_ms()))).await;

    let mut receipt_id: Option<String> = None;

    match op {
        FastOp::Clear => {
            emit(
                tx,
                AgUiEvent::custom("clear_chat", json!({ "threadId": thread_id }), Some(now_ms())),
            )
            .await;
            emit_markdown_reply(tx, &msg_id, "Conversation cleared.").await;
        }
        FastOp::LogsUsage => {
            emit_markdown_reply(
                tx,
                &msg_id,
                "Usage: `/logs <container-name-or-id> [lines]` (default: 40 lines).",
            )
            .await;
        }
        FastOp::ListContainers { all } => {
            let call_id = format!("tc-{}", Uuid::now_v7());
            emit(
                tx,
                AgUiEvent::tool_call_start(&call_id, "containers", Some(msg_id.clone()), Some(now_ms())),
            )
            .await;
            emit(
                tx,
                AgUiEvent::tool_call_args(&call_id, json!({ "all": all }).to_string(), Some(now_ms())),
            )
            .await;
            emit(tx, AgUiEvent::tool_call_end(&call_id, Some(now_ms()))).await;

            let resp = runner
                .execute(GapExecuteRequest {
                    query: "query Containers($input: JSON) { containers(input: $input) { ok data } }".to_string(),
                    variables: gap_input_vars(json!({ "all": all })),
                    include_receipt: true,
                    ..GapExecuteRequest::default()
                })
                .await;
            receipt_id = extract_receipt_id(&resp);
            let body = if let Some(err) = first_error_message(&resp) {
                emit(tx, AgUiEvent::tool_call_result(&msg_id, &call_id, &err, Some(now_ms()))).await;
                format!("Failed to list containers: {err}")
            } else {
                let data = extract_op_data(&resp, "containers");
                emit(
                    tx,
                    AgUiEvent::tool_call_result(
                        &msg_id,
                        &call_id,
                        serde_json::to_string(data.unwrap_or(&Value::Null)).unwrap_or_default(),
                        Some(now_ms()),
                    ),
                )
                .await;
                format_containers_markdown(data, all)
            };
            emit_markdown_reply(tx, &msg_id, &body).await;
        }
        FastOp::ListInstances => {
            let call_id = format!("tc-{}", Uuid::now_v7());
            emit(
                tx,
                AgUiEvent::tool_call_start(&call_id, "instances", Some(msg_id.clone()), Some(now_ms())),
            )
            .await;
            emit(tx, AgUiEvent::tool_call_end(&call_id, Some(now_ms()))).await;

            let resp = runner
                .execute(GapExecuteRequest {
                    query: "query { instances { ok data } }".to_string(),
                    include_receipt: true,
                    ..GapExecuteRequest::default()
                })
                .await;
            receipt_id = extract_receipt_id(&resp);
            let body = if let Some(err) = first_error_message(&resp) {
                emit(tx, AgUiEvent::tool_call_result(&msg_id, &call_id, &err, Some(now_ms()))).await;
                format!("Failed to list Colima instances: {err}")
            } else {
                let data = extract_op_data(&resp, "instances");
                emit(
                    tx,
                    AgUiEvent::tool_call_result(
                        &msg_id,
                        &call_id,
                        serde_json::to_string(data.unwrap_or(&Value::Null)).unwrap_or_default(),
                        Some(now_ms()),
                    ),
                )
                .await;
                format_instances_markdown(data)
            };
            emit_markdown_reply(tx, &msg_id, &body).await;
        }
        FastOp::ModeStatus { profile } => {
            let call_id = format!("tc-{}", Uuid::now_v7());
            emit(
                tx,
                AgUiEvent::tool_call_start(&call_id, "containerModes", Some(msg_id.clone()), Some(now_ms())),
            )
            .await;
            emit(
                tx,
                AgUiEvent::tool_call_args(&call_id, json!({ "profile": profile }).to_string(), Some(now_ms())),
            )
            .await;
            emit(tx, AgUiEvent::tool_call_end(&call_id, Some(now_ms()))).await;

            let resp = runner
                .execute(GapExecuteRequest {
                    query: "query ContainerModes($input: JSON) { containerModes(input: $input) { ok data } }".to_string(),
                    variables: gap_input_vars(json!({ "profile": profile })),
                    include_receipt: true,
                    ..GapExecuteRequest::default()
                })
                .await;
            receipt_id = extract_receipt_id(&resp);
            let body = if let Some(err) = first_error_message(&resp) {
                emit(tx, AgUiEvent::tool_call_result(&msg_id, &call_id, &err, Some(now_ms()))).await;
                format!("Failed to read container modes: {err}")
            } else {
                let data = extract_op_data(&resp, "containerModes");
                emit(
                    tx,
                    AgUiEvent::tool_call_result(
                        &msg_id,
                        &call_id,
                        serde_json::to_string(data.unwrap_or(&Value::Null)).unwrap_or_default(),
                        Some(now_ms()),
                    ),
                )
                .await;
                format_mode_status_markdown(data)
            };
            emit_markdown_reply(tx, &msg_id, &body).await;
        }
        FastOp::ModeSwitch {
            target_mode,
            profile,
        } => {
            let call_id = format!("tc-{}", Uuid::now_v7());
            let args = json!({ "profile": profile, "targetMode": target_mode });
            emit(
                tx,
                AgUiEvent::tool_call_start(
                    &call_id,
                    "previewContainerModeSwitch",
                    Some(msg_id.clone()),
                    Some(now_ms()),
                ),
            )
            .await;
            emit(tx, AgUiEvent::tool_call_args(&call_id, args.to_string(), Some(now_ms()))).await;
            emit(tx, AgUiEvent::tool_call_end(&call_id, Some(now_ms()))).await;

            let preview_resp = runner
                .execute(GapExecuteRequest {
                    query: "query PreviewMode($input: JSON) { previewContainerModeSwitch(input: $input) { ok data } }".to_string(),
                    variables: gap_input_vars(args.clone()),
                    include_receipt: true,
                    ..GapExecuteRequest::default()
                })
                .await;
            receipt_id = extract_receipt_id(&preview_resp);
            let preview_err = first_error_message(&preview_resp);
            let preview_data = extract_op_data(&preview_resp, "previewContainerModeSwitch");
            let diff_lines = build_mode_diff_lines(preview_data, &target_mode);
            let tool_payload = if let Some(ref err) = preview_err {
                err.clone()
            } else {
                serde_json::to_string(preview_data.unwrap_or(&Value::Null)).unwrap_or_default()
            };
            emit(
                tx,
                AgUiEvent::tool_call_result(&msg_id, &call_id, tool_payload, Some(now_ms())),
            )
            .await;

            if mode == AgentMode::Ask {
                let mut text = if let Some(err) = preview_err {
                    format!(
                        "**Read-only preview** (Ask mode): unable to compute exact container diff for `{profile}` -> **{target_mode}** ({err})."
                    )
                } else {
                    format!(
                        "**Read-only preview** (Ask mode): switching `{profile}` to **{target_mode}** mode would perform:"
                    )
                };
                text.push('\n');
                for line in &diff_lines {
                    text.push_str(&format!("\n- `{line}`"));
                }
                text.push_str(
                    "\n\nSwitch the toggle to **Act** mode to request approval and apply this change.",
                );
                emit_markdown_reply(tx, &msg_id, &text).await;
            } else {
                let interrupt_id = format!("intr-{}", Uuid::now_v7());
                let title = format!("Switch container mode to {target_mode}");
                let summary = format!(
                    "Review the container plan before switching profile '{profile}' to {target_mode} mode."
                );
                let payload = json!({
                    "title": title,
                    "summary": summary,
                    "safety": "REVERSIBLE",
                    "operation": "switchContainerMode",
                    "args": args,
                    "diffLines": diff_lines,
                    "dryRunSupported": true,
                });

                store_pending_interrupt(
                    interrupt_id.clone(),
                    PendingInterrupt {
                        run_id: run_id.to_string(),
                        thread_id: thread_id.to_string(),
                        operation: "switchContainerMode".to_string(),
                        args,
                        title,
                        summary,
                        safety: "REVERSIBLE".to_string(),
                        diff_lines: diff_lines.clone(),
                        dry_run_supported: true,
                        created_at_ms: now_ms(),
                        notify_tx: None,
                    },
                );

                let interrupt = AgUiInterrupt {
                    id: interrupt_id,
                    reason: "approval_required".to_string(),
                    payload,
                };
                emit(tx, AgUiEvent::step_finished(&step_name, Some(now_ms()))).await;
                let latency_ms = started_at.elapsed().as_millis() as u64;
                emit(
                    tx,
                    AgUiEvent::run_finished(
                        thread_id,
                        run_id,
                        RunOutcome::Interrupt {
                            interrupts: vec![interrupt],
                        },
                        Some(json!({
                            "source": source,
                            "latencyMs": latency_ms,
                            "outputTokens": 0,
                            "receiptId": receipt_id,
                            "s1Model": s1_verdict.map(|v| v.model.as_str()),
                            "s1Confidence": s1_verdict.map(|v| v.confidence),
                            "s1Margin": s1_verdict.map(|v| v.top2_margin),
                        })),
                        Some(now_ms()),
                    ),
                )
                .await;
                return;
            }
        }
        FastOp::Status => {
            let call_id = format!("tc-{}", Uuid::now_v7());
            emit(
                tx,
                AgUiEvent::tool_call_start(&call_id, "gapStatus", Some(msg_id.clone()), Some(now_ms())),
            )
            .await;
            emit(tx, AgUiEvent::tool_call_end(&call_id, Some(now_ms()))).await;

            let gs_resp = runner
                .execute(GapExecuteRequest {
                    query: "query { gapStatus { ok data } }".to_string(),
                    include_receipt: true,
                    ..GapExecuteRequest::default()
                })
                .await;
            let sh_resp = runner
                .execute(GapExecuteRequest {
                    query: "query { supervisorHealth { ok data } }".to_string(),
                    ..GapExecuteRequest::default()
                })
                .await;
            receipt_id = extract_receipt_id(&gs_resp);
            let gs_data = extract_op_data(&gs_resp, "gapStatus");
            let sh_data = if sh_resp.errors.is_empty() {
                extract_op_data(&sh_resp, "supervisorHealth")
            } else {
                None
            };
            let result_json = json!({
                "gapStatus": gs_data,
                "supervisorHealth": sh_data,
            });
            emit(
                tx,
                AgUiEvent::tool_call_result(&msg_id, &call_id, result_json.to_string(), Some(now_ms())),
            )
            .await;
            let body = format_health_markdown(gs_data, sh_data);
            emit_markdown_reply(tx, &msg_id, &body).await;
        }
        FastOp::Diagnose => {
            let call_id = format!("tc-{}", Uuid::now_v7());
            emit(
                tx,
                AgUiEvent::tool_call_start(&call_id, "dockerDiagnose", Some(msg_id.clone()), Some(now_ms())),
            )
            .await;
            emit(tx, AgUiEvent::tool_call_end(&call_id, Some(now_ms()))).await;

            let diag_resp = runner
                .execute(GapExecuteRequest {
                    query: "query { dockerDiagnose { ok data } }".to_string(),
                    include_receipt: true,
                    ..GapExecuteRequest::default()
                })
                .await;
            let ps_resp = runner
                .execute(GapExecuteRequest {
                    query: "query Containers($input: JSON) { containers(input: $input) { ok data } }".to_string(),
                    variables: gap_input_vars(json!({ "all": true })),
                    ..GapExecuteRequest::default()
                })
                .await;
            receipt_id = extract_receipt_id(&diag_resp);
            let diag_data = extract_op_data(&diag_resp, "dockerDiagnose");
            let ps_data = extract_op_data(&ps_resp, "containers");
            emit(
                tx,
                AgUiEvent::tool_call_result(
                    &msg_id,
                    &call_id,
                    json!({ "diagnose": diag_data, "containers": ps_data }).to_string(),
                    Some(now_ms()),
                ),
            )
            .await;
            let body = format_diagnose_markdown(diag_data, ps_data);
            emit_markdown_reply(tx, &msg_id, &body).await;
        }
        FastOp::Logs { container, lines } => {
            let call_id = format!("tc-{}", Uuid::now_v7());
            let args = json!({ "containerId": container, "lines": lines });
            emit(
                tx,
                AgUiEvent::tool_call_start(&call_id, "containerLogs", Some(msg_id.clone()), Some(now_ms())),
            )
            .await;
            emit(tx, AgUiEvent::tool_call_args(&call_id, args.to_string(), Some(now_ms()))).await;
            emit(tx, AgUiEvent::tool_call_end(&call_id, Some(now_ms()))).await;

            let resp = runner
                .execute(GapExecuteRequest {
                    query: "query Logs($input: JSON) { containerLogs(input: $input) { ok data } }".to_string(),
                    variables: gap_input_vars(args),
                    include_receipt: true,
                    ..GapExecuteRequest::default()
                })
                .await;
            receipt_id = extract_receipt_id(&resp);
            let body = if let Some(err) = first_error_message(&resp) {
                emit(tx, AgUiEvent::tool_call_result(&msg_id, &call_id, &err, Some(now_ms()))).await;
                format!("Failed to fetch logs for `{container}`: {err}")
            } else {
                let raw = extract_op_data(&resp, "containerLogs")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let redacted = crate::redact::redact(raw);
                let clipped: String = redacted.chars().take(4000).collect();
                emit(tx, AgUiEvent::tool_call_result(&msg_id, &call_id, &clipped, Some(now_ms()))).await;
                if clipped.trim().is_empty() {
                    format!("No log output returned for `{container}`.")
                } else {
                    format!("**Logs for `{container}`** (last {lines} lines)\n\n```\n{clipped}\n```")
                }
            };
            emit_markdown_reply(tx, &msg_id, &body).await;
        }
    }

    emit(tx, AgUiEvent::step_finished(&step_name, Some(now_ms()))).await;
    let latency_ms = started_at.elapsed().as_millis() as u64;
    emit(
        tx,
        AgUiEvent::run_finished(
            thread_id,
            run_id,
            RunOutcome::Success,
            Some(json!({
                "source": source,
                "latencyMs": latency_ms,
                "outputTokens": 0,
                "receiptId": receipt_id,
                "s1Model": s1_verdict.map(|v| v.model.as_str()),
                "s1Confidence": s1_verdict.map(|v| v.confidence),
                "s1Margin": s1_verdict.map(|v| v.top2_margin),
            })),
            Some(now_ms()),
        ),
    )
    .await;
}

async fn resolve_mentions_context(runner: &dyn GapOpRunner, mentions: &[AgUiMention]) -> String {
    let mut blocks = Vec::new();
    for mention in mentions.iter().take(MAX_MENTIONS_RESOLVED) {
        let kind = mention.kind.trim().to_ascii_lowercase();
        let id = mention.id.trim();
        if id.is_empty() || !is_safe_identifier(id) {
            continue;
        }
        match kind.as_str() {
            "container" => {
                let inspect = runner
                    .execute(GapExecuteRequest {
                        query: "query Inspect($input: JSON) { inspectContainer(input: $input) { ok data } }".to_string(),
                        variables: gap_input_vars(json!({ "containerId": id })),
                        ..GapExecuteRequest::default()
                    })
                    .await;
                let logs = runner
                    .execute(GapExecuteRequest {
                        query: "query Logs($input: JSON) { containerLogs(input: $input) { ok data } }".to_string(),
                        variables: gap_input_vars(json!({ "containerId": id, "lines": 20 })),
                        ..GapExecuteRequest::default()
                    })
                    .await;
                let inspect_str = extract_op_data(&inspect, "inspectContainer")
                    .and_then(Value::as_str)
                    .map_or_else(String::new, crate::redact::redact);
                let logs_str = extract_op_data(&logs, "containerLogs")
                    .and_then(Value::as_str)
                    .map_or_else(String::new, crate::redact::redact);
                let inspect_clip: String = inspect_str.chars().take(MAX_MENTION_CHARS / 2).collect();
                let logs_clip: String = logs_str.chars().take(MAX_MENTION_CHARS / 2).collect();
                blocks.push(format!(
                    "### @container:{id} ({})\nInspect:\n{inspect_clip}\nRecent Logs:\n{logs_clip}",
                    mention.label
                ));
            }
            "instance" => {
                let status = runner
                    .execute(GapExecuteRequest {
                        query: "query Inst($input: JSON) { instanceStatus(input: $input) { ok data } }".to_string(),
                        variables: gap_input_vars(json!({ "profile": id })),
                        ..GapExecuteRequest::default()
                    })
                    .await;
                let raw = extract_op_data(&status, "instanceStatus")
                    .map_or_else(String::new, |v| crate::redact::redact(&v.to_string()));
                let clipped: String = raw.chars().take(MAX_MENTION_CHARS).collect();
                blocks.push(format!(
                    "### @instance:{id} ({})\nStatus:\n{clipped}",
                    mention.label
                ));
            }
            "page" => {
                blocks.push(format!("### @page:{id} ({})", mention.label));
            }
            _ => {}
        }
    }
    blocks.join("\n\n")
}

fn load_settings_readonly() -> HashMap<String, String> {
    let Some(db_mutex) = crate::commands::ai_chat::ensure_knowledge_bank_initialized() else {
        return HashMap::new();
    };
    let conn = db_mutex.lock().unwrap_or_else(|e| e.into_inner());
    let mut map = HashMap::new();
    let Ok(mut stmt) = conn.prepare("SELECT setting_key, setting_value FROM app_settings") else {
        return map;
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return map;
    };
    for (k, v) in rows.filter_map(Result::ok) {
        map.insert(k, v);
    }
    map
}

fn build_llm_messages(
    req: &AgUiRunRequest,
    mode: AgentMode,
    mention_ctx: &str,
    pre_routed_ops_block: &str,
) -> Vec<ChatMessage> {
    let mode_note = match mode {
        AgentMode::Ask => {
            "Mode: Ask (read-only). Do not claim to have mutated infrastructure; explain safe preview steps instead."
        }
        AgentMode::Act => {
            "Mode: Act. Provide concrete, reversible recommendations and summarize risk clearly."
        }
    };
    let mut sys = format!(
        "You are ColimaUI Assistant running inside the unified AG-UI v1.0 runtime. {mode_note}"
    );
    if !pre_routed_ops_block.trim().is_empty() {
        sys.push_str(&format!("\n\n{pre_routed_ops_block}"));
    }
    if let Some(ref snap) = req.context_snapshot {
        let trimmed = snap.trim();
        if !trimmed.is_empty() {
            let safe = crate::redact::redact(trimmed);
            let clipped: String = safe.chars().take(2000).collect();
            sys.push_str(&format!("\n\n<active_context>\n{clipped}\n</active_context>"));
        }
    }
    if !mention_ctx.is_empty() {
        sys.push_str(&format!("\n\n<mentioned_resources>\n{mention_ctx}\n</mentioned_resources>"));
    }

    let mut messages = vec![ChatMessage {
        role: "system".to_string(),
        content: sys,
    }];
    let history_slice = if req.history.len() > 20 {
        &req.history[req.history.len() - 20..]
    } else {
        &req.history[..]
    };
    for msg in history_slice {
        if msg.role == "user" || msg.role == "assistant" {
            messages.push(msg.clone());
        }
    }
    messages.push(ChatMessage {
        role: "user".to_string(),
        content: req.prompt.clone(),
    });
    messages
}

async fn run_agui_with_runner(
    req: AgUiRunRequest,
    runner: &dyn GapOpRunner,
    tx: mpsc::Sender<AgUiEvent>,
) {
    let started_at = Instant::now();
    let thread_id = if req.thread_id.trim().is_empty() {
        default_thread_id()
    } else {
        req.thread_id.trim().to_string()
    };
    let run_id = req
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("agui-{}", Uuid::now_v7()), str::to_owned);
    let mode = AgentMode::parse(req.mode.as_deref());

    emit(
        &tx,
        AgUiEvent::run_started(&thread_id, &run_id, None, Some(now_ms())),
    )
    .await;

    // Stage 1 — Instant Slash Command 0-token Fast-Path
    if let Some(cmd) = parse_slash_command(&req.prompt) {
        execute_fast_op(
            runner,
            cmd.into_fast_op(),
            "slash",
            None,
            mode,
            &thread_id,
            &run_id,
            started_at,
            &tx,
        )
        .await;
        return;
    }

    // Stage 2 — System-1 `gap.decide` Intent Fast-Path (0 output tokens)
    let trimmed_prompt = req.prompt.trim();
    let s1_verdict = if !trimmed_prompt.is_empty() {
        runner.classify_intent(trimmed_prompt).await
    } else {
        None
    };
    if let Some(ref verdict) = s1_verdict {
        if verdict.accepted {
            if let Some(op) = s1_intent_to_fast_op(&verdict.choice) {
                execute_fast_op(
                    runner,
                    op,
                    "s1-fast",
                    Some(verdict),
                    mode,
                    &thread_id,
                    &run_id,
                    started_at,
                    &tx,
                )
                .await;
                return;
            }
        }
    }

    // Stage 2.5 — Escalation Handoff (pre-routed ops + model-tier routing)
    let (pre_routed_ops_block, pre_routed_ops) = runner.pre_route_ops(trimmed_prompt).await;
    let settings = load_settings_readonly();
    let fast_model = settings
        .get("ai_fast_model")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let injection_suspected = is_prompt_injection_suspected(trimmed_prompt)
        || s1_verdict
            .as_ref()
            .is_some_and(|v| v.reject_reason == "injection_suspected");
    let use_fast_tier = fast_model.as_deref().is_some_and(|m| {
        !is_fast_tier_in_cooldown(m)
            && should_route_to_fast_llm(
                trimmed_prompt,
                s1_verdict.as_ref(),
                injection_suspected,
                true,
            )
    });
    let tier = if use_fast_tier { "fast" } else { "strong" };
    let recommended_model = if use_fast_tier {
        fast_model.clone()
    } else {
        None
    };

    if req.defer_llm_to_client {
        let reason = s1_verdict
            .as_ref()
            .map_or("s1_unavailable", |v| v.reject_reason.as_str());
        emit(
            &tx,
            AgUiEvent::custom(
                "escalate_to_llm",
                json!({
                    "reason": reason,
                    "s1Model": s1_verdict.as_ref().map(|v| v.model.as_str()),
                    "s1Choice": s1_verdict.as_ref().map(|v| v.choice.as_str()),
                    "s1Confidence": s1_verdict.as_ref().map(|v| v.confidence),
                    "s1Margin": s1_verdict.as_ref().map(|v| v.top2_margin),
                    "tier": tier,
                    "recommendedModel": recommended_model,
                    "preRoutedOpsBlock": pre_routed_ops_block,
                    "preRoutedOps": pre_routed_ops,
                    "injectionSuspected": injection_suspected,
                }),
                Some(now_ms()),
            ),
        )
        .await;
        let latency_ms = started_at.elapsed().as_millis() as u64;
        emit(
            &tx,
            AgUiEvent::run_finished(
                &thread_id,
                &run_id,
                RunOutcome::Success,
                Some(json!({
                    "source": "escalate",
                    "tier": tier,
                    "latencyMs": latency_ms,
                    "outputTokens": 0,
                })),
                Some(now_ms()),
            ),
        )
        .await;
        return;
    }

    // Stage 3 — Headless LLM Agent Fallback with resolved `@mentions`, pre-routed ops & fast-tier
    emit(&tx, AgUiEvent::step_started("llm_stream", Some(now_ms()))).await;
    let mention_ctx = if req.mentions.is_empty() {
        String::new()
    } else {
        resolve_mentions_context(runner, &req.mentions).await
    };
    let resolved = resolve_ai_config(
        &HeadlessChatRequest {
            prompt: req.prompt.clone(),
            provider: req.provider.clone(),
            model: recommended_model.clone().or_else(|| req.model.clone()),
            allow_actions: mode == AgentMode::Act,
            session_id: Some(thread_id.clone()),
            mirror_ui: false,
        },
        &settings,
    );
    let api_key = req
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or(resolved.api_key, str::to_owned);
    let endpoint = req
        .endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or(resolved.endpoint, str::to_owned);

    let chat_req = AiChatRequest {
        provider: resolved.provider,
        model: resolved.model.clone(),
        api_key,
        messages: build_llm_messages(&req, mode, &mention_ctx, &pre_routed_ops_block),
        endpoint,
    };

    let (chunk_tx, mut chunk_rx) = mpsc::channel::<AiStreamEvent>(64);
    let stream_task = tokio::spawn(stream_chat_to_channel(chat_req, chunk_tx));

    let msg_id = format!("msg-{}", Uuid::now_v7());
    let mut started_text = false;
    let mut had_error = false;

    while let Some(ev) = chunk_rx.recv().await {
        match ev {
            AiStreamEvent::Chunk { text } => {
                if !started_text {
                    emit(
                        &tx,
                        AgUiEvent::text_message_start(&msg_id, "assistant", Some(now_ms())),
                    )
                    .await;
                    started_text = true;
                }
                emit(
                    &tx,
                    AgUiEvent::text_message_content(&msg_id, text, Some(now_ms())),
                )
                .await;
            }
            AiStreamEvent::Error { message } => {
                had_error = true;
                if use_fast_tier {
                    record_fast_tier_failure(&resolved.model);
                }
                if started_text {
                    emit(&tx, AgUiEvent::text_message_end(&msg_id, Some(now_ms()))).await;
                }
                emit(&tx, AgUiEvent::step_finished("llm_stream", Some(now_ms()))).await;
                emit(
                    &tx,
                    AgUiEvent::run_error(message, "LLM_ERROR", Some(now_ms())),
                )
                .await;
                break;
            }
            AiStreamEvent::Done => break,
        }
    }

    let _ = stream_task.await;
    if had_error {
        return;
    }

    if started_text {
        emit(&tx, AgUiEvent::text_message_end(&msg_id, Some(now_ms()))).await;
    }
    emit(&tx, AgUiEvent::step_finished("llm_stream", Some(now_ms()))).await;
    let latency_ms = started_at.elapsed().as_millis() as u64;
    emit(
        &tx,
        AgUiEvent::run_finished(
            &thread_id,
            &run_id,
            RunOutcome::Success,
            Some(json!({
                "source": "llm",
                "tier": tier,
                "model": resolved.model,
                "latencyMs": latency_ms,
            })),
            Some(now_ms()),
        ),
    )
    .await;
}

/// Execute a unified AG-UI v1.0 run bound to an explicit gateway when available.
pub async fn run_agui_stream_with_gateway(
    req: AgUiRunRequest,
    tx: mpsc::Sender<AgUiEvent>,
    gateway: Option<Arc<ColimaGapGateway>>,
) {
    let runner = LiveGapRunner { gateway };
    run_agui_with_runner(req, &runner, tx).await;
}

/// Execute a unified AG-UI v1.0 run and stream events into `tx`.
pub async fn run_agui_stream(req: AgUiRunRequest, tx: mpsc::Sender<AgUiEvent>) {
    run_agui_stream_with_gateway(req, tx, None).await;
}

async fn execute_interrupt_op(
    runner: &dyn GapOpRunner,
    operation: &str,
    args: &Value,
    dry_run: bool,
) -> GapExecuteResponse {
    match operation {
        "switchContainerMode" => {
            let mut input = args.clone();
            if let Some(obj) = input.as_object_mut() {
                obj.insert("dryRun".to_string(), Value::Bool(dry_run));
            }
            runner
                .execute(GapExecuteRequest {
                    query: "mutation SwitchMode($input: JSON) { switchContainerMode(input: $input) { ok data } }".to_string(),
                    variables: gap_input_vars(input),
                    dry_run,
                    include_receipt: !dry_run,
                    ..GapExecuteRequest::default()
                })
                .await
        }
        other => GapExecuteResponse {
            data: None,
            errors: vec![crate::gap::GapErrorView {
                message: format!("Unsupported pending interrupt operation: {other}"),
                code: Some("UNSUPPORTED_OPERATION".to_string()),
                extensions: None,
            }],
            extensions: None,
        },
    }
}

async fn resume_interrupt_with_runner(
    runner: &dyn GapOpRunner,
    run_id: &str,
    interrupt_id: &str,
    decision: &str,
) -> Result<Value, String> {
    let norm = decision.trim().to_ascii_lowercase();
    if !matches!(norm.as_str(), "approve" | "deny" | "dry_run") {
        return Err(format!(
            "Invalid resume decision '{decision}' (expected approve, deny, or dry_run)"
        ));
    }

    match norm.as_str() {
        "dry_run" => {
            let (operation, args, diff_lines, title, safety, dry_run_supported) = {
                let map = interrupts_map().lock().unwrap_or_else(|e| e.into_inner());
                let entry = map
                    .get(interrupt_id)
                    .ok_or_else(|| format!("Pending interrupt '{interrupt_id}' not found"))?;
                if entry.run_id != run_id {
                    return Err("Interrupt runId mismatch".to_string());
                }
                (
                    entry.operation.clone(),
                    entry.args.clone(),
                    entry.diff_lines.clone(),
                    entry.title.clone(),
                    entry.safety.clone(),
                    entry.dry_run_supported,
                )
            };

            if !dry_run_supported {
                return Err("Dry-run is not supported for this operation".to_string());
            }

            let resp = execute_interrupt_op(runner, &operation, &args, true).await;
            let ok = resp.errors.is_empty();
            let dry_output = if ok {
                extract_op_data(&resp, &operation)
                    .and_then(|v| serde_json::to_string_pretty(v).ok())
                    .unwrap_or_else(|| diff_lines.join("\n"))
            } else {
                first_error_message(&resp).unwrap_or_else(|| "Dry-run failed".to_string())
            };

            Ok(json!({
                "status": "dry_run",
                "runId": run_id,
                "interruptId": interrupt_id,
                "title": title,
                "safety": safety,
                "ok": ok,
                "diffLines": diff_lines,
                "dryRunOutput": dry_output,
            }))
        }
        "deny" => {
            let removed = {
                let mut map = interrupts_map().lock().unwrap_or_else(|e| e.into_inner());
                let matches_run = map
                    .get(interrupt_id)
                    .ok_or_else(|| format!("Pending interrupt '{interrupt_id}' not found"))?
                    .run_id
                    == run_id;
                if !matches_run {
                    return Err("Interrupt runId mismatch".to_string());
                }
                map.remove(interrupt_id)
            };
            if let Some(entry) = removed {
                let thread_id = entry.thread_id;
                if let Some(tx) = entry.notify_tx {
                    let _ = tx.send(InterruptResolution::Deny);
                }
                return Ok(json!({
                    "status": "denied",
                    "runId": run_id,
                    "threadId": thread_id,
                    "interruptId": interrupt_id,
                    "ok": true,
                    "message": "Action cancelled by user.",
                }));
            }
            Err(format!("Pending interrupt '{interrupt_id}' not found"))
        }
        "approve" => {
            let entry = {
                let mut map = interrupts_map().lock().unwrap_or_else(|e| e.into_inner());
                let matches_run = map
                    .get(interrupt_id)
                    .ok_or_else(|| format!("Pending interrupt '{interrupt_id}' not found"))?
                    .run_id
                    == run_id;
                if !matches_run {
                    return Err("Interrupt runId mismatch".to_string());
                }
                map.remove(interrupt_id)
                    .ok_or_else(|| format!("Pending interrupt '{interrupt_id}' not found"))?
            };

            let resp = execute_interrupt_op(runner, &entry.operation, &entry.args, false).await;
            let ok = resp.errors.is_empty();
            let receipt_id = extract_receipt_id(&resp);
            let data = extract_op_data(&resp, &entry.operation).cloned();
            let errors: Vec<String> = resp.errors.iter().map(|e| e.message.clone()).collect();
            if let Some(tx) = entry.notify_tx {
                let _ = tx.send(InterruptResolution::Approve);
            }

            Ok(json!({
                "status": "approved",
                "runId": run_id,
                "threadId": entry.thread_id,
                "interruptId": interrupt_id,
                "operation": entry.operation,
                "title": entry.title,
                "summary": entry.summary,
                "ok": ok,
                "data": data,
                "receiptId": receipt_id,
                "errors": errors,
            }))
        }
        _ => Err("Unsupported decision".to_string()),
    }
}

/// Resolve a pending `AgUiInterrupt` (`"approve" | "deny" | "dry_run"`).
pub async fn resume_interrupt(
    run_id: &str,
    interrupt_id: &str,
    decision: &str,
) -> Result<Value, String> {
    let runner = LiveGapRunner { gateway: None };
    resume_interrupt_with_runner(&runner, run_id, interrupt_id, decision).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use gap_agui::EventType;

    #[derive(Default)]
    struct MockGapRunner {
        queries: Mutex<Vec<(String, Map<String, Value>)>>,
        s1_verdict: Option<S1IntentVerdict>,
        pre_routed: Option<(String, Vec<String>)>,
    }

    #[async_trait]
    impl GapOpRunner for MockGapRunner {
        async fn execute(&self, req: GapExecuteRequest) -> GapExecuteResponse {
            self.queries
                .lock()
                .unwrap()
                .push((req.query.clone(), req.variables.clone()));

            if req.query.contains("containers(") {
                return GapExecuteResponse {
                    data: Some(json!({
                        "containers": {
                            "ok": true,
                            "data": [
                                { "Names": "/searxng", "Image": "searxng:latest", "State": "running", "Status": "Up 2h" },
                                { "Names": "/redis", "Image": "redis:7", "State": "exited", "Status": "Exited (0)" }
                            ]
                        }
                    })),
                    errors: Vec::new(),
                    extensions: Some(json!({ "executionReceipt": { "id": "rcpt-ps-1" } })),
                };
            }
            if req.query.contains("containerModes(") {
                return GapExecuteResponse {
                    data: Some(json!({
                        "containerModes": {
                            "ok": true,
                            "data": {
                                "profile": "default",
                                "activeMode": "normal",
                                "inSync": true,
                                "liveRunningCount": 2,
                                "modes": [
                                    { "mode": "minimum", "initialized": true, "savedCount": 1 },
                                    { "mode": "normal", "initialized": true, "savedCount": 2 }
                                ]
                            }
                        }
                    })),
                    errors: Vec::new(),
                    extensions: None,
                };
            }
            if req.query.contains("previewContainerModeSwitch") {
                return GapExecuteResponse {
                    data: Some(json!({
                        "previewContainerModeSwitch": {
                            "ok": true,
                            "data": {
                                "currentMode": "normal",
                                "targetMode": "minimum",
                                "toStop": ["redis"],
                                "toStart": [],
                                "unchanged": ["searxng"],
                                "missing": [],
                                "needsInit": false,
                                "vmResourceChange": {
                                    "willChange": true,
                                    "currentCpu": 8,
                                    "currentMemoryGib": 32,
                                    "targetCpu": 4,
                                    "targetMemoryGib": 16
                                }
                            }
                        }
                    })),
                    errors: Vec::new(),
                    extensions: None,
                };
            }
            if req.query.contains("switchContainerMode") {
                let dry = req
                    .variables
                    .get("input")
                    .and_then(|v| v.get("dryRun"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                return GapExecuteResponse {
                    data: Some(json!({
                        "switchContainerMode": {
                            "ok": true,
                            "data": { "dryRun": dry, "activeMode": "minimum", "stopped": ["redis"] }
                        }
                    })),
                    errors: Vec::new(),
                    extensions: Some(json!({ "executionReceipt": { "id": "rcpt-mode-1" } })),
                };
            }
            if req.query.contains("gapStatus") {
                return GapExecuteResponse {
                    data: Some(json!({
                        "gapStatus": {
                            "ok": true,
                            "data": { "protocolVersion": "2.2.0", "branchCount": 8, "operationCount": 321, "receiptCount": 5 }
                        }
                    })),
                    errors: Vec::new(),
                    extensions: None,
                };
            }
            if req.query.contains("supervisorHealth") {
                return GapExecuteResponse {
                    data: Some(json!({
                        "supervisorHealth": {
                            "ok": true,
                            "data": {
                                "supervisor": { "workers": [{ "name": "poller", "state": "running" }] },
                                "eventRing": { "published": 42, "capacity": 256 },
                                "circuitBreakers": {
                                    "engine": "gap-balance::Breaker",
                                    "services": [
                                        { "name": "docker", "state": "closed" },
                                        { "name": "colima", "state": "closed" },
                                        { "name": "kubectl", "state": "closed" },
                                        { "name": "trivy", "state": "open" },
                                        { "name": "ollama", "state": "closed" },
                                        { "name": "kind", "state": "closed" }
                                    ]
                                }
                            }
                        }
                    })),
                    errors: Vec::new(),
                    extensions: None,
                };
            }
            if req.query.contains("inspectContainer") {
                return GapExecuteResponse {
                    data: Some(json!({
                        "inspectContainer": { "ok": true, "data": "{\"Name\":\"/searxng\",\"State\":{\"Running\":true}}" }
                    })),
                    errors: Vec::new(),
                    extensions: None,
                };
            }
            if req.query.contains("containerLogs") {
                return GapExecuteResponse {
                    data: Some(json!({
                        "containerLogs": { "ok": true, "data": "INFO server listening on :8080" }
                    })),
                    errors: Vec::new(),
                    extensions: None,
                };
            }
            GapExecuteResponse::default()
        }

        async fn classify_intent(&self, _prompt: &str) -> Option<S1IntentVerdict> {
            self.s1_verdict.clone()
        }

        async fn pre_route_ops(&self, _prompt: &str) -> (String, Vec<String>) {
            self.pre_routed.clone().unwrap_or_default()
        }
    }

    async fn collect_events(req: AgUiRunRequest, runner: Arc<MockGapRunner>) -> Vec<AgUiEvent> {
        let (tx, mut rx) = mpsc::channel(64);
        run_agui_with_runner(req, runner.as_ref(), tx).await;
        let mut events = Vec::new();
        while let Some(ev) = rx.recv().await {
            events.push(ev);
        }
        events
    }

    #[tokio::test]
    async fn slash_ps_and_mode_status_and_status_emit_agui_zero_token_frames() {
        let runner = Arc::new(MockGapRunner::default());

        let ps_events = collect_events(
            AgUiRunRequest {
                thread_id: "t1".into(),
                prompt: "/ps".into(),
                ..Default::default()
            },
            Arc::clone(&runner),
        )
        .await;
        assert_eq!(ps_events.first().unwrap().event_type, EventType::RunStarted);
        assert!(ps_events.iter().any(|e| e.event_type == EventType::ToolCallStart && e.tool_call_name.as_deref() == Some("containers")));
        assert!(ps_events.iter().any(|e| e.event_type == EventType::ToolCallResult));
        let ps_text: String = ps_events
            .iter()
            .filter(|e| e.event_type == EventType::TextMessageContent)
            .filter_map(|e| e.delta.as_deref())
            .collect();
        assert!(ps_text.contains("searxng"));
        assert!(ps_text.contains("redis"));
        let fin = ps_events.last().unwrap();
        assert_eq!(fin.event_type, EventType::RunFinished);
        assert_eq!(fin.result.as_ref().unwrap()["source"], "slash");
        assert_eq!(fin.result.as_ref().unwrap()["outputTokens"], 0);
        assert_eq!(fin.result.as_ref().unwrap()["receiptId"], "rcpt-ps-1");

        let mode_events = collect_events(
            AgUiRunRequest {
                thread_id: "t1".into(),
                prompt: "/mode status".into(),
                ..Default::default()
            },
            Arc::clone(&runner),
        )
        .await;
        let mode_text: String = mode_events
            .iter()
            .filter(|e| e.event_type == EventType::TextMessageContent)
            .filter_map(|e| e.delta.as_deref())
            .collect();
        assert!(mode_text.contains("normal"));
        assert!(mode_text.contains("in sync"));

        let status_events = collect_events(
            AgUiRunRequest {
                thread_id: "t1".into(),
                prompt: "/status".into(),
                ..Default::default()
            },
            Arc::clone(&runner),
        )
        .await;
        let status_text: String = status_events
            .iter()
            .filter(|e| e.event_type == EventType::TextMessageContent)
            .filter_map(|e| e.delta.as_deref())
            .collect();
        assert!(status_text.contains("321 ops"));
        assert!(status_text.contains("1/1 workers running"));
        assert!(status_text.contains("42 published"));
        assert!(status_text.contains("6 registered (1 non-closed)"));
    }

    #[tokio::test]
    async fn ask_mode_blocks_mutation_and_returns_read_only_preview() {
        let runner = Arc::new(MockGapRunner::default());
        let events = collect_events(
            AgUiRunRequest {
                thread_id: "t-ask".into(),
                prompt: "/mode min".into(),
                mode: Some("ask".into()),
                ..Default::default()
            },
            runner,
        )
        .await;

        let fin = events.last().unwrap();
        assert_eq!(fin.event_type, EventType::RunFinished);
        assert_eq!(fin.outcome, Some(RunOutcome::Success));

        let text: String = events
            .iter()
            .filter(|e| e.event_type == EventType::TextMessageContent)
            .filter_map(|e| e.delta.as_deref())
            .collect();
        assert!(text.contains("Read-only preview"));
        assert!(text.contains("- Stop: redis"));
        assert!(text.contains("= Keep: searxng"));
        assert!(text.contains("VM: 8C/32G -> 4C/16G"));
    }

    #[tokio::test]
    async fn act_mode_emits_interrupt_and_resume_supports_dry_run_and_deny() {
        let runner = Arc::new(MockGapRunner {
            s1_verdict: Some(S1IntentVerdict {
                choice: "mode_minimum".to_string(),
                confidence: 0.92,
                top2_margin: 0.85,
                model: "laya:322m-multilingual-bf16".to_string(),
                router: "s1:ollama:laya:322m-multilingual-bf16".to_string(),
                latency_ms: 12,
                accepted: true,
                reject_reason: "accepted".to_string(),
            }),
            ..Default::default()
        });
        let run_id = format!("run-test-{}", Uuid::now_v7());
        let events = collect_events(
            AgUiRunRequest {
                thread_id: "t-act".into(),
                run_id: Some(run_id.clone()),
                prompt: "switch to minimum mode".into(),
                mode: Some("act".into()),
                ..Default::default()
            },
            Arc::clone(&runner),
        )
        .await;

        let fin = events.last().unwrap();
        assert_eq!(fin.event_type, EventType::RunFinished);
        assert_eq!(fin.result.as_ref().unwrap()["source"], "s1-fast");
        assert_eq!(fin.result.as_ref().unwrap()["outputTokens"], 0);

        let interrupt = match fin.outcome.as_ref().expect("outcome") {
            RunOutcome::Interrupt { interrupts } => interrupts.first().expect("interrupt").clone(),
            RunOutcome::Success => panic!("expected Interrupt in act mode"),
        };
        assert_eq!(interrupt.reason, "approval_required");
        assert_eq!(interrupt.payload["safety"], "REVERSIBLE");
        assert_eq!(interrupt.payload["dryRunSupported"], true);
        let diff_lines = interrupt.payload["diffLines"].as_array().expect("diffLines");
        assert!(diff_lines.iter().any(|v| v.as_str() == Some("- Stop: redis")));
        assert!(diff_lines.iter().any(|v| v.as_str() == Some("= Keep: searxng")));

        // dry_run keeps pending interrupt active for subsequent deny/approve
        let dry = resume_interrupt_with_runner(runner.as_ref(), &run_id, &interrupt.id, "dry_run")
            .await
            .expect("dry_run resume");
        assert_eq!(dry["status"], "dry_run");
        assert_eq!(dry["ok"], true);
        assert!(dry["dryRunOutput"].as_str().unwrap().contains("minimum"));

        // deny removes pending interrupt
        let denied = resume_interrupt_with_runner(runner.as_ref(), &run_id, &interrupt.id, "deny")
            .await
            .expect("deny resume");
        assert_eq!(denied["status"], "denied");
        assert!(
            resume_interrupt_with_runner(runner.as_ref(), &run_id, &interrupt.id, "deny")
                .await
                .is_err(),
            "denied interrupt must be removed"
        );
    }

    #[tokio::test]
    async fn mention_context_enrichment_fetches_inspect_and_logs() {
        let runner = Arc::new(MockGapRunner::default());
        let ctx = resolve_mentions_context(
            runner.as_ref(),
            &[
                AgUiMention {
                    kind: "container".into(),
                    id: "searxng".into(),
                    label: "searxng".into(),
                },
                AgUiMention {
                    kind: "page".into(),
                    id: "containers".into(),
                    label: "Containers".into(),
                },
            ],
        )
        .await;
        assert!(ctx.contains("@container:searxng"));
        assert!(ctx.contains("INFO server listening on :8080"));
        assert!(ctx.contains("@page:containers"));

        let debug_str = format!(
            "{:?}",
            AgUiRunRequest {
                api_key: Some("sk-super-secret-value".into()),
                prompt: "hello".into(),
                ..Default::default()
            }
        );
        assert!(!debug_str.contains("sk-super-secret-value"));
        assert!(debug_str.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn defer_llm_to_client_emits_escalate_to_llm_with_pre_routed_ops() {
        let runner = Arc::new(MockGapRunner {
            s1_verdict: Some(S1IntentVerdict {
                choice: "general_llm".to_string(),
                confidence: 0.91,
                top2_margin: 0.82,
                model: "laya:322m-multilingual-bf16".to_string(),
                router: "s1:ollama".to_string(),
                latency_ms: 15,
                accepted: false,
                reject_reason: "complex_prompt".to_string(),
            }),
            pre_routed: Some((
                "[S1_PRE_ROUTED_OPS]\n1. `dockerDiagnose` — Diagnose".to_string(),
                vec!["dockerDiagnose".to_string(), "containerLogs".to_string()],
            )),
            ..Default::default()
        });
        let events = collect_events(
            AgUiRunRequest {
                thread_id: "t-esc".into(),
                prompt: "tại sao container postgres bị crash exit 137?".into(),
                defer_llm_to_client: true,
                ..Default::default()
            },
            runner,
        )
        .await;

        let esc = events
            .iter()
            .find(|e| e.event_type == EventType::Custom && e.name.as_deref() == Some("escalate_to_llm"))
            .expect("escalate_to_llm event");
        let val = esc.value.as_ref().expect("value");
        assert_eq!(val["reason"], "complex_prompt");
        assert_eq!(val["tier"], "strong");
        assert_eq!(val["s1Model"], "laya:322m-multilingual-bf16");
        assert_eq!(val["preRoutedOps"][0], "dockerDiagnose");

        let fin = events.last().unwrap();
        assert_eq!(fin.result.as_ref().unwrap()["source"], "escalate");
    }
}
