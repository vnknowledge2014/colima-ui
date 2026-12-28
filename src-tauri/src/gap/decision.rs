//! Non-generative System-1 decision evaluator for `Query.gap.decide` (`GQL-025`, `INV-17`, `ADR-046`, `GAP v2.0.1` / `M19` / `RTE-047`).
//!
//! Produces deterministic calibrated `CHOICE`, `SCORE`, and `NOUL` (including optional
//! 2-key `{true, false}` criteria) classifications with strictly `output_tokens: 0`
//! (no prose generation). Powers ColimaUI `why-stopped`, `self-heal` risk gating, and
//! GraphQL-vs-AI routing decisions.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use gap_core::config::Profile;
use gap_core::context::RequestContext;
use gap_core::decision::{
    DecideBatchRequest, DecisionAnswerView, DecisionBatchView, DecisionCriterionInput,
    DecisionEvaluationService, DecisionProbabilityView, DecisionQuestionKind, DecisionStatus,
};
use gap_core::error::GapResult;
use gap_core::secret::SecretString;
use gap_core::traits::BoxFuture;
use gap_server::wiring_s1::{Precision, S1BackendMode, S1WiringConfig, wire_s1_discovery};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_GEMINI_DECISIONS_ENDPOINT: &str = "https://generativelanguage.googleapis.com";
pub const DEFAULT_OLLAMA_ENDPOINT: &str = "http://127.0.0.1:11434";
pub const DEFAULT_OLLAMA_S1_MODEL: &str = "laya:322m-multilingual-bf16";
const OLLAMA_DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(30);

pub const SUPPORTED_ROUTER_PROVIDERS: &[&str] = &[
    "auto",
    "ollama",
    "local",
    "laya_candle",
    "laya_serve",
    "jev",
    "jev_lts",
    "gemini_decision_1",
    "gemini_decisions",
    "receptron_laya",
    "http_sidecar",
];

/// Metadata for a `capabilities: ["decision"]` model installed on Ollama (`/api/tags`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OllamaDecisionModelInfo {
    pub name: String,
    pub family: Option<String>,
    pub size_bytes: Option<u64>,
    pub capabilities: Vec<String>,
}

/// Normalizes an Ollama base URL by stripping trailing `/api/tags`, `/v1/systemone`, `/systemone`, or `/v1`.
#[must_use]
pub fn normalize_ollama_base_url(raw: &str) -> String {
    let mut trimmed = raw.trim().trim_end_matches('/').to_owned();
    for suffix in ["/api/tags", "/v1/systemone", "/systemone", "/systemOne", "/v1"] {
        if let Some(stripped) = trimmed.strip_suffix(suffix) {
            trimmed = stripped.trim_end_matches('/').to_owned();
            break;
        }
    }
    trimmed
}

fn ollama_decision_priority(info: &OllamaDecisionModelInfo) -> (u8, u64, &str) {
    let lower = info.name.to_ascii_lowercase();
    let is_cloud = lower.ends_with(":cloud");
    let family_rank = if is_cloud {
        5
    } else if lower.starts_with("laya:") || lower == "laya" {
        0
    } else if lower.starts_with("kev:") || lower == "kev" {
        1
    } else if lower.starts_with("d3:") || lower == "d3" {
        2
    } else if lower.starts_with("tev1:") || lower == "tev1" {
        3
    } else {
        4
    };
    (
        family_rank,
        info.size_bytes.unwrap_or(u64::MAX),
        info.name.as_str(),
    )
}

/// Parses Ollama `/api/tags` JSON and returns installed `decision` models sorted by readiness priority.
pub fn parse_ollama_tags_decision_models(
    raw_json: &str,
) -> Result<Vec<OllamaDecisionModelInfo>, String> {
    let parsed: Value =
        serde_json::from_str(raw_json).map_err(|e| format!("invalid Ollama /api/tags JSON: {e}"))?;
    let models = parsed
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| "Ollama /api/tags response missing `models` array".to_owned())?;

    let mut out = Vec::new();
    for entry in models {
        let Some(name) = entry
            .get("name")
            .or_else(|| entry.get("model"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let caps: Vec<String> = entry
            .get("capabilities")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            });

        let lower_name = name.to_ascii_lowercase();
        let has_decision_cap = if !caps.is_empty() {
            caps.iter().any(|c| c.eq_ignore_ascii_case("decision"))
        } else {
            lower_name.starts_with("laya:")
                || lower_name.starts_with("kev:")
                || lower_name.starts_with("d3:")
                || lower_name.starts_with("tev1:")
                || lower_name.starts_with("jev:")
        };
        if !has_decision_cap {
            continue;
        }

        let family = entry
            .get("details")
            .and_then(|d| d.get("family"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let size_bytes = entry.get("size").and_then(Value::as_u64);
        out.push(OllamaDecisionModelInfo {
            name: name.to_owned(),
            family,
            size_bytes,
            capabilities: caps,
        });
    }

    out.sort_by(|a, b| ollama_decision_priority(a).cmp(&ollama_decision_priority(b)));
    Ok(out)
}

type OllamaDiscoveryCache = Option<(String, Instant, Vec<OllamaDecisionModelInfo>)>;

fn ollama_discovery_cache() -> &'static RwLock<OllamaDiscoveryCache> {
    static CACHE: std::sync::OnceLock<RwLock<OllamaDiscoveryCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(None))
}

