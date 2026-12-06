use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatRequest {
    // "anthropic" | "openai" | "openai-compatible" | "gemini" | "ollama-local" | "ollama-cloud"
    pub provider: String,
    pub model: String,
    pub api_key: String,
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub endpoint: String, // base URL for ollama-cloud and openai-compatible
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatHistoryMessage {
    pub id: String,
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConversation {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
    pub message_count: i64,
    /// First user message, trimmed — the list needs a preview even for threads
    /// the user never renamed.
    pub preview: String,
}

/// The thread every message lands in until the user starts a new one. Also the
/// bucket pre-thread history is migrated into, so it must always exist.
pub const DEFAULT_CONVERSATION_ID: &str = "default";

/// Dedicated isolated conversation ID for automated external CLI / MCP / A2A turns.
pub const A2A_DEFAULT_CONVERSATION_ID: &str = "colima-a2a-default-session";

/// Idempotently initialize `knowledge_bank::init_knowledge_bank()` at most once
/// per process without panicking if it was already initialized elsewhere.
pub fn ensure_knowledge_bank_initialized() -> Option<&'static std::sync::Mutex<rusqlite::Connection>>
{
    use std::sync::atomic::{AtomicBool, Ordering};
    static KB_INIT_ONCE: std::sync::Once = std::sync::Once::new();
    static KB_READY: AtomicBool = AtomicBool::new(false);

    if KB_READY.load(Ordering::Acquire) {
        return Some(crate::commands::knowledge_bank::get_db());
    }

    KB_INIT_ONCE.call_once(|| {
        if std::panic::catch_unwind(crate::commands::knowledge_bank::init_knowledge_bank).is_ok()
            || std::panic::catch_unwind(crate::commands::knowledge_bank::get_db).is_ok()
        {
            KB_READY.store(true, Ordering::Release);
        }
    });

    if KB_READY.load(Ordering::Acquire) {
        Some(crate::commands::knowledge_bank::get_db())
    } else {
        std::panic::catch_unwind(crate::commands::knowledge_bank::get_db).ok()
    }
}

fn ensure_chat_schema(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS chat_conversations (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now')),
            updated_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now'))
        );

        CREATE TABLE IF NOT EXISTS chat_messages (
            id TEXT PRIMARY KEY,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now')),
            conversation_id TEXT NOT NULL DEFAULT 'default'
        );
        ",
    )
    .map_err(|e| e.to_string())
}

/// Run a closure against the Knowledge Bank SQLite connection, initializing it
/// on demand or falling back to a direct connection to `~/.colima-ui/knowledge.db`
/// so standalone `cui` invocations never panic.
fn with_chat_db<T, F>(f: F) -> Result<T, String>
where
    F: FnOnce(&rusqlite::Connection) -> Result<T, String>,
{
    if let Some(db_mutex) = ensure_knowledge_bank_initialized() {
        let conn = db_mutex.lock().unwrap_or_else(|e| e.into_inner());
        return f(&conn);
    }

    let dir = crate::path_util::app_data_dir();
    let _ = crate::path_util::ensure_private_dir(&dir);
    let db_path = dir.join("knowledge.db");
    let conn = rusqlite::Connection::open(&db_path).map_err(|e| e.to_string())?;
    crate::path_util::set_private_file_permissions(&db_path);
    ensure_chat_schema(&conn)?;
    f(&conn)
}

/// Create the row on demand. Messages carry a `conversation_id` the panel picks
/// before the thread has ever been named, so an insert must never fail on a
/// missing parent.
fn ensure_conversation(conn: &rusqlite::Connection, id: &str) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO chat_conversations (id, title) VALUES (?1, '')",
        rusqlite::params![id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn list_conversations_on_conn(
    conn: &rusqlite::Connection,
    include_a2a: bool,
) -> Result<Vec<AiConversation>, String> {
    ensure_conversation(conn, DEFAULT_CONVERSATION_ID)?;

    let sql = if include_a2a {
        "SELECT c.id,
                c.title,
                c.updated_at,
                (SELECT COUNT(*) FROM chat_messages m WHERE m.conversation_id = c.id),
                COALESCE((SELECT m.content FROM chat_messages m
                          WHERE m.conversation_id = c.id AND m.role = 'user'
                          ORDER BY m.created_at ASC, m.rowid ASC LIMIT 1), '')
         FROM chat_conversations c
         ORDER BY c.updated_at DESC"
    } else {
        "SELECT c.id,
                c.title,
                c.updated_at,
                (SELECT COUNT(*) FROM chat_messages m WHERE m.conversation_id = c.id),
                COALESCE((SELECT m.content FROM chat_messages m
                          WHERE m.conversation_id = c.id AND m.role = 'user'
                          ORDER BY m.created_at ASC, m.rowid ASC LIMIT 1), '')
         FROM chat_conversations c
         WHERE c.id != ?1
         ORDER BY c.updated_at DESC"
    };

    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<AiConversation> {
        let preview: String = row.get(4)?;
        Ok(AiConversation {
            id: row.get(0)?,
            title: row.get(1)?,
            updated_at: row.get(2)?,
            message_count: row.get(3)?,
            preview: preview.chars().take(120).collect(),
        })
    };

    let conversations: Vec<AiConversation> = if include_a2a {
        stmt.query_map([], map_row)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect()
    } else {
        stmt.query_map(rusqlite::params![A2A_DEFAULT_CONVERSATION_ID], map_row)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect()
    };

    Ok(conversations)
}

pub async fn ai_chat_list_conversations_filtered(
    include_a2a: bool,
) -> Result<Vec<AiConversation>, crate::error::ColimaError> {
    async move { with_chat_db(|conn| list_conversations_on_conn(conn, include_a2a)) }
        .await
        .map_err(crate::error::ColimaError::from)
}

#[tauri::command]
pub async fn ai_chat_list_conversations() -> Result<Vec<AiConversation>, crate::error::ColimaError> {
    ai_chat_list_conversations_filtered(false).await
}

#[tauri::command]
pub async fn ai_chat_create_conversation(
    id: String,
    title: String,
) -> Result<(), crate::error::ColimaError> {
    async move {
        with_chat_db(|conn| {
            conn.execute(
                "INSERT OR IGNORE INTO chat_conversations (id, title) VALUES (?1, ?2)",
                rusqlite::params![id, title],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }
    .await
    .map_err(crate::error::ColimaError::from)
}

#[tauri::command]
pub async fn ai_chat_rename_conversation(
    id: String,
    title: String,
) -> Result<(), crate::error::ColimaError> {
    async move {
        with_chat_db(|conn| {
            conn.execute(
                "UPDATE chat_conversations SET title = ?2 WHERE id = ?1",
                rusqlite::params![id, title],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }
    .await
    .map_err(crate::error::ColimaError::from)
}

#[tauri::command]
pub async fn ai_chat_delete_conversation(id: String) -> Result<(), crate::error::ColimaError> {
    async move {
        with_chat_db(|conn| {
            conn.execute(
                "DELETE FROM chat_messages WHERE conversation_id = ?1",
                rusqlite::params![id],
            )
            .map_err(|e| e.to_string())?;
            // The default thread is the landing spot for every new message, so it is
            // emptied rather than removed.
            if id != DEFAULT_CONVERSATION_ID {
                conn.execute(
                    "DELETE FROM chat_conversations WHERE id = ?1",
                    rusqlite::params![id],
                )
                .map_err(|e| e.to_string())?;
            }
            Ok(())
        })
    }
    .await
    .map_err(crate::error::ColimaError::from)
}

#[tauri::command]
pub async fn ai_chat_load_history(
    conversation_id: Option<String>,
) -> Result<Vec<AiChatHistoryMessage>, crate::error::ColimaError> {
    async move {
        let conversation_id = conversation_id.unwrap_or_else(|| DEFAULT_CONVERSATION_ID.to_string());
        with_chat_db(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, role, content FROM chat_messages
                     WHERE conversation_id = ?1 ORDER BY created_at ASC, rowid ASC",
                )
                .map_err(|e| e.to_string())?;

            let messages = stmt
                .query_map(rusqlite::params![conversation_id], |row| {
                    Ok(AiChatHistoryMessage {
                        id: row.get(0)?,
                        role: row.get(1)?,
                        content: row.get(2)?,
                    })
                })
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .collect();

            Ok(messages)
        })
    }
    .await
    .map_err(crate::error::ColimaError::from)
}

#[tauri::command]
pub async fn ai_chat_save_message(
    message: AiChatHistoryMessage,
    conversation_id: Option<String>,
) -> Result<(), crate::error::ColimaError> {
    async move {
        let conversation_id = conversation_id.unwrap_or_else(|| DEFAULT_CONVERSATION_ID.to_string());
        with_chat_db(|conn| {
            ensure_conversation(conn, &conversation_id)?;
            conn.execute(
                "INSERT INTO chat_messages (id, role, content, conversation_id) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET content = excluded.content",
                rusqlite::params![message.id, message.role, message.content, conversation_id],
            )
            .map_err(|e| e.to_string())?;
            // Drives the ordering of the conversation list.
            conn.execute(
                "UPDATE chat_conversations SET updated_at = strftime('%s', 'now') WHERE id = ?1",
                rusqlite::params![conversation_id],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }
    .await
    .map_err(crate::error::ColimaError::from)
}

#[tauri::command]
pub async fn ai_chat_clear_history(
    conversation_id: Option<String>,
) -> Result<(), crate::error::ColimaError> {
    async move {
        let conversation_id = conversation_id.unwrap_or_else(|| DEFAULT_CONVERSATION_ID.to_string());
        with_chat_db(|conn| {
            conn.execute(
                "DELETE FROM chat_messages WHERE conversation_id = ?1",
                rusqlite::params![conversation_id],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }
    .await
    .map_err(crate::error::ColimaError::from)
}

/// Shared HTTP client — connection pooling across requests.
/// Redirects are disabled so provider API keys are never forwarded across redirects.
fn http_client() -> reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(120))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default()
        })
        .clone()
}

/// Validate a custom AI provider endpoint URL:
/// - Empty string is allowed (falls back to built-in HTTPS provider default).
/// - `https://` is permitted except link-local / cloud metadata IPs (`169.254.0.0/16`, `fe80::/10`).
/// - Cleartext `http://` is permitted ONLY for loopback (`localhost`, `127.0.0.1`, `::1`)
///   and never on ColimaUI's own internal API ports (`11420..=11429`), preventing
///   cleartext API key exfiltration over the network and cloud metadata SSRF.
pub(crate) fn validate_ai_endpoint(endpoint: &str) -> Result<(), String> {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let parsed =
        reqwest::Url::parse(trimmed).map_err(|e| format!("Invalid AI endpoint URL: {e}"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| "AI endpoint URL is missing a host".to_string())?
        .trim_matches(|c| c == '[' || c == ']')
        .to_lowercase();
    let port = parsed.port_or_known_default().unwrap_or(0);

    // Never allow cloud metadata / link-local IPs (including IPv4-mapped IPv6)
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        let is_link_local = match ip {
            std::net::IpAddr::V4(v4) => v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast(),
            std::net::IpAddr::V6(v6) => {
                v6.is_unspecified()
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
                    || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_link_local() || v4.is_unspecified())
            }
        };
        if is_link_local {
            return Err("AI endpoint cannot target link-local or metadata IP addresses".to_string());
        }
    }

    let is_loopback = host == "localhost" || host == "127.0.0.1" || host == "::1";
    if is_loopback && (11420..=11429).contains(&port) {
        return Err("AI endpoint cannot target ColimaUI's internal API port".to_string());
    }

    match parsed.scheme() {
        "https" => Ok(()),
        "http" if is_loopback => Ok(()),
        "http" => Err(
            "Cleartext http:// AI endpoints are only permitted for localhost/127.0.0.1; use https:// for remote endpoints."
                .to_string(),
        ),
        other => Err(format!("Unsupported AI endpoint scheme: {other}")),
    }
}

fn validate_model_identifier(provider: &str, model: &str) -> Result<(), String> {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if trimmed.len() > 256
        || trimmed.contains("..")
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '?' | '#' | '\\'))
    {
        return Err(format!("Invalid model identifier: {:?}", model));
    }
    if provider == "gemini" && trimmed.contains('/') {
        return Err(format!("Invalid Gemini model identifier: {:?}", model));
    }
    Ok(())
}

/// Proxy AI chat requests to various LLM providers via reqwest (no subprocess overhead)
#[tauri::command]
pub async fn ai_chat(request: AiChatRequest) -> Result<String, crate::error::ColimaError> {
    async move {
    validate_ai_endpoint(&request.endpoint)?;
    validate_model_identifier(&request.provider, &request.model)?;
    match request.provider.as_str() {
        "anthropic" => call_anthropic(&request).await,
        // A compatible gateway differs from OpenAI only in its base URL, which
        // `call_openai` already reads from the request.
        "openai" | "openai-compatible" => call_openai(&request).await,
        "gemini" => call_gemini(&request).await,
        "ollama-local" => call_ollama(&request, "http://localhost:11434").await,
        "ollama-cloud" => {
            let endpoint = ollama_cloud_base(&request.endpoint)?;
            validate_ai_endpoint(&endpoint)?;
            call_ollama(&request, &endpoint).await
        }
        _ => Err(format!("Unknown provider: {}", request.provider)),
    }
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// List available models for a provider dynamically
#[tauri::command]
pub async fn ai_list_models(     provider: String,     api_key: String,     endpoint: String, ) -> Result<String, crate::error::ColimaError> {
    async move {
    validate_ai_endpoint(&endpoint)?;
    match provider.as_str() {
        "ollama-local" => list_ollama_models("http://localhost:11434", "").await,
        "ollama-cloud" => {
            let ep = ollama_cloud_base(&endpoint)?;
            validate_ai_endpoint(&ep)?;
            list_ollama_models(&ep, &api_key).await
        }
        "gemini" => list_gemini_models(&api_key, &endpoint).await,
        "anthropic" => list_anthropic_models(&api_key, &endpoint).await,
        "openai" => list_openai_models(&api_key, &endpoint, true).await,
        // A gateway's catalogue is its own — Llama, Mistral, DeepSeek and the
        // rest would all be dropped by the OpenAI-only name filter.
        "openai-compatible" => list_openai_models(&api_key, &endpoint, false).await,
        _ => Ok("[]".to_string()),
    }
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// Strip the `/api/...` suffix Ollama's own docs quote, so the caller can append
/// its own path exactly once.
///
/// Mirrors `normalizeOllamaBaseUrl` in `src/lib/aiProviderConfig.ts`.
fn normalize_ollama_base(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }

    let lowered = trimmed.to_ascii_lowercase();
    for suffix in ["/api/chat", "/api/tags", "/api/generate", "/api/show", "/api"] {
        if let Some(prefix) = lowered.strip_suffix(suffix) {
            return trimmed[..prefix.len()].trim_end_matches('/').to_string();
        }
    }

    trimmed.to_string()
}

/// Resolve the host for `ollama-cloud`, refusing to guess one.
///
/// This used to fall back to `http://localhost:11434`, which made the provider
/// indistinguishable from `ollama-local`: a blank field quietly answered from
/// the local daemon, or failed naming a host the user never chose.
fn ollama_cloud_base(endpoint: &str) -> Result<String, String> {
    let base = normalize_ollama_base(endpoint);
    if base.is_empty() {
        return Err(
            "Ollama Cloud needs an Endpoint URL. Set it in Settings → AI Provider (e.g. https://ollama.com)."
                .to_string(),
        );
    }
    Ok(base)
}

/// Reduce a user-supplied endpoint to the base a request path is appended to.
///
/// Mirrors `normalizeOpenAiBaseUrl` in `src/lib/aiProviderConfig.ts`: the
/// streaming path runs in the webview and the non-streaming path runs here, and
/// one endpoint setting feeds both — they cannot disagree about what it means.
fn normalize_openai_base(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }

    let without_completions = match trimmed.to_ascii_lowercase().strip_suffix("/chat/completions") {
        Some(prefix) => trimmed[..prefix.len()].trim_end_matches('/'),
        None => trimmed,
    };

    // No path after the authority means the version segment was left off.
    let has_path = match without_completions.find("://") {
        Some(scheme_end) => without_completions[scheme_end + 3..].contains('/'),
        None => without_completions.contains('/'),
    };

    if has_path {
        without_completions.to_string()
    } else {
        format!("{}/v1", without_completions)
    }
}

// ===== Model listing =====

async fn list_ollama_models(base_url: &str, api_key: &str) -> Result<String, String> {
    let url = format!("{}/api/tags", base_url);
    let mut req = http_client().get(&url);
    if !api_key.is_empty() {
        req = req.header("Authorization", format!("Bearer {}", api_key));
    }

    let resp = req.send().await.map_err(|e| crate::redact::redact_err("Request failed", e))?;
    if !resp.status().is_success() {
        return Err(format!("Provider returned HTTP {}", resp.status()));
    }
    let body = resp.text().await.map_err(|e| crate::redact::redact_err("Read error", e))?;

    if body.trim().is_empty() {
        return Ok("[]".to_string());
    }

    let resp: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| crate::redact::redact_err("JSON parse error", e))?;

    let models: Vec<String> = resp["models"]
        .as_array()
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|m| m["name"].as_str().map(|s| s.to_string()))
                .collect()
        });

    serde_json::to_string(&models).map_err(|e| crate::redact::redact_err("Serialize error", e))
}

async fn list_gemini_models(api_key: &str, endpoint: &str) -> Result<String, String> {
    let base = if endpoint.is_empty() {
        "https://generativelanguage.googleapis.com/v1beta"
    } else {
        endpoint.trim_end_matches('/')
    };
    // The key travels in a header, never the URL. reqwest embeds the full URL
    // in its error Display, so a key in the query string ends up in the toast
    // the user copies into a bug report.
    let url = format!("{}/models", base);

    let resp = http_client()
        .get(&url)
        .header("x-goog-api-key", api_key)
        .send()
        .await
        .map_err(|e| crate::redact::redact_err("Request failed", e))?;
    if !resp.status().is_success() {
        return Err(format!("Provider returned HTTP {}", resp.status()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| crate::redact::redact_err("Read error", e))?;

    if body.trim().is_empty() {
        return Ok("[]".to_string());
    }

    let resp: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| crate::redact::redact_err("JSON parse error", e))?;

    let models: Vec<String> = resp["models"]
        .as_array()
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let name = m["name"].as_str()?;
                    let short = name.strip_prefix("models/").unwrap_or(name);
                    let methods = m["supportedGenerationMethods"].as_array()?;
                    if methods
                        .iter()
                        .any(|v| v.as_str() == Some("generateContent"))
                    {
                        Some(short.to_string())
                    } else {
                        None
                    }
                })
                .collect()
        });

    serde_json::to_string(&models).map_err(|e| crate::redact::redact_err("Serialize error", e))
}

