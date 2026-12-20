//! Non-generative System-1 decision evaluator for `Query.gap.decide` (`GQL-025`, `INV-17`, `ADR-046`, `GAP v1.5.1` / `M19` / `RTE-047`).
//!
//! Produces deterministic calibrated `CHOICE`, `SCORE`, and `NOUL` (including optional
//! 2-key `{true, false}` criteria) classifications with strictly `output_tokens: 0`
//! (no prose generation). Powers ColimaUI `why-stopped`, `self-heal` risk gating, and
//! GraphQL-vs-AI routing decisions.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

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

pub const DEFAULT_GEMINI_DECISIONS_ENDPOINT: &str = "https://generativelanguage.googleapis.com";

pub const SUPPORTED_ROUTER_PROVIDERS: &[&str] = &[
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

#[derive(Debug, Default, Clone)]
pub struct ColimaDecisionService;

impl ColimaDecisionService {
    pub fn new() -> Self {
        Self
    }
}

fn score_text_overlap(state_lower: &str, instr_lower: &str, criterion: &DecisionCriterionInput) -> f32 {
    let c_key = criterion.key.to_ascii_lowercase();
    let c_desc = criterion.description.to_ascii_lowercase();
    let mut score = 0.25_f32;

    for token in c_key
        .split(|c: char| !c.is_ascii_alphanumeric())
        .chain(c_desc.split(|c: char| !c.is_ascii_alphanumeric()))
        .filter(|t| t.len() >= 2)
    {
        if state_lower.contains(token) {
            score += 0.35;
        }
        if instr_lower.contains(token) {
            score += 0.2;
        }
    }

    // Domain heuristics for common ColimaUI triage states.
    if (c_key.contains("oom") || c_desc.contains("oom") || c_desc.contains("memory"))
        && (state_lower.contains("137") || state_lower.contains("oom") || state_lower.contains("out of memory"))
    {
        score += 1.5;
    }
    if (c_key.contains("crash") || c_key.contains("exit") || c_desc.contains("exit"))
        && (state_lower.contains("exit") || state_lower.contains("exited") || state_lower.contains("1"))
    {
        score += 0.8;
    }
    if (c_key.contains("fast") || c_key.contains("graphql") || c_key.contains("deterministic"))
        && (instr_lower.contains("route") || instr_lower.contains("dispatch"))
        && !state_lower.contains("ambiguous")
    {
        score += 0.7;
    }
    if (c_key.contains("safe") || c_key.contains("allow"))
        && (state_lower.contains("healthy") || state_lower.contains("\"safe\":true") || state_lower.contains("\"ready\":true"))
    {
        score += 1.0;
    }
    if (c_key.contains("risk") || c_key.contains("deny") || c_key.contains("block") || c_key.contains("critical"))
        && (state_lower.contains("critical") || state_lower.contains("irreversible") || state_lower.contains("tainted"))
    {
        score += 1.2;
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

impl HotSwappableDecisionService {
    pub fn new(slot: ActiveDecisionSlot) -> Self {
        Self {
            slot: Arc::new(RwLock::new(slot)),
        }
    }

    pub fn from_settings(settings: &crate::gap::GapRouterSettings, base_dir: &Path) -> Self {
        Self::new(build_decision_slot(settings, base_dir))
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
/// for all GraphProtocol v1.5.1 System-1 providers or [`ColimaDecisionService`] for `"local"`.
pub fn build_decision_slot(
    settings: &crate::gap::GapRouterSettings,
    base_dir: &Path,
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