/// Asynchronously probes Ollama `{base_url}/api/tags` (bypassing OS proxies) with a 30s cache.
/// Never performs network I/O in test environments.
pub async fn discover_ollama_decision_models_async(
    base_url: &str,
    timeout: Duration,
) -> Result<Vec<OllamaDecisionModelInfo>, String> {
    if cfg!(test) || crate::path_util::is_test_environment() {
        return Ok(Vec::new());
    }
    let base = normalize_ollama_base_url(base_url);
    if base.is_empty() {
        return Err("Ollama base URL is empty".to_owned());
    }
    if let Ok(guard) = ollama_discovery_cache().read() {
        if let Some((ref cached_base, fetched_at, ref models)) = *guard {
            if cached_base == &base && fetched_at.elapsed() < OLLAMA_DISCOVERY_CACHE_TTL {
                return Ok(models.clone());
            }
        }
    }

    let url = format!("{base}/api/tags");
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(timeout.clamp(Duration::from_millis(200), Duration::from_secs(10)))
        .build()
        .map_err(|e| format!("failed to build Ollama HTTP client: {e}"))?;
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("failed to reach Ollama at {base}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Ollama /api/tags returned HTTP {}", resp.status()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("failed to read Ollama /api/tags body: {e}"))?;
    let parsed = parse_ollama_tags_decision_models(&body)?;
    if let Ok(mut guard) = ollama_discovery_cache().write() {
        *guard = Some((base, Instant::now(), parsed.clone()));
    }
    Ok(parsed)
}

#[derive(Debug, Default, Clone)]
pub struct ColimaDecisionService;

impl ColimaDecisionService {
    pub fn new() -> Self {
        Self
    }
}