async fn list_anthropic_models(api_key: &str, endpoint: &str) -> Result<String, String> {
    if api_key.is_empty() {
        return Ok("[]".to_string());
    }
    
    let base = if endpoint.is_empty() {
        "https://api.anthropic.com/v1"
    } else {
        endpoint.trim_end_matches('/')
    };
    let url = format!("{}/models", base);

    let resp = http_client()
        .get(&url)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .send()
        .await
        .map_err(|e| crate::redact::redact_err("Request failed", e))?;
    if !resp.status().is_success() {
        return Err(format!("Provider returned HTTP {}", resp.status()));
    }
    let body = resp.text().await.map_err(|e| crate::redact::redact_err("Read error", e))?;

    if body.trim().is_empty() {
        return Ok("[]".to_string());
    }

    let resp: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| crate::redact::redact_err("JSON parse error", e))?;

    let models: Vec<String> = resp["data"]
        .as_array()
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|m| m["id"].as_str().map(|s| s.to_string()))
                .collect()
        });

    serde_json::to_string(&models).map_err(|e| crate::redact::redact_err("Serialize error", e))
}

/// List models from an OpenAI-shaped `/v1/models` catalogue.
///
/// `only_official` keeps the OpenAI name filter; a compatible gateway serves
/// models under any vendor's name, so filtering there returns nothing.
async fn list_openai_models(
    api_key: &str,
    endpoint: &str,
    only_official: bool,
) -> Result<String, String> {
    // A self-hosted gateway needs no credential, so the key is only mandatory
    // when the request is going to OpenAI itself.
    if api_key.is_empty() && endpoint.is_empty() {
        return Ok("[]".to_string());
    }

    let base = if endpoint.is_empty() {
        "https://api.openai.com/v1".to_string()
    } else {
        normalize_openai_base(endpoint)
    };
    let url = format!("{}/models", base);

    let mut req = http_client().get(&url);
    if !api_key.is_empty() {
        req = req.header("Authorization", format!("Bearer {}", api_key));
    }

    let resp = req
        .send()
        .await
        .map_err(|e| crate::redact::redact_err("Request failed", e))?;
    if !resp.status().is_success() {
        return Err(format!("Provider returned HTTP {}", resp.status()));
    }
    let body = resp.text().await.map_err(|e| crate::redact::redact_err("Read error", e))?;

    if body.trim().is_empty() {
        return Ok("[]".to_string());
    }

    let resp: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| crate::redact::redact_err("JSON parse error", e))?;

    let mut models: Vec<String> = resp["data"]
        .as_array()
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let id = m["id"].as_str()?;
                    if !only_official
                        || id.starts_with("gpt-")
                        || id.starts_with("o1")
                        || id.starts_with("o3")
                        || id.starts_with("o4")
                        || id.starts_with("chatgpt")
                    {
                        Some(id.to_string())
                    } else {
                        None
                    }
                })
                .collect()
        });

    models.sort();
    models.reverse(); // newest first (gpt-5 before gpt-4)

    serde_json::to_string(&models).map_err(|e| crate::redact::redact_err("Serialize error", e))
}

