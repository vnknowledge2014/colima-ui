//! Container Modes (`minimum` / `normal` / `maximum`) with last-used container state
//! persistence, sustainable container matching (name -> Compose labels -> container ID),
//! zero-downtime shared/pinned container retention, tier-aware RAM ordering, and optional
//! VM CPU/RAM linking (`colima.yaml` SSOT via `colima_config`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::join_all;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::commands::{
    activity, agent_loop, ai_chat, colima, colima_config, containers, knowledge_bank, system,
};
use crate::error::ColimaError;

const MAX_CONCURRENT_OPS: usize = 8;
const MODE_SWITCH_STOP_TIMEOUT_SECS: i32 = 3;
const AI_SUGGEST_TIMEOUT: Duration = Duration::from_secs(15);
const VM_READY_POLL_ATTEMPTS: usize = 65;
const VM_READY_POLL_INTERVAL: Duration = Duration::from_millis(150);

/// Named container runtime profile tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContainerMode {
    Minimum,
    Normal,
    Maximum,
}

impl ContainerMode {
    pub const ALL: [Self; 3] = [Self::Minimum, Self::Normal, Self::Maximum];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Minimum => "minimum",
            Self::Normal => "normal",
            Self::Maximum => "maximum",
        }
    }

    pub const fn rank(self) -> u8 {
        match self {
            Self::Minimum => 1,
            Self::Normal => 2,
            Self::Maximum => 3,
        }
    }

    pub fn parse(raw: &str) -> Result<Self, ColimaError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "minimum" | "min" | "minimal" => Ok(Self::Minimum),
            "normal" | "norm" | "standard" | "default" => Ok(Self::Normal),
            "maximum" | "max" | "power" => Ok(Self::Maximum),
            other => Err(ColimaError::validation(format!(
                "Invalid container mode `{other}` (expected minimum, normal, or maximum)"
            ))),
        }
    }
}

/// Optional VM CPU/RAM target bound to a container mode (Option 3.B).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VmModeResourceTarget {
    pub cpu: u32,
    pub memory_gib: u32,
}

/// Persisted identity of one container inside a mode snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeContainerEntry {
    pub name: String,
    #[serde(default)]
    pub last_id: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub compose_project: Option<String>,
    #[serde(default)]
    pub compose_service: Option<String>,
    #[serde(default = "default_running_state")]
    pub desired_state: String,
}