fn score_text_overlap(state_lower: &str, instr_lower: &str, criterion: &DecisionCriterionInput) -> f32 {
    let state_folded = crate::commands::s1_offload::fold_vi_to_ascii(state_lower);
    let instr_folded = crate::commands::s1_offload::fold_vi_to_ascii(instr_lower);
    let c_key = criterion.key.to_ascii_lowercase();
    let c_desc = crate::commands::s1_offload::fold_vi_to_ascii(&criterion.description);
    let mut score = 0.25_f32;

    for token in c_key
        .split(|c: char| !c.is_ascii_alphanumeric())
        .chain(c_desc.split(|c: char| !c.is_ascii_alphanumeric()))
        .filter(|t| t.len() >= 2)
    {
        if state_folded.contains(token) {
            score += 0.35;
        }
        if instr_folded.contains(token) {
            score += 0.2;
        }
    }

    // Domain heuristics for common ColimaUI triage states (EN + VI folded).
    if (c_key.contains("oom") || c_desc.contains("oom") || c_desc.contains("memory"))
        && (state_folded.contains("137") || state_folded.contains("oom") || state_folded.contains("out of memory"))
    {
        score += 1.5;
    }
    if (c_key.contains("crash") || c_key.contains("exit") || c_desc.contains("exit"))
        && (state_folded.contains("exit") || state_folded.contains("exited") || state_folded.contains("1"))
    {
        score += 0.8;
    }
    if (c_key.contains("fast") || c_key.contains("graphql") || c_key.contains("deterministic"))
        && (instr_folded.contains("route") || instr_folded.contains("dispatch"))
        && !state_folded.contains("ambiguous")
    {
        score += 0.7;
    }
    if (c_key.contains("safe") || c_key.contains("allow"))
        && (state_folded.contains("healthy") || state_folded.contains("\"safe\":true") || state_folded.contains("\"ready\":true"))
    {
        score += 1.0;
    }
    if (c_key.contains("risk") || c_key.contains("deny") || c_key.contains("block") || c_key.contains("critical"))
        && (state_folded.contains("critical") || state_folded.contains("irreversible") || state_folded.contains("tainted"))
    {
        score += 1.2;
    }

    // EN/VI operational intent synonyms for offline fallback routing.
    let has_list_verb = state_folded.contains("list")
        || state_folded.contains("show")
        || state_folded.contains("liet ke")
        || state_folded.contains("xem")
        || state_folded.contains("danh sach");
    if c_key == "list_containers"
        && (has_list_verb || state_folded.contains("/ps"))
        && (state_folded.contains("container") || state_folded.contains("thung chua"))
    {
        score += 1.8;
    }
    if c_key == "list_instances"
        && (has_list_verb || state_folded.contains("instances"))
        && (state_folded.contains("instance") || state_folded.contains("may ao") || state_folded.contains("vm"))
    {
        score += 1.8;
    }
    if c_key == "mode_status"
        && (state_folded.contains("mode") || state_folded.contains("che do"))
        && (state_folded.contains("status") || state_folded.contains("check") || state_folded.contains("trang thai"))
    {
        score += 1.8;
    }
    if c_key == "mode_minimum"
        && (state_folded.contains("mode") || state_folded.contains("che do") || state_folded.contains("chuyen"))
        && (state_folded.contains("minimum") || state_folded.contains("minimal") || state_folded.contains("nhe"))
    {
        score += 1.8;
    }
    if c_key == "mode_normal"
        && (state_folded.contains("mode") || state_folded.contains("che do") || state_folded.contains("chuyen"))
        && (state_folded.contains("normal") || state_folded.contains("standard") || state_folded.contains("binh thuong"))
    {
        score += 1.8;
    }
    if c_key == "mode_maximum"
        && (state_folded.contains("mode") || state_folded.contains("che do") || state_folded.contains("chuyen"))
        && (state_folded.contains("maximum") || state_folded.contains("max") || state_folded.contains("toi da"))
    {
        score += 1.8;
    }
    if c_key == "health_status"
        && (state_folded.contains("health")
            || state_folded.contains("status")
            || state_folded.contains("suc khoe")
            || state_folded.contains("trang thai")
            || state_folded.contains("supervisor"))
        && !state_folded.contains("mode")
        && !state_folded.contains("che do")
    {
        score += 1.6;
    }
    if c_key == "diagnose"
        && (state_folded.contains("diagnose") || state_folded.contains("chan doan") || state_folded.contains("doctor"))
    {
        score += 1.8;
    }

    score
}

fn softmax(scores: &[f32]) -> Vec<f32> {
    if scores.is_empty() {
        return Vec::new();
    }
    let max_v = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let exps: Vec<f32> = scores.iter().map(|s| (s - max_v).exp()).collect();
    let sum: f32 = exps.iter().sum::<f32>().max(1e-6);
    exps.into_iter().map(|e| e / sum).collect()
}

fn evaluate_noul(
    state_lower: &str,
    instr_lower: &str,
    criteria: &[DecisionCriterionInput],
) -> f32 {
    let mut logit = 0.0_f32;
    if state_lower.contains("\"ready\":true")
        || state_lower.contains("\"healthy\":true")
        || state_lower.contains("\"ok\":true")
        || state_lower.contains("\"safe\":true")
    {
        logit += 1.8;
    }
    if state_lower.contains("\"critical\"")
        || state_lower.contains("\"error\"")
        || state_lower.contains("irreversible")
        || state_lower.contains("oom")
        || state_lower.contains("denied")
    {
        logit -= 1.6;
    }
    if instr_lower.contains("allow") || instr_lower.contains("safe") || instr_lower.contains("heal") {
        if state_lower.contains("running") || state_lower.contains("healthy") {
            logit += 0.9;
        }
        if state_lower.contains("production") || state_lower.contains("prod") {
            logit -= 0.6;
        }
    }
    if let (Some(c_true), Some(c_false)) = (
        criteria.iter().find(|c| c.key == "true"),
        criteria.iter().find(|c| c.key == "false"),
    ) {
        let true_score = score_text_overlap(state_lower, instr_lower, c_true);
        let false_score = score_text_overlap(state_lower, instr_lower, c_false);
        logit += true_score - false_score;
    }
    if logit == 0.0 {
        // Stable non-degenerate signal weighted by non-empty state evidence.
        logit = if state_lower.len() > 2 { 0.85 } else { 0.0 };
    }
    1.0 / (1.0 + (-logit).exp())
}