// ===== Chat implementations =====

fn collect_system_messages(messages: &[ChatMessage]) -> String {
    messages
        .iter()
        .filter(|m| m.role == "system" && !m.content.is_empty())
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn extract_anthropic_text(resp_body: &serde_json::Value) -> Option<String> {
    let blocks = resp_body["content"].as_array()?;
    let mut has_text_block = false;
    let mut combined = String::new();
    for block in blocks {
        if block["type"] == "text" {
            if let Some(text) = block["text"].as_str() {
                has_text_block = true;
                combined.push_str(text);
            }
        }
    }
    has_text_block.then_some(combined)
}

async fn call_anthropic(req: &AiChatRequest) -> Result<String, String> {
    let messages: Vec<serde_json::Value> = req
        .messages
        .iter()
        .filter(|m| m.role != "system")
        .map(|m| {
            serde_json::json!({
                "role": m.role,
                "content": m.content
            })
        })
        .collect();

    let system_msg = collect_system_messages(&req.messages);

    let body = serde_json::json!({
        "model": req.model,
        "max_tokens": 4096,
        "system": system_msg,
        "messages": messages
    });

    let base = if req.endpoint.is_empty() {
        "https://api.anthropic.com/v1"
    } else {
        req.endpoint.trim_end_matches('/')
    };
    let url = format!("{}/messages", base);

    let resp = http_client()
        .post(&url)
        .header("Content-Type", "application/json")
        .header("x-api-key", &req.api_key)
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await
        .map_err(|e| crate::redact::redact_err("Request failed", e))?;

    let resp_body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| crate::redact::redact_err("JSON parse error", e))?;

    if let Some(err) = resp_body.get("error") {
        return Err(format!(
            "Anthropic error: {}",
            err["message"].as_str().unwrap_or("unknown error")
        ));
    }

    extract_anthropic_text(&resp_body)
        .ok_or_else(|| "No response content from Anthropic".to_string())
}

