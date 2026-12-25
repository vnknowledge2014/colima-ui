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

    let db_path = crate::commands::knowledge_bank::db_path();
    if let Some(dir) = db_path.parent() {
        let _ = crate::path_util::ensure_private_dir(dir);
    }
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

/// Shared HTTP client — connection pooling across requests with merged OS + Mozilla TLS roots.
/// Redirects are disabled so provider API keys are never forwarded across redirects.
/// Return `true` when `url` targets a loopback address (`localhost`, `127.0.0.1`, `::1`).
///
/// Loopback HTTP traffic (local Ollama daemon, local LiteLLM/vLLM proxies) must never be
/// routed through `HTTP_PROXY` / `HTTPS_PROXY` environment proxies.
pub(crate) fn is_loopback_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url.trim()) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let clean = host.trim_matches(|c| c == '[' || c == ']');
    clean.eq_ignore_ascii_case("localhost") || clean == "127.0.0.1" || clean == "::1"
}

fn http_client() -> reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            crate::tls_roots::client_builder()
                .timeout(std::time::Duration::from_secs(120))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default()
        })
        .clone()
}

fn loopback_http_client() -> reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            crate::tls_roots::client_builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(120))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default()
        })
        .clone()
}

fn http_client_for_url(url: &str) -> reqwest::Client {
    if is_loopback_url(url) {
        loopback_http_client()
    } else {
        http_client()
    }
}

/// Streaming HTTP client with merged OS + Mozilla TLS roots and longer overall timeout.
fn stream_http_client() -> reqwest::Client {
    use std::sync::OnceLock;
    static STREAM_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    STREAM_CLIENT
        .get_or_init(|| {
            crate::tls_roots::client_builder()
                .connect_timeout(std::time::Duration::from_secs(30))
                .timeout(std::time::Duration::from_secs(300))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default()
        })
        .clone()
}

fn loopback_stream_http_client() -> reqwest::Client {
    use std::sync::OnceLock;
    static STREAM_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    STREAM_CLIENT
        .get_or_init(|| {
            crate::tls_roots::client_builder()
                .no_proxy()
                .connect_timeout(std::time::Duration::from_secs(30))
                .timeout(std::time::Duration::from_secs(300))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default()
        })
        .clone()
}

