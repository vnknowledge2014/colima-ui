//! Dual-Mode A2A text handler bridging GraphProtocol `/a2a` natural-language intents onto
//! ColimaUI's embedded headless agent loop (`commands::agent_loop::run_headless_agent_detailed`).
//!
//! Structured `{ gapql, variables }` A2A messages bypass this handler completely inside
//! `ServerA2aTaskBackend` and run deterministically through `TransportEngine`. Discovery/schema
//! intents (`discover:`, `resolve:`, `metagraph`) return `Ok(None)` so GAP's native resolver handles
//! them with zero LLM latency. General natural-language operational intents run through ColimaUI's
//! local read-safe headless agent loop (`allow_actions: false`) and degrade deterministically when
//! no LLM provider key is configured.

use std::collections::BTreeMap;

use gap_core::context::RequestContext;
use gap_core::error::GapResult;
use gap_core::traits::BoxFuture;
use gap_server::{
    A2aArtifact, A2aMessage, A2aPart, A2aRole, A2aTask, A2aTaskState, A2aTaskStatus,
    A2aTextAgentHandler, InboundSendRequest,
};

use crate::commands::agent_loop::{HeadlessChatRequest, run_headless_agent_detailed};

#[derive(Debug, Default)]
pub struct ColimaAiA2aTextHandler {
    gateway: crate::gap::GatewayRef,
}

impl ColimaAiA2aTextHandler {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn with_gateway_ref(gateway: crate::gap::GatewayRef) -> Self {
        Self { gateway }
    }
}

fn should_delegate_to_builtin_resolve(intent: &str) -> bool {
    let trimmed = intent.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("discover:")
        || lower.starts_with("resolve:")
        || lower == "metagraph"
        || lower.starts_with("metagraph ")
}

fn build_completed_task(
    context_id: Option<&str>,
    reply_text: String,
    artifact_name: &str,
) -> A2aTask {
    let task_id = format!("task-{}", uuid::Uuid::now_v7());
    let ctx_id = context_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("ctx-{}", uuid::Uuid::now_v7()), str::to_owned);
    let msg_id = format!("msg-{}", uuid::Uuid::now_v7());
    let art_id = format!("art-{}", uuid::Uuid::now_v7());

    A2aTask {
        id: task_id.clone(),
        context_id: ctx_id.clone(),
        status: A2aTaskStatus {
            state: A2aTaskState::Completed,
            message: Some(A2aMessage {
                message_id: msg_id,
                context_id: Some(ctx_id),
                task_id: Some(task_id),
                role: A2aRole::Agent,
                parts: vec![A2aPart::Text {
                    text: reply_text.clone(),
                    metadata: BTreeMap::new(),
                }],
                metadata: BTreeMap::new(),
                extensions: Vec::new(),
                reference_task_ids: Vec::new(),
            }),
            timestamp: None,
        },
        artifacts: vec![A2aArtifact {
            artifact_id: art_id,
            name: Some(artifact_name.to_owned()),
            description: None,
            parts: vec![A2aPart::Text {
                text: reply_text,
                metadata: BTreeMap::new(),
            }],
            metadata: BTreeMap::new(),
            extensions: Vec::new(),
        }],
        history: Vec::new(),
        metadata: BTreeMap::new(),
    }
}

async fn should_route_to_schema_resolve_via_s1(
    gw_ref: &crate::gap::GatewayRef,
    intent: &str,
) -> bool {
    let Some(gw) = gw_ref.try_resolve() else {
        return false;
    };
    let state_json = serde_json::json!({ "intent": intent });
    let Ok(state_jcs) = serde_json::to_string(&state_json) else {
        return false;
    };
    let req = gap_core::decision::DecideBatchRequest {
        state_jcs,
        questions: vec![gap_core::decision::DecisionQuestionInput {
            key: "a2a_route".to_owned(),
            kind: gap_core::decision::DecisionQuestionKind::Choice,
            instructions: "Route this incoming A2A message to deterministic schema resolution or the generative agent loop.".to_owned(),
            criteria: vec![
                gap_core::decision::DecisionCriterionInput {
                    key: "schema_resolve".to_owned(),
                    description: "Discover, search, list, or resolve GraphQL schema operations without running generative LLM chat".to_owned(),
                },
                gap_core::decision::DecisionCriterionInput {
                    key: "agent_loop".to_owned(),
                    description: "Multi-step troubleshooting, explanation, or natural language conversation requiring LLM synthesis".to_owned(),
                },
            ],
        }],
    };
    let Ok(Ok(batch)) = tokio::time::timeout(
        std::time::Duration::from_millis(150),
        gw.decide_local(req),
    )
    .await
    else {
        return false;
    };
    if batch.status != gap_core::decision::DecisionStatus::Completed || batch.output_tokens != 0 {
        return false;
    }
    batch.answers.first().is_some_and(|ans| {
        ans.choice.as_deref() == Some("schema_resolve") && ans.confidence >= 0.78
    })
}

impl A2aTextAgentHandler for ColimaAiA2aTextHandler {
    fn handle_text_message<'a>(
        &'a self,
        _ctx: &'a RequestContext,
        intent: &'a str,
        req: &'a InboundSendRequest,
    ) -> BoxFuture<'a, GapResult<Option<A2aTask>>> {
        Box::pin(async move {
            if should_delegate_to_builtin_resolve(intent)
                || should_route_to_schema_resolve_via_s1(&self.gateway, intent).await
            {
                return Ok(None);
            }

            let session_id = req.message.context_id.clone();
            let outcome = run_headless_agent_detailed(HeadlessChatRequest {
                prompt: intent.to_owned(),
                provider: None,
                model: None,
                allow_actions: false,
                session_id: session_id.clone(),
                mirror_ui: false,
            })
            .await;

            let task = match outcome {
                Ok(res) => build_completed_task(
                    Some(&res.session_id),
                    res.reply,
                    "colima-agent-reply",
                ),
                Err(reason) => {
                    let fallback = format!(
                        "ColimaUI Embedded AI Agent fallback (deterministic mode: {reason}). \
                         For deterministic zero-LLM execution, submit a Data part {{ \"gapql\": ... }} \
                         or query /graphql across branches: system, colima, docker, k8s, security, net, kb."
                    );
                    build_completed_task(
                        session_id.as_deref(),
                        fallback,
                        "colima-agent-fallback",
                    )
                }
            };

            Ok(Some(task))
        })
    }
}