async fn call_openai(req: &AiChatRequest) -> Result<String, String> {
    let messages: Vec<serde_json::Value> = req
        .messages
        .iter()
        .map(|m| {
            serde_json::json!({
                "role": m.role,
                "content": m.content
            })
        })
        .collect();

    let body = serde_json::json!({
        "model": req.model,
        "messages": messages,
        "max_tokens": 4096
    });

    let base = if req.endpoint.is_empty() {
        "https://api.openai.com/v1".to_string()
    } else {
        normalize_openai_base(&req.endpoint)
    };
    let url = format!("{}/chat/completions", base);

    let resp = http_client()
        .post(&url)
        .header("Content-Type", "application/json")
        .header("Authorization", format!("Bearer {}", req.api_key))
        .json(&body)
        .send()
        .await
        .map_err(|e| crate::redact::redact_err("Request failed", e))?;

    let resp_body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| crate::redact::redact_err("JSON parse error", e))?;

    if let Some(err) = resp_body.get("error") {
        return Err(format!(
            "OpenAI error: {}",
            err["message"].as_str().unwrap_or("unknown error")
        ));
    }

    resp_body["choices"][0]["message"]["content"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| "No response content from OpenAI".to_string())
}

async fn call_gemini(req: &AiChatRequest) -> Result<String, String> {
    let mut contents: Vec<serde_json::Value> = Vec::new();
    let system_instruction = collect_system_messages(&req.messages);

    for msg in &req.messages {
        match msg.role.as_str() {
            "system" => {}
            "user" => {
                contents.push(serde_json::json!({
                    "role": "user",
                    "parts": [{"text": msg.content}]
                }));
            }
            "assistant" => {
                contents.push(serde_json::json!({
                    "role": "model",
                    "parts": [{"text": msg.content}]
                }));
            }
            _ => {}
        }
    }

    let mut body = serde_json::json!({
        "contents": contents,
        "generationConfig": {
            "maxOutputTokens": 4096
        }
    });

    if !system_instruction.is_empty() {
        body["systemInstruction"] = serde_json::json!({
            "parts": [{"text": system_instruction}]
        });
    }

    let base = if req.endpoint.is_empty() {
        "https://generativelanguage.googleapis.com/v1beta"
    } else {
        req.endpoint.trim_end_matches('/')
    };
    // Key in a header, not the query string — see list_gemini_models.
    let url = format!("{}/models/{}:generateContent", base, req.model);

    let resp = http_client()
        .post(&url)
        .header("Content-Type", "application/json")
        .header("x-goog-api-key", &req.api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| crate::redact::redact_err("Request failed", e))?;

    let resp_body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| crate::redact::redact_err("JSON parse error", e))?;

    if let Some(err) = resp_body.get("error") {
        return Err(format!(
            "Gemini error: {}",
            err["message"].as_str().unwrap_or("unknown error")
        ));
    }

    resp_body["candidates"][0]["content"]["parts"][0]["text"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| "No response content from Gemini".to_string())
}