impl DecisionEvaluationService for ColimaDecisionService {
    fn evaluate_decisions<'a>(
        &'a self,
        _ctx: &'a RequestContext,
        req: DecideBatchRequest,
    ) -> BoxFuture<'a, GapResult<DecisionBatchView>> {
        Box::pin(async move {
            let state_lower = req.state_jcs.to_ascii_lowercase();
            let input_tokens = ((req.state_jcs.len()
                + req
                    .questions
                    .iter()
                    .map(|q| q.instructions.len() + q.criteria.iter().map(|c| c.key.len() + c.description.len()).sum::<usize>())
                    .sum::<usize>())
                / 4)
            .max(1) as u64;

            let mut answers = Vec::with_capacity(req.questions.len());
            for q in req.questions {
                let instr_lower = q.instructions.to_ascii_lowercase();
                match q.kind {
                    DecisionQuestionKind::Choice => {
                        let raw_scores: Vec<f32> = q
                            .criteria
                            .iter()
                            .map(|c| score_text_overlap(&state_lower, &instr_lower, c))
                            .collect();
                        let probs = softmax(&raw_scores);
                        let (best_idx, best_prob) = probs
                            .iter()
                            .copied()
                            .enumerate()
                            .max_by(|a, b| a.1.total_cmp(&b.1))
                            .unwrap_or((0, 0.0));
                        let choice = q.criteria.get(best_idx).map(|c| c.key.clone());
                        let probabilities = q
                            .criteria
                            .iter()
                            .zip(probs.iter().copied())
                            .map(|(c, p)| DecisionProbabilityView {
                                key: c.key.clone(),
                                probability: p,
                            })
                            .collect();
                        answers.push(DecisionAnswerView {
                            key: q.key,
                            kind: q.kind,
                            choice,
                            score: None,
                            noul: None,
                            yes: None,
                            confidence: best_prob,
                            probabilities,
                        });
                    }
                    DecisionQuestionKind::Score => {
                        let raw_scores: Vec<f32> = q
                            .criteria
                            .iter()
                            .map(|c| score_text_overlap(&state_lower, &instr_lower, c))
                            .collect();
                        let probs = softmax(&raw_scores);
                        let expected_score: f32 = probs
                            .iter()
                            .enumerate()
                            .map(|(idx, p)| ((idx + 1) as f32) * p)
                            .sum();
                        let best_prob = probs.iter().copied().fold(0.0_f32, f32::max);
                        let probabilities = q
                            .criteria
                            .iter()
                            .zip(probs.iter().copied())
                            .map(|(c, p)| DecisionProbabilityView {
                                key: c.key.clone(),
                                probability: p,
                            })
                            .collect();
                        answers.push(DecisionAnswerView {
                            key: q.key,
                            kind: q.kind,
                            choice: None,
                            score: Some(expected_score),
                            noul: None,
                            yes: None,
                            confidence: best_prob,
                            probabilities,
                        });
                    }
                    DecisionQuestionKind::Noul => {
                        let p_true = evaluate_noul(&state_lower, &instr_lower, &q.criteria);
                        let p_false = (1.0 - p_true).max(0.0);
                        let yes = p_true >= 0.5;
                        let confidence = if yes { p_true } else { p_false };
                        answers.push(DecisionAnswerView {
                            key: q.key,
                            kind: q.kind,
                            choice: None,
                            score: None,
                            noul: Some(p_true),
                            yes: Some(yes),
                            confidence,
                            probabilities: vec![
                                DecisionProbabilityView {
                                    key: "yes".to_owned(),
                                    probability: p_true,
                                },
                                DecisionProbabilityView {
                                    key: "no".to_owned(),
                                    probability: p_false,
                                },
                            ],
                        });
                    }
                }
            }

            Ok(DecisionBatchView {
                status: DecisionStatus::Completed,
                model: "colima-s1-calibrated".to_owned(),
                router: "s1:colima-s1-calibrated".to_owned(),
                input_tokens,
                output_tokens: 0,
                answers,
                warning: None,
            })
        })
    }
}

/// Active evaluator slot held inside [`HotSwappableDecisionService`].
#[derive(Clone)]
pub struct ActiveDecisionSlot {
    pub provider: String,
    pub active_backend: String,
    pub using_native_s1: bool,
    pub degraded_warning: Option<String>,
    pub service: Arc<dyn DecisionEvaluationService>,
}

impl std::fmt::Debug for ActiveDecisionSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveDecisionSlot")
            .field("provider", &self.provider)
            .field("active_backend", &self.active_backend)
            .field("using_native_s1", &self.using_native_s1)
            .field("degraded_warning", &self.degraded_warning)
            .finish_non_exhaustive()
    }
}