fn stream_http_client_for_url(url: &str) -> reqwest::Client {
    if is_loopback_url(url) {
        loopback_stream_http_client()
    } else {
        stream_http_client()
    }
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
pub async fn ai_chat(mut request: AiChatRequest) -> Result<String, crate::error::ColimaError> {
    async move {
    validate_ai_endpoint(&request.endpoint)?;
    validate_model_identifier(&request.provider, &request.model)?;
    request.api_key =
        crate::commands::secret_store::resolve_api_key(&request.provider, &request.api_key);
    match request.provider.as_str() {
        "anthropic" => call_anthropic(&request).await,
        // A compatible gateway differs from OpenAI only in its base URL, which
        // `call_openai` already reads from the request.
        "openai" | "openai-compatible" => call_openai(&request).await,
        "gemini" => call_gemini(&request).await,
        "ollama-local" => call_ollama(&request, "http://127.0.0.1:11434").await,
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
pub async fn ai_list_models(
    provider: String,
    api_key: String,
    endpoint: String,
) -> Result<String, crate::error::ColimaError> {
    async move {
    validate_ai_endpoint(&endpoint)?;
    let resolved_key = crate::commands::secret_store::resolve_api_key(&provider, &api_key);
    match provider.as_str() {
        "ollama-local" => list_ollama_models("http://127.0.0.1:11434", "").await,
        "ollama-cloud" => {
            let ep = ollama_cloud_base(&endpoint)?;
            validate_ai_endpoint(&ep)?;
            list_ollama_models(&ep, &resolved_key).await
        }
        "gemini" => list_gemini_models(&resolved_key, &endpoint).await,
        "anthropic" => list_anthropic_models(&resolved_key, &endpoint).await,
        "openai" => list_openai_models(&resolved_key, &endpoint, true).await,
        // A gateway's catalogue is its own — Llama, Mistral, DeepSeek and the
        // rest would all be dropped by the OpenAI-only name filter.
        "openai-compatible" => list_openai_models(&resolved_key, &endpoint, false).await,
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
    let mut req = http_client_for_url(&url).get(&url);
    if !api_key.is_empty() {
        req = req.header("Authorization", format!("Bearer {}", api_key));
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format_provider_send_error("ollama", &url, e, api_key))?;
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

    let resp = http_client_for_url(&url)
        .get(&url)
        .header("x-goog-api-key", api_key)
        .send()
        .await
        .map_err(|e| format_provider_send_error("gemini", &url, e, api_key))?;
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

    let resp = http_client_for_url(&url)
        .get(&url)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .send()
        .await
        .map_err(|e| format_provider_send_error("anthropic", &url, e, api_key))?;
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

    let mut req = http_client_for_url(&url).get(&url);
    if !api_key.is_empty() {
        req = req.header("Authorization", format!("Bearer {}", api_key));
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format_provider_send_error("openai", &url, e, api_key))?;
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

    let resp = http_client_for_url(&url)
        .post(&url)
        .header("Content-Type", "application/json")
        .header("x-api-key", &req.api_key)
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await
        .map_err(|e| format_provider_send_error(&req.provider, &url, e, &req.api_key))?;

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

    let resp = http_client_for_url(&url)
        .post(&url)
        .header("Content-Type", "application/json")
        .header("Authorization", format!("Bearer {}", req.api_key))
        .json(&body)
        .send()
        .await
        .map_err(|e| format_provider_send_error(&req.provider, &url, e, &req.api_key))?;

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

    let resp = http_client_for_url(&url)
        .post(&url)
        .header("Content-Type", "application/json")
        .header("x-goog-api-key", &req.api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| format_provider_send_error(&req.provider, &url, e, &req.api_key))?;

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

    let mut request = http_client_for_url(&url)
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
        .map_err(|e| format_provider_send_error(&req.provider, &url, e, &req.api_key))?;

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

// ===== Streaming Chat Proxy (Tauri IPC + HTTP SSE) =====

/// Stream event produced by [`stream_chat_to_channel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiStreamEvent {
    Chunk { text: String },
    Done,
    Error { message: String },
}

fn default_stream_model(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "claude-3-5-sonnet-latest",
        "openai" | "openai-compatible" => "gpt-4o-mini",
        "gemini" => "gemini-2.0-flash",
        "ollama-local" | "ollama-cloud" => "llama3",
        _ => "",
    }
}

fn scrub_secret_and_redact(text: &str, api_key: &str) -> String {
    let scrubbed = if api_key.trim().len() >= 4 {
        text.replace(api_key.trim(), "<redacted>")
    } else {
        text.to_string()
    };
    crate::redact::redact(&scrubbed)
}

fn format_provider_send_error(
    provider: &str,
    safe_url: &str,
    err: reqwest::Error,
    api_key: &str,
) -> String {
    let detail = if err.is_connect() {
        format!(
            "Cannot connect to {} at {}. Make sure the service is running or update the Endpoint URL in Settings → AI Provider.",
            provider, safe_url
        )
    } else {
        crate::redact::redact_err(
            &format!(
                "Could not reach {} at {}. Check the Endpoint URL in Settings",
                provider, safe_url
            ),
            err,
        )
    };
    scrub_secret_and_redact(&detail, api_key)
}

fn strip_think_tags_ci(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('<') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let lower_prefix: String = after.chars().take(8).collect::<String>().to_ascii_lowercase();
        if lower_prefix.starts_with("<think>") {
            rest = &after["<think>".len()..];
        } else if lower_prefix.starts_with("</think>") {
            rest = &after["</think>".len()..];
        } else {
            out.push('<');
            rest = &after[1..];
        }
    }
    out.push_str(rest);
    out
}

fn extract_stream_error_detail(data: &serde_json::Value) -> Option<String> {
    let obj = data.as_object()?;
    let has_error = obj.get("error").is_some_and(|v| !v.is_null() && v != false);
    let is_error_type = obj.get("type").and_then(|v| v.as_str()) == Some("error");
    if !has_error && !is_error_type {
        return None;
    }

    let detail = if let Some(err_val) = obj.get("error") {
        if let Some(s) = err_val.as_str() {
            s.to_string()
        } else if let Some(msg) = err_val.get("message").and_then(|m| m.as_str()) {
            msg.to_string()
        } else {
            err_val.to_string()
        }
    } else if let Some(msg) = obj.get("message").and_then(|m| m.as_str()) {
        msg.to_string()
    } else {
        data.to_string()
    };

    Some(format!("LLM stream error: {detail}"))
}

struct StreamEmitter<'a> {
    tx: &'a tokio::sync::mpsc::Sender<AiStreamEvent>,
    in_thinking: bool,
    api_key: &'a str,
}

impl<'a> StreamEmitter<'a> {
    async fn emit_thinking(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return true;
        }
        let clean = strip_think_tags_ci(text);
        if clean.is_empty() {
            return true;
        }
        if !self.in_thinking {
            if self
                .tx
                .send(AiStreamEvent::Chunk {
                    text: "<think>".to_string(),
                })
                .await
                .is_err()
            {
                return false;
            }
            self.in_thinking = true;
        }
        self.tx
            .send(AiStreamEvent::Chunk { text: clean })
            .await
            .is_ok()
    }

    async fn emit_content(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return true;
        }
        if self.in_thinking {
            if self
                .tx
                .send(AiStreamEvent::Chunk {
                    text: "</think>\n\n".to_string(),
                })
                .await
                .is_err()
            {
                return false;
            }
            self.in_thinking = false;
        }
        self.tx
            .send(AiStreamEvent::Chunk {
                text: text.to_string(),
            })
            .await
            .is_ok()
    }

    async fn finish_thinking(&mut self) -> bool {
        if self.in_thinking {
            self.in_thinking = false;
            return self
                .tx
                .send(AiStreamEvent::Chunk {
                    text: "</think>\n\n".to_string(),
                })
                .await
                .is_ok();
        }
        true
    }

    async fn emit_error(&mut self, raw: &str) {
        let message = scrub_secret_and_redact(raw, self.api_key);
        let _ = self.tx.send(AiStreamEvent::Error { message }).await;
    }
}

enum LineAction {
    Continue,
    StopDone,
    StopError,
}

async fn process_stream_line(
    provider: &str,
    trimmed: &str,
    emitter: &mut StreamEmitter<'_>,
) -> LineAction {
    if trimmed.is_empty() {
        return LineAction::Continue;
    }

    let is_ollama = provider == "ollama-local" || provider == "ollama-cloud";
    let is_gemini = provider == "gemini";
    let is_openai = provider == "openai" || provider == "openai-compatible";
    let is_anthropic = provider == "anthropic";

    if is_ollama {
        let data_str = trimmed.strip_prefix("data: ").unwrap_or(trimmed).trim();
        if data_str == "[DONE]" {
            return LineAction::Continue;
        }
        let Ok(data) = serde_json::from_str::<serde_json::Value>(data_str) else {
            return LineAction::Continue;
        };
        if let Some(err_msg) = extract_stream_error_detail(&data) {
            emitter.emit_error(&err_msg).await;
            return LineAction::StopError;
        }
        if let Some(thinking) = data["message"]["thinking"].as_str() {
            if !emitter.emit_thinking(thinking).await {
                return LineAction::StopDone;
            }
        }
        if let Some(content) = data["message"]["content"].as_str() {
            if !emitter.emit_content(content).await {
                return LineAction::StopDone;
            }
        }
        return LineAction::Continue;
    }

    if let Some(raw_data) = trimmed.strip_prefix("data: ") {
        let data_str = raw_data.trim();
        if data_str == "[DONE]" {
            return LineAction::Continue;
        }
        let Ok(data) = serde_json::from_str::<serde_json::Value>(data_str) else {
            return LineAction::Continue;
        };
        if let Some(err_msg) = extract_stream_error_detail(&data) {
            emitter.emit_error(&err_msg).await;
            return LineAction::StopError;
        }

        if is_gemini {
            if let Some(parts) = data["candidates"][0]["content"]["parts"].as_array() {
                for part in parts {
                    let is_thought = part["thought"].as_bool() == Some(true);
                    if let Some(text) = part["text"].as_str() {
                        let ok = if is_thought {
                            emitter.emit_thinking(text).await
                        } else {
                            emitter.emit_content(text).await
                        };
                        if !ok {
                            return LineAction::StopDone;
                        }
                    }
                }
            }
        } else if is_openai {
            let delta = &data["choices"][0]["delta"];
            if !delta.is_null() {
                if let Some(reasoning) = delta["reasoning_content"]
                    .as_str()
                    .or_else(|| delta["reasoning"].as_str())
                {
                    if !emitter.emit_thinking(reasoning).await {
                        return LineAction::StopDone;
                    }
                }
                if let Some(content) = delta["content"].as_str() {
                    if !emitter.emit_content(content).await {
                        return LineAction::StopDone;
                    }
                }
            }
        } else if is_anthropic && data["type"].as_str() == Some("content_block_delta") {
            let delta = &data["delta"];
            let thinking = if delta["type"].as_str() == Some("thinking_delta") {
                delta["thinking"].as_str()
            } else {
                delta["thinking"]
                    .as_str()
                    .or_else(|| delta["thinking_delta"].as_str())
            };
            if let Some(t) = thinking {
                if !emitter.emit_thinking(t).await {
                    return LineAction::StopDone;
                }
            }
            if let Some(text) = delta["text"].as_str() {
                if !emitter.emit_content(text).await {
                    return LineAction::StopDone;
                }
            }
        }
        return LineAction::Continue;
    }

    if is_gemini {
        let json_str = if trimmed.starts_with(", {") || trimmed.starts_with(",{") {
            match trimmed.find('{') {
                Some(idx) => &trimmed[idx..],
                None => return LineAction::Continue,
            }
        } else {
            trimmed
        };
        if json_str.starts_with('{') {
            let Ok(data) = serde_json::from_str::<serde_json::Value>(json_str) else {
                return LineAction::Continue;
            };
            if let Some(err_msg) = extract_stream_error_detail(&data) {
                emitter.emit_error(&err_msg).await;
                return LineAction::StopError;
            }
            if let Some(parts) = data["candidates"][0]["content"]["parts"].as_array() {
                for part in parts {
                    let is_thought = part["thought"].as_bool() == Some(true);
                    if let Some(text) = part["text"].as_str() {
                        let ok = if is_thought {
                            emitter.emit_thinking(text).await
                        } else {
                            emitter.emit_content(text).await
                        };
                        if !ok {
                            return LineAction::StopDone;
                        }
                    }
                }
            }
        }
    }

    LineAction::Continue
}

fn build_streaming_request(
    req: &AiChatRequest,
) -> Result<(String, reqwest::RequestBuilder), String> {
    let provider = req.provider.trim();
    let model = if req.model.trim().is_empty() {
        default_stream_model(provider).to_string()
    } else {
        req.model.trim().to_string()
    };
    validate_ai_endpoint(&req.endpoint)?;
    validate_model_identifier(provider, &model)?;

    match provider {
        "anthropic" => {
            let base = if req.endpoint.trim().is_empty() {
                "https://api.anthropic.com/v1"
            } else {
                req.endpoint.trim().trim_end_matches('/')
            };
            let url = format!("{base}/messages");
            let messages: Vec<serde_json::Value> = req
                .messages
                .iter()
                .filter(|m| m.role != "system")
                .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
                .collect();
            let system_msg = collect_system_messages(&req.messages);
            let body = serde_json::json!({
                "model": model,
                "max_tokens": 4096,
                "system": system_msg,
                "messages": messages,
                "stream": true
            });
            let builder = stream_http_client_for_url(&url)
                .post(&url)
                .header("Content-Type", "application/json")
                .header("x-api-key", &req.api_key)
                .header("anthropic-version", "2023-06-01")
                .json(&body);
            Ok((url, builder))
        }
        "openai" | "openai-compatible" => {
            let base = if req.endpoint.trim().is_empty() {
                "https://api.openai.com/v1".to_string()
            } else {
                normalize_openai_base(&req.endpoint)
            };
            let url = format!("{base}/chat/completions");
            let messages: Vec<serde_json::Value> = req
                .messages
                .iter()
                .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
                .collect();
            let body = serde_json::json!({
                "model": model,
                "messages": messages,
                "stream": true
            });
            let mut builder = stream_http_client_for_url(&url)
                .post(&url)
                .header("Content-Type", "application/json");
            if !req.api_key.is_empty() {
                builder = builder.header("Authorization", format!("Bearer {}", req.api_key));
            }
            Ok((url, builder.json(&body)))
        }
        "gemini" => {
            let base = if req.endpoint.trim().is_empty() {
                "https://generativelanguage.googleapis.com/v1beta"
            } else {
                req.endpoint.trim().trim_end_matches('/')
            };
            // Key stays in `x-goog-api-key` header, never the query string.
            let url = format!("{base}/models/{model}:streamGenerateContent?alt=sse");
            let system_instruction = collect_system_messages(&req.messages);
            let mut contents: Vec<serde_json::Value> = Vec::new();
            for msg in &req.messages {
                match msg.role.as_str() {
                    "system" => {}
                    "assistant" => contents.push(serde_json::json!({
                        "role": "model",
                        "parts": [{"text": msg.content}]
                    })),
                    _ => contents.push(serde_json::json!({
                        "role": "user",
                        "parts": [{"text": msg.content}]
                    })),
                }
            }
            let mut body = serde_json::json!({ "contents": contents });
            if !system_instruction.is_empty() {
                body["systemInstruction"] = serde_json::json!({
                    "parts": [{"text": system_instruction}]
                });
            }
            let builder = stream_http_client_for_url(&url)
                .post(&url)
                .header("Content-Type", "application/json")
                .header("x-goog-api-key", &req.api_key)
                .json(&body);
            Ok((url, builder))
        }
        "ollama-local" => {
            let base = if req.endpoint.trim().is_empty() {
                "http://127.0.0.1:11434".to_string()
            } else {
                normalize_ollama_base(&req.endpoint)
            };
            validate_ai_endpoint(&base)?;
            let url = format!("{base}/api/chat");
            let messages: Vec<serde_json::Value> = req
                .messages
                .iter()
                .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
                .collect();
            let body = serde_json::json!({
                "model": model,
                "messages": messages,
                "stream": true
            });
            let mut builder = stream_http_client_for_url(&url)
                .post(&url)
                .header("Content-Type", "application/json");
            if !req.api_key.is_empty() {
                builder = builder.header("Authorization", format!("Bearer {}", req.api_key));
            }
            Ok((url, builder.json(&body)))
        }
        "ollama-cloud" => {
            let base = ollama_cloud_base(&req.endpoint)?;
            validate_ai_endpoint(&base)?;
            let url = format!("{base}/api/chat");
            let messages: Vec<serde_json::Value> = req
                .messages
                .iter()
                .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
                .collect();
            let body = serde_json::json!({
                "model": model,
                "messages": messages,
                "stream": true
            });
            let mut builder = stream_http_client_for_url(&url)
                .post(&url)
                .header("Content-Type", "application/json");
            if !req.api_key.is_empty() {
                builder = builder.header("Authorization", format!("Bearer {}", req.api_key));
            }
            Ok((url, builder.json(&body)))
        }
        other => Err(format!("Unknown provider: {other}")),
    }
}

/// Stream LLM completion chunks (SSE or NDJSON) into `tx` via Rust's TLS-validated client.
///
/// Resolves empty/sentinel API keys via [`crate::commands::secret_store::resolve_api_key`]
/// and redacts any credential occurrences from error paths.
pub async fn stream_chat_to_channel(
    mut req: AiChatRequest,
    tx: tokio::sync::mpsc::Sender<AiStreamEvent>,
) {
    req.api_key =
        crate::commands::secret_store::resolve_api_key(&req.provider, &req.api_key);

    let (url, builder) = match build_streaming_request(&req) {
        Ok(pair) => pair,
        Err(msg) => {
            let safe = scrub_secret_and_redact(&msg, &req.api_key);
            let _ = tx.send(AiStreamEvent::Error { message: safe }).await;
            return;
        }
    };

    let safe_url = url.split('?').next().unwrap_or(&url);
    let mut resp = match builder.send().await {
        Ok(r) => r,
        Err(err) => {
            let message = format_provider_send_error(&req.provider, safe_url, err, &req.api_key);
            let _ = tx.send(AiStreamEvent::Error { message }).await;
            return;
        }
    };

    if !resp.status().is_success() {
        let status = resp.status();
        let mut err_buf = Vec::new();
        while let Ok(Some(chunk)) = resp.chunk().await {
            let remaining = 64 * 1024 - err_buf.len();
            if remaining == 0 {
                break;
            }
            let take = chunk.len().min(remaining);
            err_buf.extend_from_slice(&chunk[..take]);
        }
        let body_text = String::from_utf8_lossy(&err_buf);
        let raw = format!("HTTP Error {}: {}", status.as_u16(), body_text);
        let message = scrub_secret_and_redact(&raw, &req.api_key);
        let _ = tx.send(AiStreamEvent::Error { message }).await;
        return;
    }

    let mut emitter = StreamEmitter {
        tx: &tx,
        in_thinking: false,
        api_key: &req.api_key,
    };

    // Buffer raw bytes until `\n` so multi-byte UTF-8 characters split across
    // TCP packets decode intact.
    let mut byte_buf: Vec<u8> = Vec::new();
    let provider = req.provider.trim();

    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                byte_buf.extend_from_slice(&chunk);
                let mut start = 0usize;
                while let Some(rel_nl) = byte_buf[start..].iter().position(|&b| b == b'\n') {
                    let end = start + rel_nl;
                    let line = String::from_utf8_lossy(&byte_buf[start..end]);
                    let trimmed = line.trim();
                    match process_stream_line(provider, trimmed, &mut emitter).await {
                        LineAction::Continue => {}
                        LineAction::StopDone => {
                            let _ = emitter.finish_thinking().await;
                            let _ = tx.send(AiStreamEvent::Done).await;
                            return;
                        }
                        LineAction::StopError => return,
                    }
                    start = end + 1;
                }
                if start > 0 {
                    byte_buf.drain(..start);
                }
            }
            Ok(None) => break,
            Err(err) => {
                let msg = crate::redact::redact_err("LLM stream read error", err);
                emitter.emit_error(&msg).await;
                return;
            }
        }
    }

    if !byte_buf.is_empty() {
        let tail = String::from_utf8_lossy(&byte_buf);
        let trimmed = tail.trim();
        if !trimmed.is_empty()
            && matches!(
                process_stream_line(provider, trimmed, &mut emitter).await,
                LineAction::StopError
            )
        {
            return;
        }
    }

    let _ = emitter.finish_thinking().await;
    let _ = tx.send(AiStreamEvent::Done).await;
}