async fn call_ollama(req: &AiChatRequest, base_url: &str) -> Result<String, String> {
    let messages: Vec<serde_json::Value> = req
        .messages
        .iter()
        .map(|m| {
            serde_json::json!({
                "role": m.role,
                "content": m.content
            })
        })
        .collect();

    let body = serde_json::json!({
        "model": req.model,
        "messages": messages,
        "stream": false
    });

    let url = format!("{}/api/chat", base_url);

    let mut request = http_client()
        .post(&url)
        .header("Content-Type", "application/json");

    // Add auth if API key provided (for cloud Ollama)
    if !req.api_key.is_empty() {
        request = request.header("Authorization", format!("Bearer {}", req.api_key));
    }

    let resp = request
        .json(&body)
        .send()
        .await
        .map_err(|e| crate::redact::redact_err("Request failed (is the server running?)", e))?;

    let resp_text = resp.text().await.map_err(|e| crate::redact::redact_err("Read error", e))?;

    if resp_text.trim().is_empty() {
        return Err("Empty response from Ollama — is the server running?".to_string());
    }

    let resp_body: serde_json::Value = serde_json::from_str(&resp_text).map_err(|e| {
        // Take chars, not bytes: byte slicing panics mid-codepoint on UTF-8.
        // The body is redacted because a server can echo credentials back.
        let preview: String = resp_text.chars().take(200).collect();
        crate::redact::redact(&format!("JSON parse error: {} — raw: {}", e, preview))
    })?;

    if let Some(err) = resp_body.get("error") {
        return Err(format!(
            "Ollama error: {}",
            err.as_str().unwrap_or("unknown")
        ));
    }

    resp_body["message"]["content"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| {
            let preview: String = resp_text.chars().take(200).collect();
            crate::redact::redact(&format!("No response content from Ollama — raw: {}", preview))
        })
}

