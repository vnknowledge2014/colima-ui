use std::convert::Infallible;
use std::time::Duration;

use axum::{
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive, Sse},
        Json,
    },
};
use crate::api_server::*;
use crate::commands::*;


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

pub async fn api_ai_chat(
    Json(body): Json<serde_json::Value>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    let request = parse_ai_chat_request(&body);

    match crate::commands::ai_chat::ai_chat(request).await {
        Ok(response) => ok(response),
        Err(e) => err(e.to_string()),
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


pub async fn api_ai_list_models(
    Json(body): Json<serde_json::Value>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    let provider = body["provider"].as_str().unwrap_or("").to_string();
    let api_key = body["api_key"]
        .as_str()
        .or_else(|| body["apiKey"].as_str())
        .unwrap_or("")
        .to_string();
    let endpoint = body["endpoint"].as_str().unwrap_or("").to_string();

    match crate::commands::ai_chat::ai_list_models(provider, api_key, endpoint).await {
        Ok(models) => ok(models),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_ai_search(
    Json(body): Json<serde_json::Value>,
) -> (
    StatusCode,
    Json<ApiResponse<Vec<crate::commands::searxng::SearchResult>>>,
) {
    let query = body["query"].as_str().unwrap_or("").to_string();
    let instances: Option<Vec<String>> = body["instances"].as_array().map(|arr| {
        arr.iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect()
    });
    let max_results = body["max_results"].as_u64().map(|n| n as usize);
    let timeout_secs = body["timeout_secs"].as_u64();

    match crate::commands::searxng::searxng_search(query, instances, max_results, timeout_secs)
        .await
    {
        Ok(results) => (
            StatusCode::OK,
            Json(ApiResponse {
                success: true,
                data: Some(results),
                error: None,
            }),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse {
                success: false,
                data: None,
                error: Some(e.to_string().into()),
            }),
        ),
    }
}


pub async fn api_ai_fetch_page(
    Json(body): Json<serde_json::Value>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    let url = body["url"].as_str().unwrap_or("").to_string();
    let max_length = body["max_length"].as_u64().map(|n| n as usize);
    let mode = body["mode"].as_str().map(|s| s.to_string());

    match crate::commands::searxng::fetch_page_as_markdown(url, max_length, mode).await {
        Ok(md) => ok(md),
        Err(e) => err(e.to_string()),
    }
}


// ===== Chat history & conversations =====
//
// These mirror the `ai_chat_*` Tauri commands. Browser mode reaches the same
// SQLite store through them; without these routes the AI panel silently kept no
// history outside the desktop app.

fn conversation_id_of(params: &std::collections::HashMap<String, String>) -> Option<String> {
    params.get("conversationId").or_else(|| params.get("conversation_id")).cloned()
}

pub async fn api_ai_load_history(
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> (
    StatusCode,
    Json<ApiResponse<Vec<crate::commands::ai_chat::AiChatHistoryMessage>>>,
) {
    match crate::commands::ai_chat::ai_chat_load_history(conversation_id_of(&params)).await {
        Ok(messages) => (
            StatusCode::OK,
            Json(ApiResponse { success: true, data: Some(messages), error: None }),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse { success: false, data: None, error: Some(e.to_string().into()) }),
        ),
    }
}

pub async fn api_ai_save_message(
    Json(body): Json<serde_json::Value>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    let message = crate::commands::ai_chat::AiChatHistoryMessage {
        id: body["message"]["id"].as_str().unwrap_or("").to_string(),
        role: body["message"]["role"].as_str().unwrap_or("").to_string(),
        content: body["message"]["content"].as_str().unwrap_or("").to_string(),
    };
    let conversation_id = body["conversationId"]
        .as_str()
        .or_else(|| body["conversation_id"].as_str())
        .map(|s| s.to_string());

    match crate::commands::ai_chat::ai_chat_save_message(message, conversation_id).await {
        Ok(()) => ok(String::new()),
        Err(e) => err(e.to_string()),
    }
}

pub async fn api_ai_clear_history(
    Json(body): Json<serde_json::Value>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    let conversation_id = body["conversationId"]
        .as_str()
        .or_else(|| body["conversation_id"].as_str())
        .map(|s| s.to_string());

    match crate::commands::ai_chat::ai_chat_clear_history(conversation_id).await {
        Ok(()) => ok(String::new()),
        Err(e) => err(e.to_string()),
    }
}

pub async fn api_ai_list_conversations(
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> (
    StatusCode,
    Json<ApiResponse<Vec<crate::commands::ai_chat::AiConversation>>>,
) {
    let include_a2a = params
        .get("include_a2a")
        .or_else(|| params.get("includeA2a"))
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"));

    match crate::commands::ai_chat::ai_chat_list_conversations_filtered(include_a2a).await {
        Ok(conversations) => (
            StatusCode::OK,
            Json(ApiResponse { success: true, data: Some(conversations), error: None }),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse { success: false, data: None, error: Some(e) }),
        ),
    }
}

pub async fn api_ai_create_conversation(
    Json(body): Json<serde_json::Value>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    let id = body["id"].as_str().unwrap_or("").to_string();
    let title = body["title"].as_str().unwrap_or("").to_string();

    match crate::commands::ai_chat::ai_chat_create_conversation(id, title).await {
        Ok(()) => ok(String::new()),
        Err(e) => err(e.to_string()),
    }
}

pub async fn api_ai_rename_conversation(
    Json(body): Json<serde_json::Value>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    let id = body["id"].as_str().unwrap_or("").to_string();
    let title = body["title"].as_str().unwrap_or("").to_string();

    match crate::commands::ai_chat::ai_chat_rename_conversation(id, title).await {
        Ok(()) => ok(String::new()),
        Err(e) => err(e.to_string()),
    }
}

pub async fn api_ai_delete_conversation(
    Json(body): Json<serde_json::Value>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    let id = body["id"].as_str().unwrap_or("").to_string();

    match crate::commands::ai_chat::ai_chat_delete_conversation(id).await {
        Ok(()) => ok(String::new()),
        Err(e) => err(e.to_string()),
    }
}


#[allow(clippy::unused_async)]
pub async fn api_ai_context() -> (StatusCode, Json<ApiResponse<String>>) {
    let home_dir = std::env::var("HOME").ok().map(std::path::PathBuf::from);
    let context = crate::commands::embedded_resources::load_app_context(home_dir);
    ok(context)
}

#[allow(clippy::unused_async)]
pub async fn api_ai_reference(
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    let path = params
        .get("path")
        .or_else(|| params.get("rel_path"))
        .map_or("", String::as_str);

    match crate::commands::embedded_resources::read_reference_any(path) {
        Ok(content) => ok(content),
        Err(msg) => (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                success: false,
                data: None,
                error: Some(crate::error::ColimaError::validation(msg)),
            }),
        ),
    }
}


pub async fn api_cli_chat(
    Json(payload): Json<agent_loop::HeadlessChatRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    match agent_loop::run_headless_agent_detailed(payload).await {
        Ok(outcome) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "success": true,
                "ok": true,
                "reply": outcome.reply,
                "result": outcome.reply,
                "session_id": outcome.session_id,
                "provider": outcome.provider,
                "model": outcome.model,
                "tools_executed": outcome.tools_executed,
                "navigated_to": outcome.navigated_to,
                "data": {
                    "reply": outcome.reply,
                    "session_id": outcome.session_id,
                    "provider": outcome.provider,
                    "model": outcome.model,
                    "tools_executed": outcome.tools_executed,
                    "navigated_to": outcome.navigated_to,
                }
            })),
        ),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({
                "success": false,
                "ok": false,
                "error": err
            })),
        ),
    }
}
