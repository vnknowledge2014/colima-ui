//! HTTP SSE streaming handler for `POST /api/ai/chat/stream`.
//!
//! Kept alongside `ai_chat_stream` IPC as part of the ~10-15% Tauri Thin Shell (`ARC-002`)
//! because token-by-token bidirectional LLM streaming stays outside GAP's deterministic pipeline.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use serde::Deserialize;
use serde_json::{Value, json};

fn parse_ai_chat_request(body: &serde_json::Value) -> crate::commands::ai_chat::AiChatRequest {
    let provider = body["provider"].as_str().unwrap_or("").to_string();
    let model = body["model"].as_str().unwrap_or("").to_string();
    let api_key = body["api_key"]
        .as_str()
        .or_else(|| body["apiKey"].as_str())
        .unwrap_or("")
        .to_string();
    let endpoint = body["endpoint"].as_str().unwrap_or("").to_string();
    let messages: Vec<crate::commands::ai_chat::ChatMessage> = body["messages"]
        .as_array()
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|m| {
                    Some(crate::commands::ai_chat::ChatMessage {
                        role: m["role"].as_str()?.to_string(),
                        content: m["content"].as_str()?.to_string(),
                    })
                })
                .collect()
        });

    crate::commands::ai_chat::AiChatRequest {
        provider,
        model,
        api_key,
        messages,
        endpoint,
    }
}

pub async fn api_ai_chat_stream(
    Json(body): Json<serde_json::Value>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let request = parse_ai_chat_request(&body);

    let (tx, mut rx) = tokio::sync::mpsc::channel::<crate::commands::ai_chat::AiStreamEvent>(64);
    tokio::spawn(crate::commands::ai_chat::stream_chat_to_channel(request, tx));

    let stream = async_stream::stream! {
        while let Some(ev) = rx.recv().await {
            match ev {
                crate::commands::ai_chat::AiStreamEvent::Chunk { text } => {
                    let payload = serde_json::json!({ "text": text }).to_string();
                    yield Ok(Event::default().event("chunk").data(payload));
                }
                crate::commands::ai_chat::AiStreamEvent::Done => {
                    yield Ok(Event::default().event("done").data("{}"));
                    break;
                }
                crate::commands::ai_chat::AiStreamEvent::Error { message } => {
                    let payload = serde_json::json!({ "message": message }).to_string();
                    yield Ok(Event::default().event("error").data(payload));
                    break;
                }
            }
        }
    };

    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("ping"),
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgUiResumeBody {
    pub run_id: String,
    pub interrupt_id: String,
    pub decision: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTruncateBody {
    #[serde(default = "default_conv_id")]
    pub conversation_id: String,
    pub message_id: String,
}

fn default_conv_id() -> String {
    crate::commands::ai_chat::DEFAULT_CONVERSATION_ID.to_string()
}

fn map_http_error(err: String) -> (StatusCode, Json<Value>) {
    let lower = err.to_ascii_lowercase();
    let status = if lower.contains("not found") {
        StatusCode::NOT_FOUND
    } else if lower.contains("invalid")
        || lower.contains("must ")
        || lower.contains("mismatch")
        || lower.contains("unsupported")
    {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    (status, Json(json!({ "error": err })))
}

/// `POST /api/ai/agui` — Unified AG-UI v1.0 SSE stream emitting `AgUiEvent` JSON lines.
pub async fn api_ai_agui(
    State(gw): State<Arc<crate::gap::ColimaGapGateway>>,
    Json(req): Json<crate::commands::ai_agui::AgUiRunRequest>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<gap_agui::AgUiEvent>(64);
    tokio::spawn(crate::commands::ai_agui::run_agui_stream_with_gateway(
        req,
        tx,
        Some(gw),
    ));

    let stream = async_stream::stream! {
        while let Some(ev) = rx.recv().await {
            if let Ok(payload) = serde_json::to_string(&ev) {
                yield Ok(Event::default().data(payload));
            }
        }
    };

    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("ping"),
    )
}

/// `POST /api/ai/agui/resume` — Resolve a pending AG-UI human-in-the-loop interrupt.
pub async fn api_ai_agui_resume(Json(body): Json<AgUiResumeBody>) -> (StatusCode, Json<Value>) {
    match crate::commands::ai_agui::resume_interrupt(
        &body.run_id,
        &body.interrupt_id,
        &body.decision,
    )
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => map_http_error(err),
    }
}

/// `POST /api/ai/truncate` — Atomically truncate chat messages from `messageId` onward.
#[allow(clippy::unused_async)]
pub async fn api_ai_truncate(Json(body): Json<AiTruncateBody>) -> (StatusCode, Json<Value>) {
    match crate::commands::knowledge_bank::truncate_ai_messages_from(
        &body.conversation_id,
        &body.message_id,
    ) {
        Ok(deleted) => (StatusCode::OK, Json(json!({ "deleted": deleted }))),
        Err(err) => map_http_error(err),
    }
}

/// `GET /api/ai/schedules` — List durable AI prompt schedules.
#[allow(clippy::unused_async)]
pub async fn api_ai_list_schedules() -> (StatusCode, Json<Value>) {
    match crate::commands::knowledge_bank::list_ai_schedules() {
        Ok(rows) => (StatusCode::OK, Json(json!(rows))),
        Err(err) => map_http_error(err),
    }
}

/// `POST /api/ai/schedules` — Create or update a durable AI prompt schedule.
#[allow(clippy::unused_async)]
pub async fn api_ai_save_schedule(
    Json(schedule): Json<crate::commands::knowledge_bank::AiScheduleRow>,
) -> (StatusCode, Json<Value>) {
    match crate::commands::knowledge_bank::save_ai_schedule(schedule) {
        Ok(row) => (StatusCode::OK, Json(json!(row))),
        Err(err) => map_http_error(err),
    }
}

/// `DELETE /api/ai/schedules/{id}` — Delete a durable AI prompt schedule.
#[allow(clippy::unused_async)]
pub async fn api_ai_delete_schedule(Path(id): Path<String>) -> (StatusCode, Json<Value>) {
    match crate::commands::knowledge_bank::delete_ai_schedule(&id) {
        Ok(deleted) => (StatusCode::OK, Json(json!({ "deleted": deleted, "id": id }))),
        Err(err) => map_http_error(err),
    }
}