/// Zero-restart hot-swappable `DecisionEvaluationService` backed by native `gap-s1`
/// (`LayaCandle`, `LayaServe`, `Jev`, `JevLts`, `GeminiDecision1`, `GeminiDecisions`,
/// `ReceptronLaya`, `HttpSidecar`) or ColimaUI's local calibrated fallback (`output_tokens == 0`).
#[derive(Debug, Clone)]
pub struct HotSwappableDecisionService {
    slot: Arc<RwLock<ActiveDecisionSlot>>,
}

/// Resilient wrapper that executes a primary neural System-1 evaluator and falls back cleanly
/// to [`ColimaDecisionService`] (`output_tokens == 0`) on error, degradation, or empty answers.
#[derive(Debug, Clone)]
pub struct FallbackDecisionService {
    primary: Arc<dyn DecisionEvaluationService>,
    fallback: Arc<ColimaDecisionService>,
    label: String,
}

impl FallbackDecisionService {
    pub fn new(primary: Arc<dyn DecisionEvaluationService>, label: String) -> Self {
        Self {
            primary,
            fallback: Arc::new(ColimaDecisionService::new()),
            label,
        }
    }
}

impl DecisionEvaluationService for FallbackDecisionService {
    fn evaluate_decisions<'a>(
        &'a self,
        ctx: &'a RequestContext,
        req: DecideBatchRequest,
    ) -> BoxFuture<'a, GapResult<DecisionBatchView>> {
        Box::pin(async move {
            let fallback_req = req.clone();
            let reason = match self.primary.evaluate_decisions(ctx, req).await {
                Ok(mut batch)
                    if batch.status == DecisionStatus::Completed && !batch.answers.is_empty() =>
                {
                    batch.output_tokens = 0;
                    return Ok(batch);
                }
                Ok(batch) => batch
                    .warning
                    .unwrap_or_else(|| format!("primary `{}` returned {:?}", self.label, batch.status)),
                Err(err) => err.message().to_owned(),
            };
            let mut fb = self.fallback.evaluate_decisions(ctx, fallback_req).await?;
            fb.output_tokens = 0;
            fb.warning = Some(format!(
                "primary System-1 `{}` degraded ({reason}); used local calibrated fallback",
                self.label
            ));
            Ok(fb)
        })
    }
}

impl HotSwappableDecisionService {
    pub fn new(slot: ActiveDecisionSlot) -> Self {
        Self {
            slot: Arc::new(RwLock::new(slot)),
        }
    }

    pub fn from_settings(settings: &crate::gap::GapRouterSettings, base_dir: &Path) -> Self {
        Self::new(build_decision_slot(settings, base_dir))
    }

    pub fn from_settings_with_discovered(
        settings: &crate::gap::GapRouterSettings,
        base_dir: &Path,
        discovered: &[OllamaDecisionModelInfo],
    ) -> Self {
        Self::new(build_decision_slot_with_discovered(settings, base_dir, discovered))
    }

    pub fn swap(&self, next: ActiveDecisionSlot) {
        if let Ok(mut guard) = self.slot.write() {
            *guard = next;
        }
    }

    pub fn snapshot_meta(&self) -> (String, String, bool, Option<String>) {
        match self.slot.read() {
            Ok(guard) => (
                guard.provider.clone(),
                guard.active_backend.clone(),
                guard.using_native_s1,
                guard.degraded_warning.clone(),
            ),
            Err(_) => (
                "local".to_owned(),
                "local:colima-s1-calibrated".to_owned(),
                false,
                Some("decision router lock poisoned".to_owned()),
            ),
        }
    }
}

impl DecisionEvaluationService for HotSwappableDecisionService {
    fn evaluate_decisions<'a>(
        &'a self,
        ctx: &'a RequestContext,
        req: DecideBatchRequest,
    ) -> BoxFuture<'a, GapResult<DecisionBatchView>> {
        // Clone the Arc and drop the RwLock guard strictly before any `.await`.
        let svc = match self.slot.read() {
            Ok(guard) => Arc::clone(&guard.service),
            Err(_) => Arc::new(ColimaDecisionService::new()),
        };
        Box::pin(async move { svc.evaluate_decisions(ctx, req).await })
    }
}

fn resolve_api_key_from_env(env_name: Option<&str>) -> (Option<SecretString>, Option<String>) {
    let Some(name) = env_name.map(str::trim).filter(|s| !s.is_empty()) else {
        return (None, None);
    };
    match std::env::var(name) {
        Ok(val) if !val.trim().is_empty() => (Some(SecretString::new(val)), None),
        _ => (
            None,
            Some(format!(
                "environment variable `{name}` is not set (INV-15: configure env var, never store raw keys)"
            )),
        ),
    }
}