#[cfg(test)]
mod tests {
    use super::{normalize_ollama_base, ollama_cloud_base, normalize_openai_base};

    #[test]
    fn an_ollama_host_keeps_one_api_path_however_it_was_pasted() {
        for input in [
            "https://ollama.com",
            "https://ollama.com/",
            "https://ollama.com/api",
            "https://ollama.com/api/chat",
            "https://ollama.com/api/tags",
            "  https://ollama.com/api/chat  ",
        ] {
            assert_eq!(normalize_ollama_base(input), "https://ollama.com", "input: {input:?}");
        }
        // A port is part of the host, not a path to strip.
        assert_eq!(
            normalize_ollama_base("http://192.168.1.10:11434/api/chat"),
            "http://192.168.1.10:11434"
        );
    }

    #[test]
    fn ollama_cloud_refuses_to_guess_a_host_instead_of_using_the_local_daemon() {
        // The old fallback answered from localhost:11434, making this provider
        // silently identical to ollama-local.
        let err = ollama_cloud_base("").expect_err("a blank endpoint must not resolve");
        assert!(err.contains("Endpoint URL"), "unhelpful message: {err}");
        assert!(!err.contains("localhost"), "must not point at the local daemon: {err}");

        assert!(ollama_cloud_base("   ").is_err());
        assert_eq!(ollama_cloud_base("https://ollama.com/api").unwrap(), "https://ollama.com");
    }