fn default_running_state() -> String {
    "running".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeSnapshotSummary {
    pub mode: ContainerMode,
    pub initialized: bool,
    pub saved_count: usize,
    pub containers: Vec<ModeContainerEntry>,
    pub updated_at: i64,
    pub source: String,
    pub vm_profile: VmModeResourceTarget,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VmResourceChangePlan {
    pub will_change: bool,
    pub current_cpu: u32,
    pub target_cpu: u32,
    pub current_memory_gib: u32,
    pub target_memory_gib: u32,
    pub requires_vm_restart: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerModesOverview {
    pub profile: String,
    pub active_mode: ContainerMode,
    pub auto_save: bool,
    pub confirm_before_switch: bool,
    pub link_vm_resources: bool,
    pub auto_restart_vm: bool,
    pub pinned_containers: Vec<String>,
    pub last_switched_at: i64,
    pub in_sync: bool,
    pub live_running_count: usize,
    pub unsaved_added: Vec<String>,
    pub unsaved_removed: Vec<String>,
    pub modes: Vec<ModeSnapshotSummary>,
    #[serde(default)]
    pub host_cpu: u32,
    #[serde(default)]
    pub host_memory_gib: u32,
    #[serde(default)]
    pub host_disk_free_gib: u32,
    #[serde(default)]
    pub host_arch: String,
    #[serde(default)]
    pub host_model: String,
    #[serde(default)]
    pub current_vm_cpu: Option<u32>,
    #[serde(default)]
    pub current_vm_memory_gib: Option<u32>,
}

/// Hardware-aware or AI-suggested VM CPU/RAM target for one container mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestedModeProfile {
    pub cpu: u32,
    pub memory_gib: u32,
    pub rationale: String,
}

/// Full AI / hardware-calibrated suggestion payload for Minimum / Normal / Maximum VM profiles.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeProfileSuggestion {
    pub profile: String,
    pub source: String,
    pub model: Option<String>,
    pub summary: String,
    pub host_cpu: u32,
    pub host_memory_gib: u32,
    pub host_disk_free_gib: u32,
    pub host_arch: String,
    pub host_model: String,
    pub simd_tier: String,
    pub current_vm_cpu: Option<u32>,
    pub current_vm_memory_gib: Option<u32>,
    pub modes: BTreeMap<String, SuggestedModeProfile>,
    pub fallback_reason: Option<String>,
    pub applied: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeSuggestOptions {
    #[serde(default)]
    pub use_ai: Option<bool>,
    #[serde(default)]
    pub apply: Option<bool>,
    #[serde(default)]
    pub enable_link_vm: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeSwitchPlan {
    pub current_mode: ContainerMode,
    pub target_mode: ContainerMode,
    pub needs_init: bool,
    pub to_start: Vec<String>,
    pub to_stop: Vec<String>,
    pub unchanged: Vec<String>,
    pub missing: Vec<String>,
    pub current_running: Vec<String>,
    pub all_existing: Vec<String>,
    pub vm_resource_change: Option<VmResourceChangePlan>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeSwitchOptions {
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub init_strategy: Option<String>,
    #[serde(default)]
    pub custom_names: Option<Vec<String>>,
    #[serde(default)]
    pub save_outgoing: Option<bool>,
    #[serde(default)]
    pub apply_vm_resources: Option<bool>,
    #[serde(default)]
    pub apply_vm_restart: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeSwitchResult {
    pub previous_mode: ContainerMode,
    pub active_mode: ContainerMode,
    pub needs_init: bool,
    pub dry_run: bool,
    pub started: Vec<String>,
    pub stopped: Vec<String>,
    pub unchanged: Vec<String>,
    pub missing: Vec<String>,
    pub failed: Vec<String>,
    pub vm_config_updated: bool,
    pub vm_restarted: bool,
    pub vm_restart_required: bool,
    pub plan: ModeSwitchPlan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview: Option<ContainerModesOverview>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeConfigPatch {
    pub auto_save: Option<bool>,
    pub confirm_before_switch: Option<bool>,
    pub link_vm_resources: Option<bool>,
    pub auto_restart_vm: Option<bool>,
    pub pinned_containers: Option<Vec<String>>,
    pub vm_profiles: Option<BTreeMap<String, VmModeResourceTarget>>,
}

#[derive(Debug, Clone)]
struct LiveContainer {
    id: String,
    name: String,
    image: String,
    state: String,
    status: String,
    compose_project: Option<String>,
    compose_service: Option<String>,
}

impl LiveContainer {
    fn is_running(&self) -> bool {
        self.state.eq_ignore_ascii_case("running")
            && !self.status.to_ascii_lowercase().contains("paused")
    }

    fn is_paused(&self) -> bool {
        self.state.eq_ignore_ascii_case("paused")
            || self.status.to_ascii_lowercase().contains("paused")
    }

    fn to_entry(&self) -> ModeContainerEntry {
        ModeContainerEntry {
            name: self.name.clone(),
            last_id: self.id.clone(),
            image: self.image.clone(),
            compose_project: self.compose_project.clone(),
            compose_service: self.compose_service.clone(),
            desired_state: "running".to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
struct ModeStateRow {
    active_mode: ContainerMode,
    auto_save: bool,
    confirm_before_switch: bool,
    link_vm_resources: bool,
    link_vm_explicit: bool,
    auto_restart_vm: bool,
    pinned_containers: Vec<String>,
    vm_profiles: BTreeMap<String, VmModeResourceTarget>,
    last_switched_at: i64,
}

#[derive(Debug, Clone)]
struct ModeSnapshotRow {
    containers: Vec<ModeContainerEntry>,
    updated_at: i64,
    source: String,
}

/// Initializes SQLite tables for Container Modes inside the shared `knowledge.db` WAL database.
pub fn init_tables(conn: &Connection) {
    let _ = conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS container_mode_snapshots (
            instance_profile TEXT NOT NULL,
            mode TEXT NOT NULL CHECK (mode IN ('minimum', 'normal', 'maximum')),
            containers_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL,
            source TEXT NOT NULL DEFAULT 'auto',
            PRIMARY KEY (instance_profile, mode)
        );

        CREATE TABLE IF NOT EXISTS container_mode_state (
            instance_profile TEXT PRIMARY KEY,
            active_mode TEXT NOT NULL DEFAULT 'normal' CHECK (active_mode IN ('minimum', 'normal', 'maximum')),
            auto_save INTEGER NOT NULL DEFAULT 1,
            confirm_before_switch INTEGER NOT NULL DEFAULT 0,
            link_vm_resources INTEGER NOT NULL DEFAULT 1,
            link_vm_explicit INTEGER NOT NULL DEFAULT 0,
            auto_restart_vm INTEGER NOT NULL DEFAULT 0,
            pinned_containers_json TEXT NOT NULL DEFAULT '[]',
            vm_profiles_json TEXT NOT NULL DEFAULT '{}',
            last_switched_at INTEGER NOT NULL DEFAULT 0
        );
        ",
    );
    // Idempotent upgrade for databases created before `link_vm_explicit` existed:
    // enable VM linking on legacy rows that never explicitly opted out.
    let _ = conn.execute(
        "ALTER TABLE container_mode_state ADD COLUMN link_vm_explicit INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "UPDATE container_mode_state SET link_vm_resources = 1 WHERE link_vm_explicit = 0 AND link_vm_resources = 0",
        [],
    );
}

fn ensure_tables_on(conn: &Connection) {
    init_tables(conn);
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn normalize_profile(profile: &str) -> Result<String, ColimaError> {
    let trimmed = profile.trim();
    let effective = if trimmed.is_empty() { "default" } else { trimmed };
    crate::validation::ensure_valid_profile(effective).map_err(ColimaError::validation)?;
    Ok(effective.to_owned())
}

pub fn normalize_container_name(raw: &str) -> String {
    raw.trim().trim_start_matches('/').to_owned()
}

/// Host-scaled default VM CPU/RAM recommendations for Minimum, Normal, and Maximum modes.
pub fn default_vm_profiles_for_host(host_cpu: u32, host_ram_gib: u32) -> BTreeMap<String, VmModeResourceTarget> {
    let cpu = host_cpu.max(2);
    let ram = host_ram_gib.max(4);
    let mut map = BTreeMap::new();
    map.insert(
        ContainerMode::Minimum.as_str().to_owned(),
        VmModeResourceTarget {
            cpu: (cpu / 4).clamp(1, cpu),
            memory_gib: (ram / 4).clamp(2, ram),
        },
    );
    map.insert(
        ContainerMode::Normal.as_str().to_owned(),
        VmModeResourceTarget {
            cpu: (cpu / 2).clamp(2, cpu),
            memory_gib: (ram / 2).clamp(4, ram),
        },
    );
    map.insert(
        ContainerMode::Maximum.as_str().to_owned(),
        VmModeResourceTarget {
            cpu: ((cpu * 3) / 4).clamp(2, cpu),
            memory_gib: ((ram * 3) / 4).clamp(4, ram),
        },
    );
    map
}

fn default_vm_profiles() -> BTreeMap<String, VmModeResourceTarget> {
    let specs = system::detect_host_specs();
    default_vm_profiles_for_host(specs.cpu_cores, specs.memory_gib)
}

fn resolve_vm_profile(
    stored: &BTreeMap<String, VmModeResourceTarget>,
    defaults: &BTreeMap<String, VmModeResourceTarget>,
    mode: ContainerMode,
) -> VmModeResourceTarget {
    stored
        .get(mode.as_str())
        .or_else(|| defaults.get(mode.as_str()))
        .cloned()
        .unwrap_or(VmModeResourceTarget { cpu: 2, memory_gib: 4 })
}

fn parse_live_containers(raw_list: Vec<Value>) -> Vec<LiveContainer> {
    let mut out = Vec::with_capacity(raw_list.len());
    for v in raw_list {
        let id = v
            .get("Id")
            .or_else(|| v.get("ID"))
            .or_else(|| v.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let raw_name = v
            .get("Names")
            .or_else(|| v.get("names"))
            .or_else(|| v.get("Name"))
            .and_then(|n| {
                n.as_str()
                    .map(str::to_owned)
                    .or_else(|| n.as_array().and_then(|a| a.first()).and_then(Value::as_str).map(str::to_owned))
            })
            .unwrap_or_default();
        let name = normalize_container_name(&raw_name);
        if name.is_empty() && id.is_empty() {
            continue;
        }
        let image = v
            .get("Image")
            .or_else(|| v.get("image"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let state = v
            .get("State")
            .or_else(|| v.get("state"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let status = v
            .get("Status")
            .or_else(|| v.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let labels = v.get("Labels").or_else(|| v.get("labels"));
        let compose_project = labels
            .and_then(|l| l.get("com.docker.compose.project"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let compose_service = labels
            .and_then(|l| l.get("com.docker.compose.service"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        out.push(LiveContainer {
            id,
            name,
            image,
            state,
            status,
            compose_project,
            compose_service,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Sustainable container lookup order:
/// 1. normalized container name -> 2. `(compose_project, compose_service)` -> 3. `last_id`.
fn match_live_container<'a>(
    entry: &ModeContainerEntry,
    live: &'a [LiveContainer],
) -> Option<&'a LiveContainer> {
    let target_name = normalize_container_name(&entry.name);
    if !target_name.is_empty() {
        if let Some(m) = live.iter().find(|c| normalize_container_name(&c.name) == target_name) {
            return Some(m);
        }
    }
    if let (Some(proj), Some(svc)) = (entry.compose_project.as_deref(), entry.compose_service.as_deref()) {
        if !proj.is_empty() && !svc.is_empty() {
            if let Some(m) = live.iter().find(|c| {
                c.compose_project.as_deref() == Some(proj)
                    && c.compose_service.as_deref() == Some(svc)
            }) {
                return Some(m);
            }
        }
    }
    if !entry.last_id.is_empty() {
        if let Some(m) = live.iter().find(|c| c.id == entry.last_id || c.id.starts_with(&entry.last_id)) {
            return Some(m);
        }
    }
    None
}

fn load_state_row(conn: &Connection, profile: &str) -> Result<ModeStateRow, ColimaError> {
    ensure_tables_on(conn);
    let defaults = default_vm_profiles();
    type StateDbRow = (String, i64, i64, i64, i64, i64, String, String, i64);
    let row: Option<StateDbRow> = conn
        .query_row(
            "SELECT active_mode, auto_save, confirm_before_switch, link_vm_resources, link_vm_explicit, auto_restart_vm, pinned_containers_json, vm_profiles_json, last_switched_at
             FROM container_mode_state
             WHERE instance_profile = ?1",
            params![profile],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            },
        )
        .optional()
        .map_err(|e| ColimaError::from(format!("DB query container_mode_state: {e}")))?;

    let Some((
        active_raw,
        auto_save,
        confirm,
        link_vm,
        link_vm_explicit,
        auto_restart,
        pinned_json,
        vm_json,
        last_sw,
    )) = row
    else {
        return Ok(ModeStateRow {
            active_mode: ContainerMode::Normal,
            auto_save: true,
            confirm_before_switch: false,
            link_vm_resources: true,
            link_vm_explicit: false,
            auto_restart_vm: false,
            pinned_containers: Vec::new(),
            vm_profiles: defaults,
            last_switched_at: 0,
        });
    };

    let active_mode = ContainerMode::parse(&active_raw).unwrap_or(ContainerMode::Normal);
    let pinned_containers: Vec<String> = serde_json::from_str::<Vec<String>>(&pinned_json)
        .unwrap_or_default()
        .into_iter()
        .map(|s| normalize_container_name(&s))
        .filter(|s| !s.is_empty())
        .collect();
    let mut vm_profiles: BTreeMap<String, VmModeResourceTarget> =
        serde_json::from_str(&vm_json).unwrap_or_default();
    for mode in ContainerMode::ALL {
        let key = mode.as_str().to_owned();
        if let std::collections::btree_map::Entry::Vacant(e) = vm_profiles.entry(key) {
            if let Some(def) = defaults.get(mode.as_str()) {
                e.insert(def.clone());
            }
        }
    }

    Ok(ModeStateRow {
        active_mode,
        auto_save: auto_save != 0,
        confirm_before_switch: confirm != 0,
        link_vm_resources: link_vm != 0,
        link_vm_explicit: link_vm_explicit != 0,
        auto_restart_vm: auto_restart != 0,
        pinned_containers,
        vm_profiles,
        last_switched_at: last_sw,
    })
}

fn upsert_state_row(conn: &Connection, profile: &str, state: &ModeStateRow) -> Result<(), ColimaError> {
    ensure_tables_on(conn);
    let pinned_json = serde_json::to_string(&state.pinned_containers)
        .map_err(|e| ColimaError::from(format!("serialize pinned_containers: {e}")))?;
    let vm_json = serde_json::to_string(&state.vm_profiles)
        .map_err(|e| ColimaError::from(format!("serialize vm_profiles: {e}")))?;
    conn.execute(
        "INSERT INTO container_mode_state
         (instance_profile, active_mode, auto_save, confirm_before_switch, link_vm_resources, link_vm_explicit, auto_restart_vm, pinned_containers_json, vm_profiles_json, last_switched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(instance_profile) DO UPDATE SET
           active_mode = excluded.active_mode,
           auto_save = excluded.auto_save,
           confirm_before_switch = excluded.confirm_before_switch,
           link_vm_resources = excluded.link_vm_resources,
           link_vm_explicit = excluded.link_vm_explicit,
           auto_restart_vm = excluded.auto_restart_vm,
           pinned_containers_json = excluded.pinned_containers_json,
           vm_profiles_json = excluded.vm_profiles_json,
           last_switched_at = excluded.last_switched_at",
        params![
            profile,
            state.active_mode.as_str(),
            i64::from(state.auto_save),
            i64::from(state.confirm_before_switch),
            i64::from(state.link_vm_resources),
            i64::from(state.link_vm_explicit),
            i64::from(state.auto_restart_vm),
            pinned_json,
            vm_json,
            state.last_switched_at,
        ],
    )
    .map_err(|e| ColimaError::from(format!("DB upsert container_mode_state: {e}")))?;
    Ok(())
}

fn load_snapshot_row(
    conn: &Connection,
    profile: &str,
    mode: ContainerMode,
) -> Result<Option<ModeSnapshotRow>, ColimaError> {
    ensure_tables_on(conn);
    let row: Option<(String, i64, String)> = conn
        .query_row(
            "SELECT containers_json, updated_at, source
             FROM container_mode_snapshots
             WHERE instance_profile = ?1 AND mode = ?2",
            params![profile, mode.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| ColimaError::from(format!("DB query container_mode_snapshots: {e}")))?;

    let Some((json_str, updated_at, source)) = row else {
        return Ok(None);
    };
    let containers: Vec<ModeContainerEntry> = serde_json::from_str(&json_str).unwrap_or_default();
    Ok(Some(ModeSnapshotRow {
        containers,
        updated_at,
        source,
    }))
}

fn upsert_snapshot_row(
    conn: &Connection,
    profile: &str,
    mode: ContainerMode,
    containers: &[ModeContainerEntry],
    source: &str,
) -> Result<(), ColimaError> {
    ensure_tables_on(conn);
    let json_str = serde_json::to_string(containers)
        .map_err(|e| ColimaError::from(format!("serialize mode snapshot: {e}")))?;
    let ts = now_secs();
    conn.execute(
        "INSERT INTO container_mode_snapshots
         (instance_profile, mode, containers_json, updated_at, source)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(instance_profile, mode) DO UPDATE SET
           containers_json = excluded.containers_json,
           updated_at = excluded.updated_at,
           source = excluded.source",
        params![profile, mode.as_str(), json_str, ts, source],
    )
    .map_err(|e| ColimaError::from(format!("DB upsert container_mode_snapshots: {e}")))?;
    Ok(())
}

fn delete_snapshot_row(conn: &Connection, profile: &str, mode: ContainerMode) -> Result<(), ColimaError> {
    ensure_tables_on(conn);
    conn.execute(
        "DELETE FROM container_mode_snapshots WHERE instance_profile = ?1 AND mode = ?2",
        params![profile, mode.as_str()],
    )
    .map_err(|e| ColimaError::from(format!("DB delete container_mode_snapshots: {e}")))?;
    Ok(())
}

/// Pure reconciliation planner — tested independently of Docker/Colima daemons.
fn compute_switch_plan(
    current_mode: ContainerMode,
    target_mode: ContainerMode,
    target_snapshot: Option<&ModeSnapshotRow>,
    live: &[LiveContainer],
    pinned_names: &[String],
    vm_resource_change: Option<VmResourceChangePlan>,
) -> ModeSwitchPlan {
    let pinned_set: BTreeSet<String> = pinned_names
        .iter()
        .map(|s| normalize_container_name(s))
        .collect();
    let current_running: Vec<String> = live
        .iter()
        .filter(|c| c.is_running())
        .map(|c| c.name.clone())
        .collect();
    let all_existing: Vec<String> = live.iter().map(|c| c.name.clone()).collect();

    let Some(snap) = target_snapshot else {
        return ModeSwitchPlan {
            current_mode,
            target_mode,
            needs_init: true,
            to_start: Vec::new(),
            to_stop: Vec::new(),
            unchanged: current_running.clone(),
            missing: Vec::new(),
            current_running,
            all_existing,
            vm_resource_change,
        };
    };

    let mut desired_live_names: BTreeSet<String> = BTreeSet::new();
    let mut missing: Vec<String> = Vec::new();
    let mut to_start: Vec<String> = Vec::new();
    let mut unchanged: Vec<String> = Vec::new();

    for entry in &snap.containers {
        if !entry.desired_state.eq_ignore_ascii_case("running") {
            continue;
        }
        if let Some(matched) = match_live_container(entry, live) {
            if desired_live_names.insert(matched.name.clone()) {
                if matched.is_running() {
                    unchanged.push(matched.name.clone());
                } else {
                    to_start.push(matched.name.clone());
                }
            }
        } else {
            missing.push(normalize_container_name(&entry.name));
        }
    }

    let mut to_stop: Vec<String> = Vec::new();
    for c in live {
        if !c.is_running() {
            continue;
        }
        if desired_live_names.contains(&c.name) {
            continue;
        }
        if pinned_set.contains(&c.name) {
            if !unchanged.contains(&c.name) {
                unchanged.push(c.name.clone());
            }
            continue;
        }
        to_stop.push(c.name.clone());
    }

    to_start.sort();
    to_stop.sort();
    unchanged.sort();
    missing.sort();

    ModeSwitchPlan {
        current_mode,
        target_mode,
        needs_init: false,
        to_start,
        to_stop,
        unchanged,
        missing,
        current_running,
        all_existing,
        vm_resource_change,
    }
}

fn build_overview(
    conn: &Connection,
    profile: &str,
    live: &[LiveContainer],
) -> Result<ContainerModesOverview, ColimaError> {
    let state = load_state_row(conn, profile)?;
    let defaults = default_vm_profiles();
    let mut modes = Vec::with_capacity(3);
    let mut active_snap: Option<ModeSnapshotRow> = None;

    for mode in ContainerMode::ALL {
        let snap = load_snapshot_row(conn, profile, mode)?;
        if mode == state.active_mode {
            active_snap = snap.clone();
        }
        let vm_profile = resolve_vm_profile(&state.vm_profiles, &defaults, mode);
        match snap {
            Some(row) => {
                modes.push(ModeSnapshotSummary {
                    mode,
                    initialized: true,
                    saved_count: row.containers.len(),
                    containers: row.containers,
                    updated_at: row.updated_at,
                    source: row.source,
                    vm_profile,
                });
            }
            None => {
                modes.push(ModeSnapshotSummary {
                    mode,
                    initialized: false,
                    saved_count: 0,
                    containers: Vec::new(),
                    updated_at: 0,
                    source: "uninitialized".to_owned(),
                    vm_profile,
                });
            }
        }
    }

    let live_running_names: BTreeSet<String> = live
        .iter()
        .filter(|c| c.is_running())
        .map(|c| c.name.clone())
        .collect();
    let (in_sync, unsaved_added, unsaved_removed) = match active_snap {
        Some(ref row) => {
            let saved_names: BTreeSet<String> = row
                .containers
                .iter()
                .filter(|c| c.desired_state.eq_ignore_ascii_case("running"))
                .map(|c| normalize_container_name(&c.name))
                .collect();
            let added: Vec<String> = live_running_names.difference(&saved_names).cloned().collect();
            let removed: Vec<String> = saved_names.difference(&live_running_names).cloned().collect();
            (added.is_empty() && removed.is_empty(), added, removed)
        }
        None => (false, live_running_names.iter().cloned().collect(), Vec::new()),
    };

    let host = system::detect_host_specs();
    Ok(ContainerModesOverview {
        profile: profile.to_owned(),
        active_mode: state.active_mode,
        auto_save: state.auto_save,
        confirm_before_switch: state.confirm_before_switch,
        link_vm_resources: state.link_vm_resources,
        auto_restart_vm: state.auto_restart_vm,
        pinned_containers: state.pinned_containers,
        last_switched_at: state.last_switched_at,
        in_sync,
        live_running_count: live_running_names.len(),
        unsaved_added,
        unsaved_removed,
        modes,
        host_cpu: host.cpu_cores,
        host_memory_gib: host.memory_gib,
        host_disk_free_gib: host.disk_free_gib,
        host_arch: host.arch,
        host_model: host.model,
        current_vm_cpu: None,
        current_vm_memory_gib: None,
    })
}

fn emit_modes_updated(overview: &ContainerModesOverview) {
    if let Ok(val) = serde_json::to_value(overview) {
        crate::sse::emit_all("container-modes-updated", &val);
    }
}

async fn enrich_overview_vm(overview: &mut ContainerModesOverview, profile: &str) {
    if let Ok(snap) = colima_config::get_colima_config(profile.to_owned()).await {
        let cpu = snap.values.get("cpu").and_then(Value::as_u64).unwrap_or(0) as u32;
        let mem = snap.values.get("memory").and_then(Value::as_u64).unwrap_or(0) as u32;
        overview.current_vm_cpu = (cpu > 0).then_some(cpu);
        overview.current_vm_memory_gib = (mem > 0).then_some(mem);
    }
}

async fn fetch_live_containers() -> Vec<LiveContainer> {
    match containers::list_containers_inner(true).await {
        Ok(raw) => parse_live_containers(raw),
        Err(_) => Vec::new(),
    }
}

async fn wait_for_docker_ready() -> Vec<LiveContainer> {
    crate::path_util::invalidate_probe_cache();
    for _ in 0..VM_READY_POLL_ATTEMPTS {
        if let Ok(raw) = containers::list_containers_inner(true).await {
            return parse_live_containers(raw);
        }
        tokio::time::sleep(VM_READY_POLL_INTERVAL).await;
    }
    Vec::new()
}

fn simd_tier_label(tier: gap_core::hw_profile::SimdTier) -> &'static str {
    match tier {
        gap_core::hw_profile::SimdTier::Scalar => "scalar",
        gap_core::hw_profile::SimdTier::Neon => "neon",
        gap_core::hw_profile::SimdTier::NeonDotProd => "neon_dotprod",
        gap_core::hw_profile::SimdTier::Avx2 => "avx2",
        gap_core::hw_profile::SimdTier::Avx512Vnni => "avx512_vnni",
    }
}

/// Safe host-bounded maximum `(cpu, memory_gib)` leaving headroom for macOS/Linux host OS.
pub fn safe_vm_bounds(host: &system::HostSpecs) -> (u32, u32) {
    let cores = host.cpu_cores.max(1);
    let max_cpu = if cores <= 2 {
        cores
    } else {
        (cores - 1)
            .min(((f64::from(cores)) * 0.85).floor() as u32)
            .max(2)
    };
    let ram = host.memory_gib.max(2);
    let max_mem = if ram <= 4 {
        ram.saturating_sub(2).max(2)
    } else {
        ram.saturating_sub(4)
            .min(((f64::from(ram)) * 0.80).floor() as u32)
            .max(2)
    };
    (max_cpu, max_mem)
}

fn floor_vm_bounds(host: &system::HostSpecs, k8s_enabled: bool) -> (u32, u32) {
    let (max_cpu, max_mem) = safe_vm_bounds(host);
    let min_cpu = if k8s_enabled && max_cpu >= 2 { 2 } else { 1 };
    let min_mem = if k8s_enabled && max_mem >= 4 { 4 } else { 2 };
    (min_cpu, min_mem)
}

fn round_even_mem(val: u32, lo: u32, hi: u32) -> u32 {
    let clamped = val.clamp(lo, hi);
    if clamped <= 4 || clamped == hi {
        return clamped;
    }
    let even = (clamped / 2) * 2;
    even.clamp(lo, hi)
}

/// Deterministic hardware-calibrated sizing generator used as baseline and offline fallback.
#[allow(clippy::too_many_arguments)]
pub fn build_hardware_calibrated_suggestion(
    profile: &str,
    host: &system::HostSpecs,
    simd_tier: &str,
    current_vm_cpu: Option<u32>,
    current_vm_memory_gib: Option<u32>,
    k8s_enabled: bool,
    container_count: usize,
    running_count: usize,
) -> ModeProfileSuggestion {
    let (max_cpu, max_mem) = safe_vm_bounds(host);
    let (min_cpu_floor, min_mem_floor) = floor_vm_bounds(host, k8s_enabled);

    let min_cpu = ((f64::from(host.cpu_cores.max(1)) * 0.25).round() as u32)
        .clamp(min_cpu_floor, max_cpu);
    let norm_cpu = ((f64::from(host.cpu_cores.max(1)) * 0.50).round() as u32)
        .clamp(min_cpu, max_cpu);
    let max_mode_cpu = ((f64::from(host.cpu_cores.max(1)) * 0.75).round() as u32)
        .clamp(norm_cpu, max_cpu);

    let min_mem = round_even_mem(
        (f64::from(host.memory_gib.max(2)) * 0.20).round() as u32,
        min_mem_floor,
        max_mem,
    );
    let norm_mem = round_even_mem(
        (f64::from(host.memory_gib.max(2)) * 0.45).round() as u32,
        min_mem,
        max_mem,
    );
    let max_mode_mem = round_even_mem(
        (f64::from(host.memory_gib.max(2)) * 0.75).round() as u32,
        norm_mem,
        max_mem,
    );

    let k8s_note = if k8s_enabled {
        " Keeps headroom for Kubernetes control plane."
    } else {
        ""
    };
    let disk_note = if host.disk_free_gib > 0 && host.disk_free_gib < 40 {
        format!(" Note: only {} GiB free disk on host.", host.disk_free_gib)
    } else {
        String::new()
    };

    let mut modes = BTreeMap::new();
    modes.insert(
        ContainerMode::Minimum.as_str().to_owned(),
        SuggestedModeProfile {
            cpu: min_cpu,
            memory_gib: min_mem,
            rationale: format!(
                "Battery- and memory-saving profile (~25% CPU / ~20% RAM of host) for light services.{k8s_note}"
            ),
        },
    );
    modes.insert(
        ContainerMode::Normal.as_str().to_owned(),
        SuggestedModeProfile {
            cpu: norm_cpu,
            memory_gib: norm_mem,
            rationale: format!(
                "Balanced daily driver (~50% CPU / ~45% RAM) leaving ample OS headroom for {running_count}/{container_count} containers.{k8s_note}"
            ),
        },
    );
    modes.insert(
        ContainerMode::Maximum.as_str().to_owned(),
        SuggestedModeProfile {
            cpu: max_mode_cpu,
            memory_gib: max_mode_mem,
            rationale: format!(
                "High-throughput profile (~75% CPU/RAM, capped at {max_cpu}C/{max_mem}G) for heavy builds, DBs, or local AI workloads."
            ),
        },
    );

    let host_label = if host.model.trim().is_empty() {
        host.arch.clone()
    } else {
        format!("{} ({})", host.model.trim(), host.arch)
    };
    let summary = format!(
        "Calibrated for {host_label}: {} CPU cores, {} GiB RAM, {} GiB free disk (SIMD: {simd_tier}). Safe VM cap: {max_cpu}C/{max_mem}G.{disk_note}",
        host.cpu_cores, host.memory_gib, host.disk_free_gib
    );

    ModeProfileSuggestion {
        profile: profile.to_owned(),
        source: "hardware-calibrated".to_owned(),
        model: None,
        summary,
        host_cpu: host.cpu_cores,
        host_memory_gib: host.memory_gib,
        host_disk_free_gib: host.disk_free_gib,
        host_arch: host.arch.clone(),
        host_model: host.model.clone(),
        simd_tier: simd_tier.to_owned(),
        current_vm_cpu,
        current_vm_memory_gib,
        modes,
        fallback_reason: None,
        applied: false,
    }
}

fn sanitize_prompt_token(raw: &str, max_len: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control() && *c != '`' && *c != '{' && *c != '}')
        .take(max_len)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn extract_first_json_object(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let stripped = if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .split_once('\n')
            .map_or(rest, |(_, body)| body);
        after_lang.strip_suffix("```").unwrap_or(after_lang).trim()
    } else {
        trimmed
    };
    let start = stripped.find('{')?;
    let bytes = stripped.as_bytes();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escaped = false;
    for (idx, &b) in bytes.iter().enumerate().skip(start) {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&stripped[start..=idx]);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_strict_positive_u32(val: &Value) -> Result<u32, String> {
    if let Some(u) = val.as_u64() {
        return u32::try_from(u)
            .ok()
            .filter(|&n| n >= 1)
            .ok_or_else(|| "integer out of positive u32 range".to_owned());
    }
    if let Some(f) = val.as_f64() {
        if f.is_finite() && f >= 1.0 && f.fract() == 0.0 && f <= f64::from(u32::MAX) {
            return Ok(f as u32);
        }
        return Err("non-integer or out-of-range float rejected".to_owned());
    }
    Err("expected positive integer number".to_owned())
}

fn clamp_text(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Parse an LLM JSON response and strictly clamp integers within host-safe monotonic bounds.
pub fn parse_and_clamp_ai_suggestion(
    raw_text: &str,
    host: &system::HostSpecs,
    k8s_enabled: bool,
    baseline: &ModeProfileSuggestion,
) -> Result<ModeProfileSuggestion, String> {
    let json_slice =
        extract_first_json_object(raw_text).ok_or_else(|| "No JSON object found in AI reply".to_owned())?;
    let parsed: Value =
        serde_json::from_str(json_slice).map_err(|e| format!("Invalid AI JSON: {e}"))?;
    let modes_obj = parsed
        .get("modes")
        .and_then(Value::as_object)
        .ok_or_else(|| "AI JSON missing `modes` object".to_owned())?;

    let (max_cpu, max_mem) = safe_vm_bounds(host);
    let (min_cpu_floor, min_mem_floor) = floor_vm_bounds(host, k8s_enabled);

    let mut cpus = [0u32; 3];
    let mut mems = [0u32; 3];
    let mut rationales = [String::new(), String::new(), String::new()];

    for (idx, mode) in ContainerMode::ALL.iter().enumerate() {
        let key = mode.as_str();
        let entry = modes_obj
            .get(key)
            .and_then(Value::as_object)
            .ok_or_else(|| format!("AI JSON missing `modes.{key}`"))?;
        let cpu_raw = entry
            .get("cpu")
            .ok_or_else(|| format!("AI JSON missing `modes.{key}.cpu`"))?;
        let mem_raw = entry
            .get("memoryGib")
            .or_else(|| entry.get("memory_gib"))
            .or_else(|| entry.get("memory"))
            .ok_or_else(|| format!("AI JSON missing `modes.{key}.memoryGib`"))?;

        cpus[idx] = parse_strict_positive_u32(cpu_raw)?.clamp(min_cpu_floor, max_cpu);
        mems[idx] = parse_strict_positive_u32(mem_raw)?.clamp(min_mem_floor, max_mem);

        let fallback_rat = baseline
            .modes
            .get(key)
            .map_or_default(|m| m.rationale.clone());
        let ai_rat = entry
            .get("rationale")
            .and_then(Value::as_str)
            .map_or_default(|s| clamp_text(s, 200));
        rationales[idx] = if ai_rat.is_empty() { fallback_rat } else { ai_rat };
    }

    // Enforce monotonic progression: minimum <= normal <= maximum.
    if cpus[1] < cpus[0] {
        cpus[1] = cpus[0];
    }
    if cpus[2] < cpus[1] {
        cpus[2] = cpus[1];
    }
    if mems[1] < mems[0] {
        mems[1] = mems[0];
    }
    if mems[2] < mems[1] {
        mems[2] = mems[1];
    }

    let mut out_modes = BTreeMap::new();
    for (idx, mode) in ContainerMode::ALL.iter().enumerate() {
        out_modes.insert(
            mode.as_str().to_owned(),
            SuggestedModeProfile {
                cpu: cpus[idx],
                memory_gib: mems[idx],
                rationale: rationales[idx].clone(),
            },
        );
    }

    let summary = parsed
        .get("summary")
        .and_then(Value::as_str)
        .map(|s| clamp_text(s, 320))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| baseline.summary.clone());

    let mut result = baseline.clone();
    result.summary = summary;
    result.modes = out_modes;
    Ok(result)
}

fn is_ai_provider_ready(cfg: &agent_loop::ResolvedAiConfig) -> bool {
    match cfg.provider.as_str() {
        "ollama-local" => !cfg.model.trim().is_empty(),
        "openai-compatible" => !cfg.api_key.trim().is_empty() || !cfg.endpoint.trim().is_empty(),
        _ => !cfg.api_key.trim().is_empty(),
    }
}

/// Suggest optimal Minimum / Normal / Maximum VM CPU/RAM profiles for the host machine.
/// Uses the configured AI provider when available (`use_ai = true`), falling back cleanly
/// to deterministic hardware-calibrated sizing.
pub async fn suggest_container_mode_profiles(
    profile: String,
    opts: ModeSuggestOptions,
) -> Result<ModeProfileSuggestion, ColimaError> {
    let profile = normalize_profile(&profile)?;
    knowledge_bank::init_knowledge_bank();

    let host = system::detect_host_specs();
    let hw = gap_core::hw_profile::HardwareProfile::detect();
    let simd_tier = simd_tier_label(hw.simd_tier);

    let cfg_snap = colima_config::get_colima_config(profile.clone()).await.ok();
    let current_vm_cpu = cfg_snap
        .as_ref()
        .and_then(|s| s.values.get("cpu"))
        .and_then(Value::as_u64)
        .map(|v| v as u32)
        .filter(|&v| v > 0);
    let current_vm_memory_gib = cfg_snap
        .as_ref()
        .and_then(|s| s.values.get("memory"))
        .and_then(Value::as_u64)
        .map(|v| v as u32)
        .filter(|&v| v > 0);
    let k8s_enabled = cfg_snap
        .as_ref()
        .and_then(|s| s.values.get("kubernetes.enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let vm_type = cfg_snap
        .as_ref()
        .and_then(|s| s.values.get("vmType"))
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    let disk_gib = cfg_snap
        .as_ref()
        .and_then(|s| s.values.get("disk"))
        .and_then(Value::as_u64)
        .unwrap_or(0);

    let live = fetch_live_containers().await;
    let running_count = live.iter().filter(|c| c.is_running()).count();
    let sample_images: Vec<String> = live
        .iter()
        .map(|c| sanitize_prompt_token(&c.image, 48))
        .filter(|s| !s.is_empty())
        .take(12)
        .collect();

    let mut suggestion = build_hardware_calibrated_suggestion(
        &profile,
        &host,
        simd_tier,
        current_vm_cpu,
        current_vm_memory_gib,
        k8s_enabled,
        live.len(),
        running_count,
    );

    if opts.use_ai.unwrap_or(true) {
        let settings = knowledge_bank::get_all_settings().await.unwrap_or_default();
        let cfg = agent_loop::resolve_ai_config(&agent_loop::HeadlessChatRequest::default(), &settings);
        if !is_ai_provider_ready(&cfg) {
            suggestion.fallback_reason = Some(
                "AI provider not configured; used hardware-calibrated recommendation.".to_owned(),
            );
        } else {
            let (max_cpu, max_mem) = safe_vm_bounds(&host);
            let (min_cpu_floor, min_mem_floor) = floor_vm_bounds(&host, k8s_enabled);
            let sys_prompt = "You are a Colima/Docker VM sizing advisor. Respond with STRICT JSON ONLY (no markdown prose): {\"summary\":\"...\",\"modes\":{\"minimum\":{\"cpu\":2,\"memoryGib\":8,\"rationale\":\"...\"},\"normal\":{\"cpu\":6,\"memoryGib\":24,\"rationale\":\"...\"},\"maximum\":{\"cpu\":12,\"memoryGib\":48,\"rationale\":\"...\"}}}. Use positive integers only for cpu and memoryGib. Keep minimum <= normal <= maximum.";
            let user_prompt = format!(
                "Host: model={}, arch={}, cpu_cores={}, memory_gib={}, disk_free_gib={}, simd={}\nCurrent VM profile '{}': cpu={:?}, memory_gib={:?}, disk_gib={}, vm_type={}, kubernetes_enabled={}\nWorkload: total_containers={}, running_containers={}, sample_images=[{}]\nSafe integer bounds: cpu in [{}..={}], memoryGib in [{}..={}]",
                sanitize_prompt_token(&host.model, 64),
                sanitize_prompt_token(&host.arch, 24),
                host.cpu_cores,
                host.memory_gib,
                host.disk_free_gib,
                simd_tier,
                sanitize_prompt_token(&profile, 32),
                current_vm_cpu,
                current_vm_memory_gib,
                disk_gib,
                sanitize_prompt_token(&vm_type, 24),
                k8s_enabled,
                live.len(),
                running_count,
                sample_images.join(", "),
                min_cpu_floor,
                max_cpu,
                min_mem_floor,
                max_mem,
            );

            let ai_req = ai_chat::AiChatRequest {
                provider: cfg.provider.clone(),
                model: cfg.model.clone(),
                api_key: cfg.api_key.clone(),
                endpoint: cfg.endpoint.clone(),
                messages: vec![
                    ai_chat::ChatMessage {
                        role: "system".to_owned(),
                        content: sys_prompt.to_owned(),
                    },
                    ai_chat::ChatMessage {
                        role: "user".to_owned(),
                        content: user_prompt,
                    },
                ],
            };

            match tokio::time::timeout(AI_SUGGEST_TIMEOUT, ai_chat::ai_chat(ai_req)).await {
                Ok(Ok(reply)) => match parse_and_clamp_ai_suggestion(&reply, &host, k8s_enabled, &suggestion) {
                    Ok(mut ai_sug) => {
                        ai_sug.source = format!("ai:{}", cfg.provider);
                        ai_sug.model = Some(cfg.model);
                        ai_sug.fallback_reason = None;
                        suggestion = ai_sug;
                    }
                    Err(e) => {
                        suggestion.fallback_reason = Some(format!(
                            "AI reply could not be parsed ({}); used hardware-calibrated recommendation.",
                            clamp_text(&e, 120)
                        ));
                    }
                },
                Ok(Err(e)) => {
                    suggestion.fallback_reason = Some(format!(
                        "AI provider unavailable ({}); used hardware-calibrated recommendation.",
                        clamp_text(&e.to_string(), 120)
                    ));
                }
                Err(_) => {
                    suggestion.fallback_reason = Some(
                        "AI request timed out; used hardware-calibrated recommendation.".to_owned(),
                    );
                }
            }
        }
    }

    if opts.apply.unwrap_or(false) {
        let mut vm_profiles = BTreeMap::new();
        for (k, v) in &suggestion.modes {
            vm_profiles.insert(
                k.clone(),
                VmModeResourceTarget {
                    cpu: v.cpu,
                    memory_gib: v.memory_gib,
                },
            );
        }
        let patch = ModeConfigPatch {
            link_vm_resources: Some(opts.enable_link_vm.unwrap_or(true)),
            vm_profiles: Some(vm_profiles),
            ..ModeConfigPatch::default()
        };
        set_container_mode_config(profile, patch).await?;
        suggestion.applied = true;
    }

    Ok(suggestion)
}

fn compute_vm_change_plan_from_snap(
    snap: &colima_config::ConfigSnapshot,
    target_vm: &VmModeResourceTarget,
) -> Option<VmResourceChangePlan> {
    let current_cpu = snap.values.get("cpu").and_then(Value::as_u64).unwrap_or(0) as u32;
    let current_memory_gib = snap.values.get("memory").and_then(Value::as_u64).unwrap_or(0) as u32;
    if current_cpu == 0 || current_memory_gib == 0 {
        return None;
    }
    let will_change = current_cpu != target_vm.cpu || current_memory_gib != target_vm.memory_gib;
    Some(VmResourceChangePlan {
        will_change,
        current_cpu,
        target_cpu: target_vm.cpu,
        current_memory_gib,
        target_memory_gib: target_vm.memory_gib,
        requires_vm_restart: will_change,
    })
}

async fn compute_vm_change_plan(
    profile: &str,
    target_vm: &VmModeResourceTarget,
) -> Option<VmResourceChangePlan> {
    let snap = colima_config::get_colima_config(profile.to_owned()).await.ok()?;
    compute_vm_change_plan_from_snap(&snap, target_vm)
}

async fn run_stop_batch(targets: &[LiveContainer]) -> (Vec<String>, Vec<String>) {
    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_OPS));
    let futs = targets.iter().map(|c| {
        let sem = Arc::clone(&sem);
        let id = c.id.clone();
        let name = c.name.clone();
        async move {
            let _permit = sem.acquire_owned().await;
            match containers::stop_container_fast(&id, MODE_SWITCH_STOP_TIMEOUT_SECS).await {
                Ok(()) => Ok(name),
                Err(e) => Err(format!("stop {name}: {e}")),
            }
        }
    });
    let mut ok = Vec::new();
    let mut err = Vec::new();
    for res in join_all(futs).await {
        match res {
            Ok(n) => ok.push(n),
            Err(m) => err.push(m),
        }
    }
    (ok, err)
}

async fn run_start_batch(targets: &[LiveContainer]) -> (Vec<String>, Vec<String>) {
    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_OPS));
    let futs = targets.iter().map(|c| {
        let sem = Arc::clone(&sem);
        let id = c.id.clone();
        let name = c.name.clone();
        let paused = c.is_paused();
        async move {
            let _permit = sem.acquire_owned().await;
            let op_res = if paused {
                containers::unpause_container_fast(&id).await
            } else {
                containers::start_container_fast(&id).await
            };
            match op_res {
                Ok(()) => Ok(name),
                Err(e) => Err(format!("start {name}: {e}")),
            }
        }
    });
    let mut ok = Vec::new();
    let mut err = Vec::new();
    for res in join_all(futs).await {
        match res {
            Ok(n) => ok.push(n),
            Err(m) => err.push(m),
        }
    }
    (ok, err)
}

fn select_entries_for_init(
    strategy: &str,
    custom_names: Option<&[String]>,
    live: &[LiveContainer],
) -> Result<Vec<ModeContainerEntry>, ColimaError> {
    match strategy.trim().to_ascii_lowercase().as_str() {
        "empty" => Ok(Vec::new()),
        "copy_current" | "copy" | "running" => Ok(live
            .iter()
            .filter(|c| c.is_running())
            .map(LiveContainer::to_entry)
            .collect()),
        "all_existing" | "all" => Ok(live.iter().map(LiveContainer::to_entry).collect()),
        "custom" => {
            let wanted: BTreeSet<String> = custom_names
                .unwrap_or(&[])
                .iter()
                .map(|s| normalize_container_name(s))
                .filter(|s| !s.is_empty())
                .collect();
            Ok(live
                .iter()
                .filter(|c| wanted.contains(&c.name))
                .map(LiveContainer::to_entry)
                .collect())
        }
        other => Err(ColimaError::validation(format!(
            "Invalid initStrategy `{other}` (expected empty, copy_current, all_existing, or custom)"
        ))),
    }
}

/// Inspect active mode, all 3 mode snapshots, pinned containers, settings, and live drift.
pub async fn get_container_modes(profile: String) -> Result<ContainerModesOverview, ColimaError> {
    let profile = normalize_profile(&profile)?;
    knowledge_bank::init_knowledge_bank();
    let live = fetch_live_containers().await;
    let mut overview = {
        let conn = knowledge_bank::get_db()
            .lock()
            .map_err(|e| ColimaError::from(format!("DB lock: {e}")))?;
        build_overview(&conn, &profile, &live)?
    };
    enrich_overview_vm(&mut overview, &profile).await;
    Ok(overview)
}

/// Compute a read-only dry-run switch plan from the active mode to `target_mode`.
pub async fn preview_container_mode_switch(
    profile: String,
    target_mode: String,
) -> Result<ModeSwitchPlan, ColimaError> {
    let profile = normalize_profile(&profile)?;
    let target = ContainerMode::parse(&target_mode)?;
    knowledge_bank::init_knowledge_bank();
    let live = fetch_live_containers().await;
    let (state, snap) = {
        let conn = knowledge_bank::get_db()
            .lock()
            .map_err(|e| ColimaError::from(format!("DB lock: {e}")))?;
        (load_state_row(&conn, &profile)?, load_snapshot_row(&conn, &profile, target)?)
    };
    let vm_change = if state.link_vm_resources {
        let defaults = default_vm_profiles();
        let target_vm = resolve_vm_profile(&state.vm_profiles, &defaults, target);
        compute_vm_change_plan(&profile, &target_vm).await
    } else {
        None
    };
    Ok(compute_switch_plan(
        state.active_mode,
        target,
        snap.as_ref(),
        &live,
        &state.pinned_containers,
        vm_change,
    ))
}

/// Save live running containers (or an explicit custom container list) to `mode`.
pub async fn save_container_mode_snapshot(
    profile: String,
    mode: Option<String>,
    custom_names: Option<Vec<String>>,
    source: Option<String>,
) -> Result<ContainerModesOverview, ColimaError> {
    let profile = normalize_profile(&profile)?;
    knowledge_bank::init_knowledge_bank();
    let live = fetch_live_containers().await;
    let src = source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("manual")
        .to_owned();

    let mut overview = {
        let conn = knowledge_bank::get_db()
            .lock()
            .map_err(|e| ColimaError::from(format!("DB lock: {e}")))?;
        let state = load_state_row(&conn, &profile)?;
        let target_mode = match mode.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => ContainerMode::parse(raw)?,
            None => state.active_mode,
        };
        let entries = match custom_names {
            Some(names) => select_entries_for_init("custom", Some(&names), &live)?,
            None => live
                .iter()
                .filter(|c| c.is_running())
                .map(LiveContainer::to_entry)
                .collect(),
        };
        upsert_snapshot_row(&conn, &profile, target_mode, &entries, &src)?;
        build_overview(&conn, &profile, &live)?
    };
    enrich_overview_vm(&mut overview, &profile).await;
    emit_modes_updated(&overview);
    Ok(overview)
}

/// Update Container Mode configuration flags, pinned containers, or per-mode VM CPU/RAM targets.
pub async fn set_container_mode_config(
    profile: String,
    patch: ModeConfigPatch,
) -> Result<ContainerModesOverview, ColimaError> {
    let profile = normalize_profile(&profile)?;
    knowledge_bank::init_knowledge_bank();
    let live = fetch_live_containers().await;
    let host = system::detect_host_specs();

    let mut overview = {
        let conn = knowledge_bank::get_db()
            .lock()
            .map_err(|e| ColimaError::from(format!("DB lock: {e}")))?;
        let mut state = load_state_row(&conn, &profile)?;

        if let Some(v) = patch.auto_save {
            state.auto_save = v;
        }
        if let Some(v) = patch.confirm_before_switch {
            state.confirm_before_switch = v;
        }
        if let Some(v) = patch.link_vm_resources {
            state.link_vm_resources = v;
            state.link_vm_explicit = true;
        }
        if let Some(v) = patch.auto_restart_vm {
            state.auto_restart_vm = v;
        }
        if let Some(pins) = patch.pinned_containers {
            let dedup: BTreeSet<String> = pins
                .into_iter()
                .map(|s| normalize_container_name(&s))
                .filter(|s| !s.is_empty())
                .collect();
            state.pinned_containers = dedup.into_iter().collect();
        }
        if let Some(profiles) = patch.vm_profiles {
            let max_cpu = host.cpu_cores.max(1);
            let max_mem = host.memory_gib.max(2);
            for (k, v) in profiles {
                let mode = ContainerMode::parse(&k)?;
                let clamped = VmModeResourceTarget {
                    cpu: v.cpu.clamp(1, max_cpu),
                    memory_gib: v.memory_gib.clamp(2, max_mem),
                };
                state.vm_profiles.insert(mode.as_str().to_owned(), clamped);
            }
        }

        upsert_state_row(&conn, &profile, &state)?;
        build_overview(&conn, &profile, &live)?
    };
    enrich_overview_vm(&mut overview, &profile).await;
    emit_modes_updated(&overview);
    Ok(overview)
}

/// Clear the saved container snapshot for `mode` so the next switch runs first-time init again.
pub async fn reset_container_mode(
    profile: String,
    mode: String,
) -> Result<ContainerModesOverview, ColimaError> {
    let profile = normalize_profile(&profile)?;
    let target = ContainerMode::parse(&mode)?;
    knowledge_bank::init_knowledge_bank();
    let live = fetch_live_containers().await;
    let mut overview = {
        let conn = knowledge_bank::get_db()
            .lock()
            .map_err(|e| ColimaError::from(format!("DB lock: {e}")))?;
        delete_snapshot_row(&conn, &profile, target)?;
        build_overview(&conn, &profile, &live)?
    };
    enrich_overview_vm(&mut overview, &profile).await;
    emit_modes_updated(&overview);
    Ok(overview)
}

/// Atomically restore `target_config_path` from a `colima.yaml.<stamp>.bak` backup.
/// Preserves symlinks if `target_config_path` points to a dotfiles repo.
pub(crate) fn restore_config_from_backup(
    backup_path: &std::path::Path,
    target_config_path: &std::path::Path,
) -> Result<(), String> {
    use std::io::Write;

    let backup_bytes = crate::instance_reader::read_bounded_file(
        backup_path,
        crate::instance_reader::MAX_CONFIG_FILE_BYTES,
    )?;

    let is_symlink =
        std::fs::symlink_metadata(target_config_path).is_ok_and(|m| m.file_type().is_symlink());
    let dest = if is_symlink {
        let resolved = std::fs::canonicalize(target_config_path)
            .map_err(|e| format!("cannot resolve symlink {}: {e}", target_config_path.display()))?;
        let meta = std::fs::metadata(&resolved)
            .map_err(|e| format!("cannot stat symlink target {}: {e}", resolved.display()))?;
        if !meta.is_file() {
            return Err(format!(
                "symlink target {} is not a regular file",
                resolved.display()
            ));
        }
        resolved
    } else {
        target_config_path.to_path_buf()
    };

    #[cfg(unix)]
    let dest_meta = std::fs::metadata(&dest).ok();
    let dest_dir = dest
        .parent()
        .ok_or_else(|| "destination config path has no parent".to_owned())?;
    let dest_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("colima.yaml");
    let tmp = dest_dir.join(format!(
        ".{}.{}.{}.rollback.tmp",
        dest_name,
        std::process::id(),
        crate::path_util::random_hex_u64()
    ));

    let write_res = (|| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(backup_bytes.as_bytes())?;
        #[cfg(unix)]
        if let Some(ref orig_meta) = dest_meta {
            use std::os::unix::fs::PermissionsExt;
            let safe_mode = orig_meta.permissions().mode() & 0o775;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(safe_mode));
        }
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write rollback temp file: {e}"));
    }

    std::fs::rename(&tmp, &dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot replace config during rollback: {e}")
    })
}

fn rollback_profile_config(profile: &str, backup_path: &str) -> Result<(), String> {
    let home = crate::instance_reader::colima_home();
    let backup = std::path::Path::new(backup_path);
    crate::validation::assert_path_within(&home, backup)?;
    let target = home.join(profile).join("colima.yaml");
    restore_config_from_backup(backup, &target)
}

/// Switch active container mode with dual auto-save, tier-aware RAM ordering, zero-downtime
/// retention for shared/pinned containers, and optional `colima.yaml` VM resource linking.
/// Non-dry-run switches are serialized per profile via [`crate::profile_actor::run_serialized`].
pub async fn switch_container_mode(
    profile: String,
    target_mode: String,
    opts: ModeSwitchOptions,
) -> Result<ModeSwitchResult, ColimaError> {
    let profile = normalize_profile(&profile)?;
    let target = ContainerMode::parse(&target_mode)?;
    if opts.dry_run {
        return switch_container_mode_inner(profile, target, opts).await;
    }
    let actor_profile = profile.clone();
    crate::profile_actor::run_serialized(&actor_profile, "switch_mode", move || {
        switch_container_mode_inner(profile, target, opts)
    })
    .await
}

async fn switch_container_mode_inner(
    profile: String,
    target: ContainerMode,
    opts: ModeSwitchOptions,
) -> Result<ModeSwitchResult, ColimaError> {
    knowledge_bank::init_knowledge_bank();

    let mut live = fetch_live_containers().await;
    let (mut state, mut target_snap) = {
        let conn = knowledge_bank::get_db()
            .lock()
            .map_err(|e| ColimaError::from(format!("DB lock: {e}")))?;
        (load_state_row(&conn, &profile)?, load_snapshot_row(&conn, &profile, target)?)
    };
    let previous = state.active_mode;

    let should_save_outgoing = state.auto_save
        && opts.save_outgoing.unwrap_or(true)
        && previous != target
        && !opts.dry_run;
    if should_save_outgoing {
        let outgoing_entries: Vec<ModeContainerEntry> = live
            .iter()
            .filter(|c| c.is_running())
            .map(LiveContainer::to_entry)
            .collect();
        let conn = knowledge_bank::get_db()
            .lock()
            .map_err(|e| ColimaError::from(format!("DB lock: {e}")))?;
        upsert_snapshot_row(&conn, &profile, previous, &outgoing_entries, "switch")?;
    }

    if target_snap.is_none() {
        if let Some(ref strategy) = opts.init_strategy {
            let entries = select_entries_for_init(strategy, opts.custom_names.as_deref(), &live)?;
            if !opts.dry_run {
                let conn = knowledge_bank::get_db()
                    .lock()
                    .map_err(|e| ColimaError::from(format!("DB lock: {e}")))?;
                upsert_snapshot_row(&conn, &profile, target, &entries, "init")?;
            }
            target_snap = Some(ModeSnapshotRow {
                containers: entries,
                updated_at: now_secs(),
                source: "init".to_owned(),
            });
        }
    }

    let use_vm_link = opts.apply_vm_resources.unwrap_or(state.link_vm_resources);
    let defaults = default_vm_profiles();
    let target_vm = resolve_vm_profile(&state.vm_profiles, &defaults, target);
    let colima_snap = if use_vm_link {
        colima_config::get_colima_config(profile.clone()).await.ok()
    } else {
        None
    };
    let vm_change = colima_snap
        .as_ref()
        .and_then(|snap| compute_vm_change_plan_from_snap(snap, &target_vm));

    let mut plan = compute_switch_plan(
        previous,
        target,
        target_snap.as_ref(),
        &live,
        &state.pinned_containers,
        vm_change.clone(),
    );

    if plan.needs_init || opts.dry_run {
        return Ok(ModeSwitchResult {
            previous_mode: previous,
            active_mode: previous,
            needs_init: plan.needs_init,
            dry_run: opts.dry_run,
            started: Vec::new(),
            stopped: Vec::new(),
            unchanged: plan.unchanged.clone(),
            missing: plan.missing.clone(),
            failed: Vec::new(),
            vm_config_updated: false,
            vm_restarted: false,
            vm_restart_required: plan
                .vm_resource_change
                .as_ref()
                .is_some_and(|v| v.requires_vm_restart),
            plan,
            overview: None,
        });
    }

    // Apply colima.yaml CPU/RAM target (preserving unmanaged fields such as vmType, mountType, arch, kubernetes.enabled).
    let mut vm_config_updated = false;
    let mut vm_restarted = false;
    let mut vm_restart_required = false;
    let mut vm_restart_failed = false;
    let mut vm_errors: Vec<String> = Vec::new();
    if let Some(ref vc) = vm_change {
        if vc.will_change {
            let snap_res = match colima_snap.clone() {
                Some(s) => Ok(s),
                None => colima_config::get_colima_config(profile.clone()).await,
            };
            match snap_res {
                Ok(snap) => {
                    let changes = colima_config::ConfigChanges {
                        cpu: Some(u64::from(target_vm.cpu)),
                        memory: Some(u64::from(target_vm.memory_gib)),
                        ..colima_config::ConfigChanges::default()
                    };
                    match colima_config::apply_colima_config(profile.clone(), changes, snap.mtime)
                        .await
                    {
                        Ok(applied) => {
                            let err_issues: Vec<String> = applied
                                .issues
                                .iter()
                                .filter(|i| i.severity == colima_config::IssueSeverity::Error)
                                .map(|i| format!("vm config {}: {}", i.field, i.message))
                                .collect();
                            if !err_issues.is_empty() {
                                vm_errors.extend(err_issues);
                                vm_restart_required = true;
                            } else if !applied.changes.is_empty() {
                                vm_config_updated = true;
                                let should_restart =
                                    opts.apply_vm_restart.unwrap_or(state.auto_restart_vm);
                                if should_restart {
                                    // Stopping an already-stopped VM is harmless; start_instance_cli
                                    // reads the updated colima.yaml without overriding vmType/mountType/arch.
                                    let _ = colima::stop_instance_inner(profile.clone(), false).await;
                                    crate::poller::broadcast_instances_now().await;
                                    match colima::start_instance_cli(profile.clone()).await {
                                        Ok(_) => {
                                            vm_restarted = true;
                                            crate::docker_state::notify_instance_started(&profile);
                                            crate::poller::broadcast_instances_now().await;
                                            live = wait_for_docker_ready().await;
                                            plan = compute_switch_plan(
                                                previous,
                                                target,
                                                target_snap.as_ref(),
                                                &live,
                                                &state.pinned_containers,
                                                vm_change.clone(),
                                            );
                                        }
                                        Err(e) => {
                                            let (rolled_back, rollback_detail) =
                                                if let Some(ref backup_path) = applied.backup_path {
                                                    match rollback_profile_config(&profile, backup_path) {
                                                        Ok(()) => (
                                                            true,
                                                            format!("Saga rollback restored colima.yaml from {backup_path}"),
                                                        ),
                                                        Err(re) => (
                                                            false,
                                                            format!("Saga rollback failed to restore colima.yaml from {backup_path}: {re}"),
                                                        ),
                                                    }
                                                } else {
                                                    (false, "Saga rollback skipped: no backup path recorded".to_owned())
                                                };
                                            if rolled_back {
                                                vm_config_updated = false;
                                            }
                                            vm_errors.push(format!("vm restart: {e}; {rollback_detail}"));
                                            activity::record(activity::ActivityEntry {
                                                kind: activity::ActivityKind::Lifecycle,
                                                verb: "container_mode_vm_rollback".to_owned(),
                                                target_kind: "instance".to_owned(),
                                                target: profile.clone(),
                                                target_name: format!("{profile}:{}", target.as_str()),
                                                actor: activity::ActivityActor::App,
                                                outcome: if rolled_back {
                                                    activity::ActivityOutcome::Ok
                                                } else {
                                                    activity::ActivityOutcome::Failed
                                                },
                                                detail: format!("VM restart failed ({e}); {rollback_detail}"),
                                                duration_ms: None,
                                            });
                                            crate::poller::broadcast_instances_now().await;
                                            vm_restart_required = true;
                                            vm_restart_failed = true;
                                        }
                                    }
                                } else {
                                    vm_restart_required = true;
                                }
                            }
                        }
                        Err(e) => {
                            vm_errors.push(format!("vm config apply: {e}"));
                            vm_restart_required = true;
                        }
                    }
                }
                Err(e) => {
                    vm_errors.push(format!("vm config read: {e}"));
                    vm_restart_required = true;
                }
            }
        }
    }

    let (stopped, start_list, mut failed) = if vm_restart_failed {
        (Vec::new(), Vec::new(), Vec::new())
    } else {
        let stop_targets: Vec<LiveContainer> = live
            .iter()
            .filter(|c| plan.to_stop.contains(&c.name))
            .cloned()
            .collect();
        let start_targets: Vec<LiveContainer> = live
            .iter()
            .filter(|c| plan.to_start.contains(&c.name))
            .cloned()
            .collect();

        if target.rank() < previous.rank() {
            // Scaling DOWN: stop surplus containers first to free RAM before starting missing ones.
            let (st_ok, mut st_err) = run_stop_batch(&stop_targets).await;
            let (up_ok, up_err) = run_start_batch(&start_targets).await;
            st_err.extend(up_err);
            (st_ok, up_ok, st_err)
        } else {
            // Scaling UP / same tier: start target containers first, then stop surplus.
            let (up_ok, mut up_err) = run_start_batch(&start_targets).await;
            let (st_ok, st_err) = run_stop_batch(&stop_targets).await;
            up_err.extend(st_err);
            (st_ok, up_ok, up_err)
        }
    };
    failed.extend(vm_errors);
    failed.sort();

    state.active_mode = target;
    state.last_switched_at = now_secs();
    {
        let conn = knowledge_bank::get_db()
            .lock()
            .map_err(|e| ColimaError::from(format!("DB lock: {e}")))?;
        upsert_state_row(&conn, &profile, &state)?;
    }

    activity::record(activity::ActivityEntry {
        kind: activity::ActivityKind::Lifecycle,
        verb: "container_mode_switch".to_owned(),
        target_kind: "instance".to_owned(),
        target: profile.clone(),
        target_name: format!("{profile}:{}", target.as_str()),
        actor: activity::ActivityActor::User,
        outcome: if failed.is_empty() {
            activity::ActivityOutcome::Ok
        } else {
            activity::ActivityOutcome::Failed
        },
        detail: format!(
            "Switched {} -> {} (started {}, stopped {}, unchanged {}, missing {})",
            previous.as_str(),
            target.as_str(),
            start_list.len(),
            stopped.len(),
            plan.unchanged.len(),
            plan.missing.len(),
        ),
        duration_ms: None,
    });

    let raw_live = containers::list_containers_inner(true)
        .await
        .unwrap_or_default();
    crate::docker_state::broadcast_containers_now(raw_live.clone()).await;
    let fresh_live = parse_live_containers(raw_live);
    let mut fresh_overview = {
        let conn = knowledge_bank::get_db()
            .lock()
            .map_err(|e| ColimaError::from(format!("DB lock: {e}")))?;
        build_overview(&conn, &profile, &fresh_live)?
    };
    if vm_config_updated {
        fresh_overview.current_vm_cpu = Some(target_vm.cpu);
        fresh_overview.current_vm_memory_gib = Some(target_vm.memory_gib);
    } else if let Some(ref snap) = colima_snap {
        let cpu = snap.values.get("cpu").and_then(Value::as_u64).unwrap_or(0) as u32;
        let mem = snap.values.get("memory").and_then(Value::as_u64).unwrap_or(0) as u32;
        fresh_overview.current_vm_cpu = (cpu > 0).then_some(cpu);
        fresh_overview.current_vm_memory_gib = (mem > 0).then_some(mem);
    } else {
        enrich_overview_vm(&mut fresh_overview, &profile).await;
    }
    emit_modes_updated(&fresh_overview);
    crate::poller::broadcast_instances_now().await;

    Ok(ModeSwitchResult {
        previous_mode: previous,
        active_mode: target,
        needs_init: false,
        dry_run: false,
        started: start_list,
        stopped,
        unchanged: plan.unchanged.clone(),
        missing: plan.missing.clone(),
        failed,
        vm_config_updated,
        vm_restarted,
        vm_restart_required,
        plan,
        overview: Some(fresh_overview),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_live(id: &str, name: &str, state: &str, proj: Option<&str>, svc: Option<&str>) -> LiveContainer {
        LiveContainer {
            id: id.to_owned(),
            name: name.to_owned(),
            image: "alpine:3.20".to_owned(),
            state: state.to_owned(),
            status: if state == "running" {
                "Up 2 minutes".to_owned()
            } else if state == "paused" {
                "Up 2 minutes (Paused)".to_owned()
            } else {
                "Exited (0) 1 minute ago".to_owned()
            },
            compose_project: proj.map(str::to_owned),
            compose_service: svc.map(str::to_owned),
        }
    }

    #[test]
    fn mode_parsing_and_host_defaults() {
        assert_eq!(ContainerMode::parse("min").unwrap(), ContainerMode::Minimum);
        assert_eq!(ContainerMode::parse("NORMAL").unwrap(), ContainerMode::Normal);
        assert_eq!(ContainerMode::parse("maximum").unwrap(), ContainerMode::Maximum);
        assert!(ContainerMode::parse("turbo").is_err());

        let defs = default_vm_profiles_for_host(12, 32);
        assert_eq!(defs["minimum"], VmModeResourceTarget { cpu: 3, memory_gib: 8 });
        assert_eq!(defs["normal"], VmModeResourceTarget { cpu: 6, memory_gib: 16 });
        assert_eq!(defs["maximum"], VmModeResourceTarget { cpu: 9, memory_gib: 24 });
    }

    #[test]
    fn matches_by_name_then_compose_label_then_id() {
        let live = vec![
            mk_live("aaa111", "db-renamed", "exited", Some("app"), Some("postgres")),
            mk_live("bbb222", "redis", "running", None, None),
            mk_live("ccc333", "worker-new", "exited", None, None),
        ];

        let by_name = ModeContainerEntry {
            name: "/redis".to_owned(),
            last_id: "old".to_owned(),
            image: String::new(),
            compose_project: None,
            compose_service: None,
            desired_state: "running".to_owned(),
        };
        assert_eq!(match_live_container(&by_name, &live).unwrap().id, "bbb222");

        let by_compose = ModeContainerEntry {
            name: "app-postgres-1".to_owned(),
            last_id: "stale-id".to_owned(),
            image: String::new(),
            compose_project: Some("app".to_owned()),
            compose_service: Some("postgres".to_owned()),
            desired_state: "running".to_owned(),
        };
        assert_eq!(match_live_container(&by_compose, &live).unwrap().id, "aaa111");

        let by_id = ModeContainerEntry {
            name: "worker-old".to_owned(),
            last_id: "ccc333".to_owned(),
            image: String::new(),
            compose_project: None,
            compose_service: None,
            desired_state: "running".to_owned(),
        };
        assert_eq!(match_live_container(&by_id, &live).unwrap().id, "ccc333");
    }

    #[test]
    fn plan_preserves_pinned_shared_and_reports_missing() {
        let live = vec![
            mk_live("1", "proxy", "running", None, None),
            mk_live("2", "api", "running", None, None),
            mk_live("3", "worker", "running", None, None),
            mk_live("4", "grafana", "exited", None, None),
        ];
        let target = ModeSnapshotRow {
            containers: vec![
                mk_live("2", "api", "running", None, None).to_entry(),
                mk_live("4", "grafana", "exited", None, None).to_entry(),
                mk_live("9", "deleted-svc", "running", None, None).to_entry(),
            ],
            updated_at: 100,
            source: "switch".to_owned(),
        };

        let plan = compute_switch_plan(
            ContainerMode::Normal,
            ContainerMode::Minimum,
            Some(&target),
            &live,
            &["/proxy".to_owned()],
            None,
        );
        assert!(!plan.needs_init);
        assert_eq!(plan.to_start, vec!["grafana"]);
        assert_eq!(plan.to_stop, vec!["worker"]);
        assert_eq!(plan.unchanged, vec!["api", "proxy"]);
        assert_eq!(plan.missing, vec!["deleted-svc"]);
    }

    #[test]
    fn plan_flags_needs_init_when_snapshot_absent() {
        let live = vec![mk_live("1", "redis", "running", None, None)];
        let plan = compute_switch_plan(
            ContainerMode::Normal,
            ContainerMode::Minimum,
            None,
            &live,
            &[],
            None,
        );
        assert!(plan.needs_init);
        assert!(plan.to_start.is_empty());
        assert!(plan.to_stop.is_empty());
        assert_eq!(plan.current_running, vec!["redis"]);
        assert_eq!(plan.all_existing, vec!["redis"]);
    }

    #[test]
    fn sqlite_roundtrip_state_and_snapshots() {
        let conn = Connection::open_in_memory().unwrap();
        init_tables(&conn);

        let mut state = load_state_row(&conn, "default").unwrap();
        assert_eq!(state.active_mode, ContainerMode::Normal);
        assert!(state.auto_save);
        assert!(state.link_vm_resources);
        assert!(!state.link_vm_explicit);

        state.active_mode = ContainerMode::Minimum;
        state.link_vm_resources = false;
        state.link_vm_explicit = true;
        state.pinned_containers = vec!["traefik".to_owned()];
        upsert_state_row(&conn, "default", &state).unwrap();

        // Re-running init_tables migration must preserve explicit opt-out.
        init_tables(&conn);
        let reloaded = load_state_row(&conn, "default").unwrap();
        assert!(!reloaded.link_vm_resources);
        assert!(reloaded.link_vm_explicit);

        let entries = vec![mk_live("1", "traefik", "running", None, None).to_entry()];
        upsert_snapshot_row(&conn, "default", ContainerMode::Minimum, &entries, "manual").unwrap();

        let overview = build_overview(&conn, "default", &[mk_live("1", "traefik", "running", None, None)]).unwrap();
        assert_eq!(overview.active_mode, ContainerMode::Minimum);
        assert!(!overview.link_vm_resources);
        assert!(overview.in_sync);
        assert_eq!(overview.pinned_containers, vec!["traefik"]);
        assert!(overview.modes[0].initialized);
        assert_eq!(overview.modes[0].saved_count, 1);
        assert!(!overview.modes[1].initialized);

        delete_snapshot_row(&conn, "default", ContainerMode::Minimum).unwrap();
        assert!(load_snapshot_row(&conn, "default", ContainerMode::Minimum).unwrap().is_none());
    }

    #[test]
    fn legacy_unexplicit_vm_link_row_upgrades_to_enabled() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE container_mode_state (
                instance_profile TEXT PRIMARY KEY,
                active_mode TEXT NOT NULL DEFAULT 'normal',
                auto_save INTEGER NOT NULL DEFAULT 1,
                confirm_before_switch INTEGER NOT NULL DEFAULT 0,
                link_vm_resources INTEGER NOT NULL DEFAULT 0,
                auto_restart_vm INTEGER NOT NULL DEFAULT 0,
                pinned_containers_json TEXT NOT NULL DEFAULT '[]',
                vm_profiles_json TEXT NOT NULL DEFAULT '{}',
                last_switched_at INTEGER NOT NULL DEFAULT 0
            );
            INSERT INTO container_mode_state (instance_profile, link_vm_resources) VALUES ('default', 0);",
        )
        .unwrap();

        init_tables(&conn);
        let migrated = load_state_row(&conn, "default").unwrap();
        assert!(migrated.link_vm_resources);
        assert!(!migrated.link_vm_explicit);
    }

    fn mk_host(cpu: u32, mem: u32, free_disk: u32) -> system::HostSpecs {
        system::HostSpecs {
            cpu_cores: cpu,
            memory_gib: mem,
            disk_free_gib: free_disk,
            disk_total_gib: free_disk * 2,
            arch: "x86_64".to_owned(),
            model: "TestMac".to_owned(),
        }
    }

    #[test]
    fn hardware_calibrated_suggestions_scale_and_respect_k8s_floor() {
        for (cpu, mem, k8s) in [(4, 8, false), (8, 16, true), (16, 64, false), (16, 64, true)] {
            let host = mk_host(cpu, mem, 120);
            let (max_cpu, max_mem) = safe_vm_bounds(&host);
            let sug = build_hardware_calibrated_suggestion("default", &host, "avx2", Some(4), Some(8), k8s, 6, 3);
            assert_eq!(sug.source, "hardware-calibrated");
            let min = &sug.modes["minimum"];
            let norm = &sug.modes["normal"];
            let max = &sug.modes["maximum"];
            assert!(min.cpu >= 1 && min.cpu <= norm.cpu && norm.cpu <= max.cpu && max.cpu <= max_cpu);
            assert!(min.memory_gib >= 2 && min.memory_gib <= norm.memory_gib && norm.memory_gib <= max.memory_gib && max.memory_gib <= max_mem);
            if k8s {
                assert!(min.cpu >= 2 && min.memory_gib >= 4);
            }
        }
    }

    #[test]
    fn parse_and_clamp_ai_suggestion_handles_fences_overalloc_non_monotonic_and_bad_input() {
        let host = mk_host(16, 64, 200);
        let baseline = build_hardware_calibrated_suggestion("default", &host, "avx2", Some(8), Some(32), false, 4, 2);

        let fenced = "```json\n{\"summary\":\"Tuned for 16C/64G\",\"modes\":{\"minimum\":{\"cpu\":10,\"memoryGib\":12,\"rationale\":\"light\"},\"normal\":{\"cpu\":6,\"memoryGib\":60,\"rationale\":\"daily\"},\"maximum\":{\"cpu\":32,\"memoryGib\":128,\"rationale\":\"heavy\"}}}\n```";
        let ok = parse_and_clamp_ai_suggestion(fenced, &host, false, &baseline).unwrap();
        let (max_cpu, max_mem) = safe_vm_bounds(&host);
        assert_eq!(ok.summary, "Tuned for 16C/64G");
        assert_eq!(ok.modes["minimum"].cpu, 10);
        assert_eq!(ok.modes["normal"].cpu, 10, "non-monotonic normal cpu raised to minimum");
        assert_eq!(ok.modes["maximum"].cpu, max_cpu, "over-allocated cpu clamped to safe cap");
        assert_eq!(ok.modes["normal"].memory_gib, max_mem);
        assert_eq!(ok.modes["maximum"].memory_gib, max_mem);

        let bad_float = "{\"modes\":{\"minimum\":{\"cpu\":2.5,\"memoryGib\":8},\"normal\":{\"cpu\":6,\"memoryGib\":24},\"maximum\":{\"cpu\":10,\"memoryGib\":40}}}";
        assert!(parse_and_clamp_ai_suggestion(bad_float, &host, false, &baseline).is_err());

        assert!(parse_and_clamp_ai_suggestion("not json at all", &host, false, &baseline).is_err());
    }

    #[test]
    fn mode_switch_result_supports_optional_overview_roundtrip() {
        let conn = Connection::open_in_memory().unwrap();
        init_tables(&conn);
        let ov = build_overview(&conn, "default", &[]).unwrap();
        let plan = compute_switch_plan(ContainerMode::Normal, ContainerMode::Minimum, None, &[], &[], None);

        let without = ModeSwitchResult {
            previous_mode: ContainerMode::Normal,
            active_mode: ContainerMode::Normal,
            needs_init: true,
            dry_run: true,
            started: Vec::new(),
            stopped: Vec::new(),
            unchanged: Vec::new(),
            missing: Vec::new(),
            failed: Vec::new(),
            vm_config_updated: false,
            vm_restarted: false,
            vm_restart_required: false,
            plan: plan.clone(),
            overview: None,
        };
        let v_without = serde_json::to_value(&without).unwrap();
        assert!(v_without.get("overview").is_none());
        let back_without: ModeSwitchResult = serde_json::from_value(v_without).unwrap();
        assert!(back_without.overview.is_none());

        let with = ModeSwitchResult { overview: Some(ov), ..without };
        let v_with = serde_json::to_value(&with).unwrap();
        assert_eq!(v_with["overview"]["activeMode"], "normal");
        let back_with: ModeSwitchResult = serde_json::from_value(v_with).unwrap();
        assert_eq!(back_with.overview.unwrap().profile, "default");
    }

    #[test]
    fn restore_config_from_backup_atomically_reverts_yaml() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("colima-ui-saga-rollback-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();

        let target = dir.join("colima.yaml");
        let backup = dir.join("colima.yaml.1700000000.bak");
        let original = "cpu: 4\nmemory: 8\ndisk: 60\n";
        let mutated = "cpu: 12\nmemory: 32\ndisk: 60\n";

        std::fs::write(&backup, original).unwrap();
        std::fs::write(&target, mutated).unwrap();

        restore_config_from_backup(&backup, &target).expect("rollback should succeed");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), original);

        // Missing backup returns Err without corrupting current config.
        let missing = dir.join("nonexistent.bak");
        assert!(restore_config_from_backup(&missing, &target).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), original);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