/// Builds an [`ActiveDecisionSlot`] wiring native `gap_server::wiring_s1::wire_s1_discovery`
/// for all GraphProtocol v2.0.1 System-1 providers or [`ColimaDecisionService`] for `"local"`.
pub fn build_decision_slot(
    settings: &crate::gap::GapRouterSettings,
    base_dir: &Path,
) -> ActiveDecisionSlot {
    build_decision_slot_with_discovered(settings, base_dir, &[])
}

/// Builds an [`ActiveDecisionSlot`] using pre-discovered local Ollama `decision` models so
/// async callers never block Tokio worker threads.
pub fn build_decision_slot_with_discovered(
    settings: &crate::gap::GapRouterSettings,
    base_dir: &Path,
    discovered: &[OllamaDecisionModelInfo],
) -> ActiveDecisionSlot {
    let provider = settings.provider.trim().to_ascii_lowercase();
    if provider == "local" {
        return ActiveDecisionSlot {
            provider,
            active_backend: "local:colima-s1-calibrated".to_owned(),
            using_native_s1: false,
            degraded_warning: None,
            service: Arc::new(ColimaDecisionService::new()),
        };
    }

    let mut cfg = S1WiringConfig::from_profile(Profile::Dev);
    cfg.discovery.s1_timeout_ms = settings.timeout_ms.clamp(50, 30_000);
    cfg.secret_redactor = Some(Arc::new(gap_sec::vault::Redactor::new()));
    cfg.use_system_ca_bundle = true;
    cfg.pqc_tls_mode = settings.pqc_tls_mode.clone();

    let model = settings
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let raw_endpoint = settings
        .endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let (api_key, env_warn) = resolve_api_key_from_env(settings.api_key_env.as_deref());

    if provider == "auto" {
        if cfg!(test) || crate::path_util::is_test_environment() || discovered.is_empty() {
            return ActiveDecisionSlot {
                provider,
                active_backend: "local:colima-s1-calibrated".to_owned(),
                using_native_s1: false,
                degraded_warning: None,
                service: Arc::new(ColimaDecisionService::new()),
            };
        }
        let chosen = model.unwrap_or_else(|| discovered[0].name.clone());
        let endpoint = normalize_ollama_base_url(
            raw_endpoint
                .as_deref()
                .unwrap_or(DEFAULT_OLLAMA_ENDPOINT),
        );
        cfg.mode = S1BackendMode::Jev {
            endpoint,
            model: Some(chosen.clone()),
            api_key,
            allow_loopback: true,
        };
        let wired = wire_s1_discovery(&cfg);
        if wired.using_s1 {
            let label = format!("ollama:{chosen}");
            return ActiveDecisionSlot {
                provider,
                active_backend: label.clone(),
                using_native_s1: true,
                degraded_warning: wired.degraded_startup_warning.or(env_warn),
                service: Arc::new(FallbackDecisionService::new(wired.decision_service, label)),
            };
        }
        return ActiveDecisionSlot {
            provider,
            active_backend: "local:colima-s1-calibrated".to_owned(),
            using_native_s1: false,
            degraded_warning: wired.degraded_startup_warning.or(env_warn),
            service: Arc::new(ColimaDecisionService::new()),
        };
    }

    if provider == "ollama" {
        let chosen = model
            .or_else(|| discovered.first().map(|m| m.name.clone()))
            .unwrap_or_else(|| DEFAULT_OLLAMA_S1_MODEL.to_owned());
        let endpoint = normalize_ollama_base_url(
            raw_endpoint
                .as_deref()
                .unwrap_or(DEFAULT_OLLAMA_ENDPOINT),
        );
        cfg.mode = S1BackendMode::Jev {
            endpoint,
            model: Some(chosen.clone()),
            api_key,
            allow_loopback: true,
        };
        let wired = wire_s1_discovery(&cfg);
        if wired.using_s1 {
            let label = format!("ollama:{chosen}");
            return ActiveDecisionSlot {
                provider,
                active_backend: label.clone(),
                using_native_s1: true,
                degraded_warning: wired.degraded_startup_warning.or(env_warn),
                service: Arc::new(FallbackDecisionService::new(wired.decision_service, label)),
            };
        }
        return ActiveDecisionSlot {
            provider,
            active_backend: "local:colima-s1-calibrated".to_owned(),
            using_native_s1: false,
            degraded_warning: wired.degraded_startup_warning.or(env_warn),
            service: Arc::new(ColimaDecisionService::new()),
        };
    }

    let mode = match provider.as_str() {
        "laya_candle" => match model.as_deref() {
            Some(raw_path) => {
                let p = PathBuf::from(raw_path);
                let weights_path = if p.is_absolute() {
                    p
                } else {
                    base_dir.join(p)
                };
                S1BackendMode::Safetensors {
                    weights_path,
                    vocab_path: None,
                    precision: Precision::F16,
                }
            }
            None => S1BackendMode::CalibratedInMemory {
                precision: Precision::F16,
            },
        },
        "laya_serve" => {
            let Some(endpoint) = raw_endpoint else {
                return missing_endpoint_slot(provider);
            };
            S1BackendMode::LayaServe {
                endpoint,
                model,
                api_key,
                allow_loopback: true,
                min_confidence: settings.min_confidence,
                max_len: settings.max_len,
            }
        }
        "jev" => {
            let Some(endpoint) = raw_endpoint else {
                return missing_endpoint_slot(provider);
            };
            S1BackendMode::Jev {
                endpoint,
                model,
                api_key,
                allow_loopback: true,
            }
        }
        "jev_lts" => {
            let Some(endpoint) = raw_endpoint else {
                return missing_endpoint_slot(provider);
            };
            S1BackendMode::JevLts {
                endpoint,
                model,
                api_key,
                allow_loopback: true,
            }
        }
        "gemini_decision_1" => S1BackendMode::GeminiDecision1 {
            endpoint: raw_endpoint.unwrap_or_else(|| DEFAULT_GEMINI_DECISIONS_ENDPOINT.to_owned()),
            model,
            api_key,
            allow_loopback: true,
        },
        "gemini_decisions" => S1BackendMode::GeminiDecisions {
            endpoint: raw_endpoint.unwrap_or_else(|| DEFAULT_GEMINI_DECISIONS_ENDPOINT.to_owned()),
            model,
            api_key,
            allow_loopback: true,
        },
        "receptron_laya" => {
            let Some(endpoint) = raw_endpoint else {
                return missing_endpoint_slot(provider);
            };
            S1BackendMode::ReceptronLaya {
                endpoint,
                model,
                allow_loopback: true,
            }
        }
        "http_sidecar" => {
            let Some(endpoint) = raw_endpoint else {
                return missing_endpoint_slot(provider);
            };
            S1BackendMode::HttpSidecar {
                endpoint,
                allow_loopback: true,
            }
        }
        other => {
            return ActiveDecisionSlot {
                provider: other.to_owned(),
                active_backend: "local:colima-s1-calibrated".to_owned(),
                using_native_s1: false,
                degraded_warning: Some(format!(
                    "unsupported System-1 provider `{other}`; falling back to local calibrated evaluator"
                )),
                service: Arc::new(ColimaDecisionService::new()),
            };
        }
    };

    cfg.mode = mode;
    let wired = wire_s1_discovery(&cfg);
    let mut warnings = Vec::new();
    if let Some(ref w) = wired.degraded_startup_warning {
        warnings.push(w.clone());
    }
    if let Some(w) = env_warn {
        warnings.push(w);
    }
    let degraded_warning = if warnings.is_empty() {
        None
    } else {
        Some(warnings.join("; "))
    };

    if wired.using_s1 {
        ActiveDecisionSlot {
            provider,
            active_backend: wired.router_id().to_owned(),
            using_native_s1: true,
            degraded_warning,
            service: wired.decision_service,
        }
    } else {
        ActiveDecisionSlot {
            provider,
            active_backend: "local:colima-s1-calibrated".to_owned(),
            using_native_s1: false,
            degraded_warning,
            service: Arc::new(ColimaDecisionService::new()),
        }
    }
}

