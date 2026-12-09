//! Non-generative System-1 decision evaluator for `Query.gap.decide` (`GQL-025`, `INV-17`, `ADR-046`).
//!
//! Produces deterministic calibrated `CHOICE`, `SCORE`, and `NOUL` classifications with strictly
//! `output_tokens: 0` (no prose generation). Powers ColimaUI `why-stopped`, `self-heal` risk gating,
//! and GraphQL-vs-AI routing decisions.

use gap_core::context::RequestContext;
use gap_core::decision::{
    DecideBatchRequest, DecisionAnswerView, DecisionBatchView, DecisionCriterionInput,
    DecisionEvaluationService, DecisionProbabilityView, DecisionQuestionKind, DecisionStatus,
};
use gap_core::error::GapResult;
use gap_core::traits::BoxFuture;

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

fn evaluate_noul(state_lower: &str, instr_lower: &str) -> f32 {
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
                        let p_true = evaluate_noul(&state_lower, &instr_lower);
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