/// Tauri command that proxies an AI streaming chat request via Rust TLS and emits
/// `ai-chat-stream-chunk`, `ai-chat-stream-done`, and `ai-chat-stream-error` events.
#[tauri::command]
pub async fn ai_chat_stream(
    app: tauri::AppHandle,
    stream_id: String,
    req: AiChatRequest,
) -> Result<(), String> {
    use tauri::Emitter;

    if stream_id.trim().is_empty() {
        return Err("streamId must not be empty".to_string());
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel::<AiStreamEvent>(64);
    let driver = tokio::spawn(stream_chat_to_channel(req, tx));

    let mut first_error: Option<String> = None;
    while let Some(ev) = rx.recv().await {
        match ev {
            AiStreamEvent::Chunk { text } => {
                let _ = app.emit(
                    "ai-chat-stream-chunk",
                    serde_json::json!({ "streamId": stream_id, "text": text }),
                );
            }
            AiStreamEvent::Done => {
                let _ = app.emit(
                    "ai-chat-stream-done",
                    serde_json::json!({ "streamId": stream_id }),
                );
            }
            AiStreamEvent::Error { message } => {
                let _ = app.emit(
                    "ai-chat-stream-error",
                    serde_json::json!({ "streamId": stream_id, "message": message }),
                );
                if first_error.is_none() {
                    first_error = Some(message);
                }
            }
        }
    }

    if let Err(join_err) = driver.await {
        let msg = crate::redact::redact_err("AI stream task failed", join_err);
        let _ = app.emit(
            "ai-chat-stream-error",
            serde_json::json!({ "streamId": stream_id, "message": msg }),
        );
        return Err(msg);
    }

    match first_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// Start a unified AG-UI v1.0 agent run, emitting `ag-ui-event:{run_id}` events
/// on the Tauri event bus and returning `run_id` immediately.
#[allow(clippy::unused_async)]
#[tauri::command]
pub async fn ai_agent_stream(
    app: tauri::AppHandle,
    mut req: crate::commands::ai_agui::AgUiRunRequest,
) -> Result<String, crate::error::ColimaError> {
    use tauri::Emitter;

    let run_id = req
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("agui-{}", uuid::Uuid::now_v7()), str::to_owned);
    req.run_id = Some(run_id.clone());

    let (tx, mut rx) = tokio::sync::mpsc::channel::<gap_agui::AgUiEvent>(64);
    tokio::spawn(crate::commands::ai_agui::run_agui_stream(req, tx));

    let event_name = format!("ag-ui-event:{run_id}");
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let _ = app.emit(&event_name, &ev);
        }
    });

    Ok(run_id)
}