    /// The same table is asserted in `src/lib/aiProviderConfig.test.ts`. The two
    /// implementations feed one endpoint setting and must not diverge.
    #[test]
    fn every_form_of_a_proxy_url_reduces_to_one_base() {
        for input in [
            "http://localhost:4000",
            "http://localhost:4000/",
            "http://localhost:4000/v1",
            "http://localhost:4000/v1/",
            "http://localhost:4000/v1/chat/completions",
            "  http://localhost:4000/v1  ",
        ] {
            assert_eq!(normalize_openai_base(input), "http://localhost:4000/v1", "input: {input:?}");
        }
    }

    #[test]
    fn a_gateway_mounted_under_a_path_keeps_it() {
        assert_eq!(
            normalize_openai_base("https://openrouter.ai/api/v1"),
            "https://openrouter.ai/api/v1"
        );
        assert_eq!(
            normalize_openai_base("https://api.groq.com/openai/v1/chat/completions"),
            "https://api.groq.com/openai/v1"
        );
    }

    #[test]
    fn an_empty_endpoint_stays_empty_so_the_caller_picks_its_default() {
        assert_eq!(normalize_openai_base(""), "");
        assert_eq!(normalize_openai_base("   "), "");
    }

    #[test]
    fn multiple_system_messages_are_joined_with_blank_line() {
        let msgs = vec![
            super::ChatMessage {
                role: "system".into(),
                content: "Rule 1".into(),
            },
            super::ChatMessage {
                role: "user".into(),
                content: "Hi".into(),
            },
            super::ChatMessage {
                role: "system".into(),
                content: "Rule 2".into(),
            },
        ];
        assert_eq!(super::collect_system_messages(&msgs), "Rule 1\n\nRule 2");
    }

