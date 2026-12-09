//! HTTP SSE streaming handler for `POST /api/ai/chat/stream`.
//!
//! Kept alongside `ai_chat_stream` IPC as part of the ~10-15% Tauri Thin Shell (`ARC-002`)
//! because token-by-token bidirectional LLM streaming stays outside GAP's deterministic pipeline.

use std::convert::Infallible;
use std::time::Duration;

use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;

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