/// Resolve a pending AG-UI human-in-the-loop interrupt (`"approve" | "deny" | "dry_run"`).
#[tauri::command]
pub async fn ai_agent_resume(
    run_id: String,
    interrupt_id: String,
    decision: String,
) -> Result<serde_json::Value, crate::error::ColimaError> {
    crate::commands::ai_agui::resume_interrupt(&run_id, &interrupt_id, &decision)
        .await
        .map_err(crate::error::ColimaError::from)
}

/// Atomically delete `message_id` and every subsequent message in `conversation_id`.
#[allow(clippy::unused_async)]
#[tauri::command]
pub async fn ai_truncate_messages_from(
    conversation_id: String,
    message_id: String,
) -> Result<usize, crate::error::ColimaError> {
    crate::commands::knowledge_bank::truncate_ai_messages_from(&conversation_id, &message_id)
        .map_err(crate::error::ColimaError::from)
}

/// List durable scheduled AI prompt rows from SQLite `ai_schedules`.
#[allow(clippy::unused_async)]
#[tauri::command]
pub async fn ai_list_schedules(
) -> Result<Vec<crate::commands::knowledge_bank::AiScheduleRow>, crate::error::ColimaError> {
    crate::commands::knowledge_bank::list_ai_schedules().map_err(crate::error::ColimaError::from)
}