fn missing_endpoint_slot(provider: String) -> ActiveDecisionSlot {
    ActiveDecisionSlot {
        provider: provider.clone(),
        active_backend: "local:colima-s1-calibrated".to_owned(),
        using_native_s1: false,
        degraded_warning: Some(format!(
            "remote System-1 provider `{provider}` requires an endpoint URL; using local calibrated fallback"
        )),
        service: Arc::new(ColimaDecisionService::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gap_core::decision::DecisionQuestionInput;
    use gap_core::error::{ErrorCode, GapError};

    #[derive(Debug)]
    struct FailingDecisionService;

    impl DecisionEvaluationService for FailingDecisionService {
        fn evaluate_decisions<'a>(
            &'a self,
            _ctx: &'a RequestContext,
            _req: DecideBatchRequest,
        ) -> BoxFuture<'a, GapResult<DecisionBatchView>> {
            Box::pin(async move {
                Err(GapError::new(
                    ErrorCode::DiscoveryDegraded,
                    "simulated ollama timeout",
                ))
            })
        }
    }

    #[test]
    fn normalize_ollama_base_url_strips_suffixes() {
        assert_eq!(
            normalize_ollama_base_url("http://127.0.0.1:11434/v1/systemone/"),
            "http://127.0.0.1:11434"
        );
        assert_eq!(
            normalize_ollama_base_url("http://localhost:11434/api/tags"),
            "http://localhost:11434"
        );
    }

    #[test]
    fn parse_ollama_tags_sorts_by_family_priority_and_size() {
        let raw = serde_json::json!({
            "models": [
                { "name": "gemma4:e4b", "size": 6000, "capabilities": ["completion", "tools"] },
                { "name": "clef:27b-cloud", "size": 100, "capabilities": ["decision"] },
                { "name": "tev1:4b-q4_K_M", "size": 2700, "capabilities": ["decision"], "details": { "family": "qwen35" } },
                { "name": "d3:2b-q8_0", "size": 3200, "capabilities": ["decision"], "details": { "family": "qwen35" } },
                { "name": "kev:0.8b-q8_0", "size": 750, "capabilities": ["decision"] },
                { "name": "laya:322m-multilingual-bf16", "size": 321, "capabilities": ["decision"] }
            ]
        })
        .to_string();
        let parsed = parse_ollama_tags_decision_models(&raw).expect("parse tags");
        let names: Vec<&str> = parsed.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "laya:322m-multilingual-bf16",
                "kev:0.8b-q8_0",
                "d3:2b-q8_0",
                "tev1:4b-q4_K_M",
                "clef:27b-cloud"
            ]
        );
    }

    #[test]
    fn auto_slot_uses_local_in_test_and_ollama_when_explicit_discovered() {
        let dir = std::env::temp_dir();
        let auto_cfg = crate::gap::GapRouterSettings {
            provider: "auto".to_owned(),
            ..crate::gap::GapRouterSettings::default()
        };
        let discovered = vec![OllamaDecisionModelInfo {
            name: "laya:322m-multilingual-bf16".to_owned(),
            family: Some("laya".to_owned()),
            size_bytes: Some(321),
            capabilities: vec!["decision".to_owned()],
        }];
        let auto_slot = build_decision_slot_with_discovered(&auto_cfg, &dir, &discovered);
        assert_eq!(auto_slot.active_backend, "local:colima-s1-calibrated");
        assert!(!auto_slot.using_native_s1);

        let ollama_cfg = crate::gap::GapRouterSettings {
            provider: "ollama".to_owned(),
            ..crate::gap::GapRouterSettings::default()
        };
        let ollama_slot = build_decision_slot_with_discovered(&ollama_cfg, &dir, &discovered);
        assert_eq!(
            ollama_slot.active_backend,
            "ollama:laya:322m-multilingual-bf16"
        );
        assert!(ollama_slot.using_native_s1);
    }

    #[tokio::test]
    async fn fallback_service_degrades_gracefully_with_zero_output_tokens() {
        let dir = std::env::temp_dir().join(format!("colima-s1-fb-{}", uuid::Uuid::now_v7()));
        let gw = crate::gap::ColimaGapGateway::build_with_full_options(
            &dir,
            &[("tok", "test-secret-token-value-123456")],
            false,
            false,
            None,
            crate::gap::GapRouterSettings {
                provider: "local".to_owned(),
                ..crate::gap::GapRouterSettings::default()
            },
        )
        .await
        .expect("gateway");
        gw.swap_decision_slot_for_test(ActiveDecisionSlot {
            provider: "ollama".to_owned(),
            active_backend: "ollama:laya:322m-multilingual-bf16".to_owned(),
            using_native_s1: true,
            degraded_warning: None,
            service: Arc::new(FallbackDecisionService::new(
                Arc::new(FailingDecisionService),
                "ollama:laya:322m-multilingual-bf16".to_owned(),
            )),
        });
        let req = DecideBatchRequest {
            state_jcs: r#"{"intent":"liệt kê các container đang chạy"}"#.to_owned(),
            questions: vec![DecisionQuestionInput {
                key: "chat_intent".to_owned(),
                kind: DecisionQuestionKind::Choice,
                instructions: "Classify intent".to_owned(),
                criteria: vec![
                    DecisionCriterionInput {
                        key: "list_containers".to_owned(),
                        description: "List containers".to_owned(),
                    },
                    DecisionCriterionInput {
                        key: "list_instances".to_owned(),
                        description: "List instances".to_owned(),
                    },
                ],
            }],
        };
        let res = gw.decide_local(req).await.expect("fallback ok");
        assert_eq!(res.status, DecisionStatus::Completed);
        assert_eq!(res.output_tokens, 0);
        assert_eq!(res.answers[0].choice.as_deref(), Some("list_containers"));
        assert!(res.warning.as_deref().unwrap_or("").contains("degraded"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