    #[test]
    fn anthropic_text_joins_all_text_blocks_in_order() {
        let body = serde_json::json!({
            "content": [
                { "type": "thinking", "thinking": "hmm" },
                { "type": "text", "text": "Hello " },
                { "type": "text", "text": "world!" }
            ]
        });
        assert_eq!(
            super::extract_anthropic_text(&body),
            Some("Hello world!".to_string())
        );
    }

    #[tokio::test]
    async fn list_models_surfaces_http_401_errors_instead_of_empty_array() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..4 {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 1024];
                    let _ = sock.read(&mut buf).await;
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 23\r\nConnection: close\r\n\r\n{\"error\":\"invalid_key\"}",
                        )
                        .await;
                }
            }
        });

        let base = format!("http://{addr}");
        for res in [
            super::list_ollama_models(&base, "bad").await,
            super::list_gemini_models("bad", &base).await,
            super::list_anthropic_models("bad", &base).await,
            super::list_openai_models("bad", &base, false).await,
        ] {
            let err = res.expect_err("HTTP 401 must return Err rather than Ok(\"[]\")");
            assert!(
                err.contains("Provider returned HTTP 401"),
                "unexpected error: {err}"
            );
        }
        let _ = server.await;
    }

    #[test]
    fn a2a_default_session_is_hidden_from_personal_conversations_unless_requested() {
        let conn = rusqlite::Connection::open_in_memory().expect("in-memory sqlite");
        super::ensure_chat_schema(&conn).expect("chat schema");

        conn.execute(
            "INSERT INTO chat_conversations (id, title) VALUES (?1, ?2)",
            rusqlite::params![super::A2A_DEFAULT_CONVERSATION_ID, "External A2A"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chat_messages (id, role, content, conversation_id) VALUES (?1, 'user', 'automated check', ?2)",
            rusqlite::params!["m-a2a-1", super::A2A_DEFAULT_CONVERSATION_ID],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO chat_conversations (id, title) VALUES ('personal-1', 'My Thread')",
            [],
        )
        .unwrap();

        let personal_only = super::list_conversations_on_conn(&conn, false).unwrap();
        assert!(
            personal_only
                .iter()
                .all(|c| c.id != super::A2A_DEFAULT_CONVERSATION_ID),
            "A2A default session must never appear in personal list"
        );
        assert!(personal_only.iter().any(|c| c.id == "personal-1"));
        assert!(personal_only.iter().any(|c| c.id == super::DEFAULT_CONVERSATION_ID));

        let with_a2a = super::list_conversations_on_conn(&conn, true).unwrap();
        assert!(
            with_a2a
                .iter()
                .any(|c| c.id == super::A2A_DEFAULT_CONVERSATION_ID),
            "include_a2a=true must include A2A default session"
        );
    }
}