/// Create or update a durable scheduled AI prompt row in SQLite `ai_schedules`.
#[allow(clippy::unused_async)]
#[tauri::command]
pub async fn ai_save_schedule(
    schedule: crate::commands::knowledge_bank::AiScheduleRow,
) -> Result<crate::commands::knowledge_bank::AiScheduleRow, crate::error::ColimaError> {
    crate::commands::knowledge_bank::save_ai_schedule(schedule)
        .map_err(crate::error::ColimaError::from)
}

/// Delete a durable scheduled AI prompt row by ID from SQLite `ai_schedules`.
#[allow(clippy::unused_async)]
#[tauri::command]
pub async fn ai_delete_schedule(id: String) -> Result<bool, crate::error::ColimaError> {
    crate::commands::knowledge_bank::delete_ai_schedule(&id)
        .map_err(crate::error::ColimaError::from)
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

    async fn spawn_mock_sse_server(
        status_line: &'static str,
        chunks: Vec<Vec<u8>>,
    ) -> (String, tokio::sync::oneshot::Receiver<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (req_tx, req_rx) = tokio::sync::oneshot::channel();

        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let _ = req_tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                let header = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                );
                let _ = sock.write_all(header.as_bytes()).await;
                for part in chunks {
                    let frame = format!("{:X}\r\n", part.len());
                    let _ = sock.write_all(frame.as_bytes()).await;
                    let _ = sock.write_all(&part).await;
                    let _ = sock.write_all(b"\r\n").await;
                    let _ = sock.flush().await;
                }
                let _ = sock.write_all(b"0\r\n\r\n").await;
            }
        });

        (format!("http://{addr}"), req_rx)
    }

    #[tokio::test]
    async fn stream_chat_handles_openai_thinking_and_keychain_resolution() {
        let _guard = crate::commands::secret_store::TEST_SECRET_STORE_GUARD
            .lock()
            .await;
        crate::commands::secret_store::store_secret("openai", "sk-test-openai-keychain-999")
            .unwrap();

        let (base, req_rx) = spawn_mock_sse_server(
            "200 OK",
            vec![
                b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Step 1 \"}}]}\n\n".to_vec(),
                b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Step 2\"}}]}\n\n".to_vec(),
                b"data: {\"choices\":[{\"delta\":{\"content\":\"Final answer\"}}]}\n\n".to_vec(),
                b"data: [DONE]\n\n".to_vec(),
            ],
        )
        .await;

        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        super::stream_chat_to_channel(
            super::AiChatRequest {
                provider: "openai".to_string(),
                model: "gpt-4o-mini".to_string(),
                api_key: crate::commands::secret_store::KEYCHAIN_SENTINEL.to_string(),
                messages: vec![super::ChatMessage {
                    role: "user".to_string(),
                    content: "hi".to_string(),
                }],
                endpoint: base,
            },
            tx,
        )
        .await;

        let raw_req = req_rx.await.unwrap();
        assert!(
            raw_req.contains("sk-test-openai-keychain-999"),
            "resolved keychain secret must be sent to provider"
        );

        let mut text = String::new();
        let mut saw_done = false;
        while let Some(ev) = rx.recv().await {
            match ev {
                super::AiStreamEvent::Chunk { text: c } => text.push_str(&c),
                super::AiStreamEvent::Done => saw_done = true,
                super::AiStreamEvent::Error { message } => panic!("unexpected error: {message}"),
            }
        }
        assert!(saw_done);
        assert_eq!(text, "<think>Step 1 Step 2</think>\n\nFinal answer");

        let _ = crate::commands::secret_store::delete_secret("openai");
    }

    #[tokio::test]
    async fn stream_chat_handles_anthropic_gemini_and_ollama_ndjson() {
        // 1. Anthropic
        let (ant_base, _) = spawn_mock_sse_server(
            "200 OK",
            vec![
                b"data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Deliberating...\"}}\n\n".to_vec(),
                b"data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Restart container.\"}}\n\n".to_vec(),
            ],
        )
        .await;
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        super::stream_chat_to_channel(
            super::AiChatRequest {
                provider: "anthropic".to_string(),
                model: "claude-3-7-sonnet-latest".to_string(),
                api_key: "sk-ant-test-key".to_string(),
                messages: vec![super::ChatMessage {
                    role: "user".into(),
                    content: "help".into(),
                }],
                endpoint: ant_base,
            },
            tx,
        )
        .await;
        let mut ant_text = String::new();
        while let Some(ev) = rx.recv().await {
            if let super::AiStreamEvent::Chunk { text } = ev {
                ant_text.push_str(&text);
            }
        }
        assert_eq!(ant_text, "<think>Deliberating...</think>\n\nRestart container.");

        // 2. Gemini (?alt=sse + x-goog-api-key header, never query string)
        let (gem_base, gem_req_rx) = spawn_mock_sse_server(
            "200 OK",
            vec![
                b"data: {\"candidates\":[{\"content\":{\"parts\":[{\"thought\":true,\"text\":\"Checking\"}]}}]}\n\n".to_vec(),
                b"data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Healthy\"}]}}]}\n\n".to_vec(),
            ],
        )
        .await;
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        super::stream_chat_to_channel(
            super::AiChatRequest {
                provider: "gemini".to_string(),
                model: "gemini-2.0-flash".to_string(),
                api_key: "AIzaTestGeminiKey1234567890".to_string(),
                messages: vec![super::ChatMessage {
                    role: "user".into(),
                    content: "status".into(),
                }],
                endpoint: gem_base,
            },
            tx,
        )
        .await;
        let gem_req = gem_req_rx.await.unwrap();
        assert!(gem_req.contains("streamGenerateContent?alt=sse"));
        assert!(!gem_req.contains("?alt=sse&key="));
        assert!(gem_req.to_ascii_lowercase().contains("x-goog-api-key: aizatestgeminikey1234567890"));
        let mut gem_text = String::new();
        while let Some(ev) = rx.recv().await {
            if let super::AiStreamEvent::Chunk { text } = ev {
                gem_text.push_str(&text);
            }
        }
        assert_eq!(gem_text, "<think>Checking</think>\n\nHealthy");

        // 3. Ollama NDJSON with split UTF-8 bytes
        let split_utf8 = b"{\"message\":{\"content\":\"Xin ch\xC3".to_vec();
        let split_utf8_rest = b"\xA0o\"}}\n".to_vec();
        let (oll_base, _) = spawn_mock_sse_server("200 OK", vec![split_utf8, split_utf8_rest]).await;
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        super::stream_chat_to_channel(
            super::AiChatRequest {
                provider: "ollama-local".to_string(),
                model: "llama3".to_string(),
                api_key: String::new(),
                messages: vec![super::ChatMessage {
                    role: "user".into(),
                    content: "hi".into(),
                }],
                endpoint: oll_base,
            },
            tx,
        )
        .await;
        let mut oll_text = String::new();
        while let Some(ev) = rx.recv().await {
            if let super::AiStreamEvent::Chunk { text } = ev {
                oll_text.push_str(&text);
            }
        }
        assert_eq!(oll_text, "Xin chào");
    }

    #[tokio::test]
    async fn stream_chat_redacts_api_keys_in_http_and_stream_errors() {
        let secret = "sk-ant-never-leak-this-secret-value-12345";
        let (err_base, _) = spawn_mock_sse_server(
            "401 Unauthorized",
            vec![format!("{{\"error\":\"invalid key {secret}\"}}").into_bytes()],
        )
        .await;

        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        super::stream_chat_to_channel(
            super::AiChatRequest {
                provider: "anthropic".to_string(),
                model: "claude-3-5-sonnet-latest".to_string(),
                api_key: secret.to_string(),
                messages: vec![super::ChatMessage {
                    role: "user".into(),
                    content: "hi".into(),
                }],
                endpoint: err_base,
            },
            tx,
        )
        .await;

        let mut got_error = None;
        while let Some(ev) = rx.recv().await {
            if let super::AiStreamEvent::Error { message } = ev {
                got_error = Some(message);
            }
        }
        let msg = got_error.expect("expected redacted error event");
        assert!(msg.contains("HTTP Error 401"));
        assert!(!msg.contains(secret), "raw API key leaked: {msg}");
    }

    #[test]
    fn is_loopback_url_identifies_local_daemons_and_rejects_remote_hosts() {
        assert!(super::is_loopback_url("http://127.0.0.1:11434/api/tags"));
        assert!(super::is_loopback_url("http://localhost:11434/api/tags"));
        assert!(super::is_loopback_url("http://[::1]:11434/api/tags"));
        assert!(!super::is_loopback_url("https://ollama.com/api/tags"));
        assert!(!super::is_loopback_url("https://api.openai.com/v1/models"));
        assert!(!super::is_loopback_url("not a url"));
    }

    #[tokio::test]
    async fn list_ollama_models_bypasses_proxy_for_loopback_endpoints() {
        let payload = br#"{"models":[{"name":"gemma4:e4b"},{"name":"qwen2.5-coder:7b"}]}"#.to_vec();
        let (base, req_rx) = spawn_mock_sse_server("200 OK", vec![payload]).await;

        let raw = super::list_ollama_models(&base, "")
            .await
            .expect("loopback Ollama /api/tags must succeed via .no_proxy() client");
        let models: Vec<String> = serde_json::from_str(&raw).expect("JSON array");
        assert_eq!(models, vec!["gemma4:e4b", "qwen2.5-coder:7b"]);

        let req = req_rx.await.unwrap();
        assert!(req.contains("GET /api/tags "));
    }
}
