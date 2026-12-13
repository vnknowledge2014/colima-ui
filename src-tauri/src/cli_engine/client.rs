//! HTTP + UDS + GraphProtocol client for `cui` CLI -> ColimaUI Desktop communication.
//!
//! Connects via local Unix domain socket (`~/.colima-ui/gap/hub.sock`) when active (`GAP v1.3.0`),
//! or probes `~/.colima-ui/api_port` (`11420..=11429`) over HTTP with `POST /graphql` and `/graphql/stream`.
//!
//! Every `reqwest::Client` explicitly calls `.no_proxy()` so proxy environment variables
//! never hijack localhost loopback calls.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::gap::{GapExecuteRequest, global_gateway};

/// Port range used by `api_server::start_api_server`.
pub const PORT_RANGE: std::ops::RangeInclusive<u16> = 11420..=11429;

/// Result of calling the Desktop GraphQL endpoint.
#[derive(Debug, Clone)]
pub enum HttpOutcome {
    /// Successful GraphQL or JSON response payload.
    Ok(Value),
    /// Server responded, but returned a GraphQL or application error.
    ApiErr(String),
    /// Server unreachable, auth mismatch (`401`/`403`), or unexpected transport failure —
    /// safe to fall back to in-process execution.
    Unavailable(String),
}

/// Snapshot of `~/.colima-ui/{api_port,api_token}` used by `cui doctor`.
#[derive(Debug, Clone, Serialize)]
pub struct CredentialsInspection {
    pub data_dir: PathBuf,
    pub port_file_present: bool,
    pub recorded_port: Option<u16>,
    pub token_file_present: bool,
    pub token_non_empty: bool,
    pub token_permissions_0600: bool,
}

#[derive(Debug, Clone)]
pub struct DesktopClient {
    client: Client,
    pub base_url: String,
    pub port: u16,
    token: String,
    pub ipc_socket_path: Option<PathBuf>,
}

pub fn parse_recorded_port(raw: &str) -> Option<u16> {
    let trimmed = raw.trim();
    let port: u16 = trimmed.parse().ok()?;
    if PORT_RANGE.contains(&port) {
        Some(port)
    } else {
        None
    }
}

/// Inspect `~/.colima-ui/api_port` and `~/.colima-ui/api_token` without printing secrets.
pub fn inspect_credentials() -> CredentialsInspection {
    let data_dir = crate::path_util::app_data_dir();
    let port_path = data_dir.join("api_port");
    let token_path = data_dir.join("api_token");

    let recorded_port = fs::read_to_string(&port_path)
        .ok()
        .and_then(|s| parse_recorded_port(&s));

    let token_raw = fs::read_to_string(&token_path).ok();
    let token_non_empty = token_raw
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());

    #[cfg(unix)]
    let token_permissions_0600 = {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(&token_path)
            .ok()
            .is_some_and(|m| (m.permissions().mode() & 0o777) == 0o600)
    };
    #[cfg(not(unix))]
    let token_permissions_0600 = token_path.exists();

    CredentialsInspection {
        data_dir,
        port_file_present: port_path.exists(),
        recorded_port,
        token_file_present: token_path.exists(),
        token_non_empty,
        token_permissions_0600,
    }
}

async fn probe_health(client: &Client, port: u16) -> bool {
    let url = format!("http://127.0.0.1:{port}/api/health");
    client
        .get(url)
        .timeout(Duration::from_millis(250))
        .send()
        .await
        .is_ok_and(|resp| resp.status().is_success())
}

fn loopback_http_client_from_builder(builder: reqwest::ClientBuilder) -> Client {
    builder
        .no_proxy()
        .build()
        .unwrap_or_else(|_| Client::new())
}

fn loopback_http_client() -> Client {
    loopback_http_client_from_builder(Client::builder())
}

/// Probe active ColimaUI port (even if `api_token` is missing, useful for `doctor`).
pub async fn probe_active_port() -> Option<u16> {
    let client = loopback_http_client();
    let recorded = fs::read_to_string(crate::path_util::app_data_dir().join("api_port"))
        .ok()
        .and_then(|raw| parse_recorded_port(&raw));

    if let Some(port) = recorded {
        if probe_health(&client, port).await {
            return Some(port);
        }
    }

    for port in PORT_RANGE {
        if recorded == Some(port) {
            continue;
        }
        if probe_health(&client, port).await {
            return Some(port);
        }
    }
    None
}

impl DesktopClient {
    /// Discover a live ColimaUI Desktop HTTP/UDS gateway and load `~/.colima-ui/api_token`.
    pub async fn discover() -> Option<Self> {
        let data_dir = crate::path_util::app_data_dir();
        let token_opt = fs::read_to_string(data_dir.join("api_token"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        #[cfg(unix)]
        let ipc_socket_path = {
            let sock = data_dir.join("gap").join("hub.sock");
            if sock.exists() {
                Some(sock)
            } else {
                None
            }
        };
        #[cfg(not(unix))]
        let ipc_socket_path: Option<PathBuf> = None;

        let client = loopback_http_client();
        let recorded = fs::read_to_string(data_dir.join("api_port"))
            .ok()
            .and_then(|raw| parse_recorded_port(&raw));

        if let Some(ref token) = token_opt {
            if let Some(port) = recorded {
                if probe_health(&client, port).await {
                    return Some(Self {
                        client,
                        base_url: format!("http://127.0.0.1:{port}"),
                        port,
                        token: token.clone(),
                        ipc_socket_path,
                    });
                }
            }

            for port in PORT_RANGE {
                if recorded == Some(port) {
                    continue;
                }
                if probe_health(&client, port).await {
                    return Some(Self {
                        client,
                        base_url: format!("http://127.0.0.1:{port}"),
                        port,
                        token: token.clone(),
                        ipc_socket_path,
                    });
                }
            }
        }

        #[cfg(unix)]
        if let Some(ref sock) = ipc_socket_path {
            if tokio::time::timeout(
                Duration::from_millis(250),
                gap_server::local_ipc::LocalIpcClient::connect_unix(sock),
            )
            .await
            .is_ok_and(|res| res.is_ok())
            {
                let port = recorded.unwrap_or(11420);
                return Some(Self {
                    client,
                    base_url: format!("http://127.0.0.1:{port}"),
                    port,
                    token: token_opt.unwrap_or_default(),
                    ipc_socket_path,
                });
            }
        }

        None
    }

    #[cfg(unix)]
    async fn graphql_via_uds(
        &self,
        socket_path: &std::path::Path,
        query: &str,
        variables: Option<&Value>,
        extensions: Option<&Value>,
        timeout: Duration,
    ) -> HttpOutcome {
        let mut frame = serde_json::Map::new();
        frame.insert("query".to_owned(), Value::String(query.to_owned()));
        if let Some(v) = variables {
            if !v.is_null() {
                frame.insert("variables".to_owned(), v.clone());
            }
        }
        if let Some(ext) = extensions {
            if !ext.is_null() {
                frame.insert("extensions".to_owned(), ext.clone());
            }
        }
        if !self.token.is_empty() {
            frame.insert(
                "authorization".to_owned(),
                Value::String(format!("Bearer {}", self.token)),
            );
        }

        let json_line = match serde_json::to_string(&Value::Object(frame)) {
            Ok(line) => line,
            Err(err) => return HttpOutcome::ApiErr(format!("Invalid GraphQL payload: {err}")),
        };

        let fut = async {
            let mut ipc = gap_server::local_ipc::LocalIpcClient::connect_unix(socket_path)
                .await
                .map_err(|e| format!("UDS connect failed: {e}"))?;
            let resp = ipc
                .execute_raw_json(&json_line)
                .await
                .map_err(|e| format!("UDS execute failed: {e}"))?;
            serde_json::to_value(resp).map_err(|e| format!("UDS decode failed: {e}"))
        };

        match tokio::time::timeout(timeout, fut).await {
            Ok(Ok(val)) => HttpOutcome::Ok(val),
            Ok(Err(msg)) => HttpOutcome::Unavailable(msg),
            Err(_) => HttpOutcome::Unavailable("UDS GraphQL request timed out".to_owned()),
        }
    }

    /// Executes an arbitrary GraphQL document via local UDS IPC (when active) or `POST /graphql`,
    /// returning the raw JSON envelope (`{ data, errors, extensions }`).
    pub async fn graphql(
        &self,
        query: &str,
        variables: Option<Value>,
        extensions: Option<Value>,
        timeout: Duration,
    ) -> HttpOutcome {
        #[cfg(unix)]
        if let Some(ref sock) = self.ipc_socket_path {
            match self
                .graphql_via_uds(sock, query, variables.as_ref(), extensions.as_ref(), timeout)
                .await
            {
                HttpOutcome::Unavailable(_) => {}
                other => return other,
            }
        }

        if self.token.is_empty() {
            return HttpOutcome::Unavailable("Missing API token".to_owned());
        }
        let mut body = serde_json::Map::new();
        body.insert("query".to_owned(), Value::String(query.to_owned()));
        if let Some(v) = variables {
            if !v.is_null() {
                body.insert("variables".to_owned(), v);
            }
        }
        if let Some(ext) = extensions {
            if !ext.is_null() {
                body.insert("extensions".to_owned(), ext);
            }
        }

        let url = format!("{}/graphql", self.base_url);
        let resp = match self
            .client
            .post(url)
            .header("Authorization", format!("Bearer {}", self.token))
            .json(&Value::Object(body))
            .timeout(timeout)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => return HttpOutcome::Unavailable(format!("Connection failed: {e}")),
        };

        let status = resp.status();
        if matches!(
            status,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ) {
            return HttpOutcome::Unavailable(format!("HTTP {status}"));
        }

        let text = match resp.text().await {
            Ok(t) => t,
            Err(e) => return HttpOutcome::Unavailable(format!("Failed reading body: {e}")),
        };

        if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
            if status.is_success() || parsed.get("errors").is_some() {
                return HttpOutcome::Ok(parsed);
            }
            return HttpOutcome::ApiErr(extract_error_string(&parsed, &text));
        }

        HttpOutcome::ApiErr(format!("HTTP {status}: {text}"))
    }

    /// Executes one standard `{ <field>(input: $input) { ok data } }` branch operation
    /// against `POST /graphql` and unwraps `data.<field>.data`.
    pub async fn graphql_op(
        &self,
        kind: &str,
        field: &str,
        input: Option<Value>,
        timeout: Duration,
    ) -> HttpOutcome {
        let doc = format!("{kind}($input: JSON) {{ {field}(input: $input) {{ ok data }} }}");
        let vars = json!({ "input": input.unwrap_or_else(|| json!({})) });
        match self.graphql(&doc, Some(vars), None, timeout).await {
            HttpOutcome::Ok(envelope) => unwrap_graphql_op_envelope(&envelope, field),
            other => other,
        }
    }

    /// Probes canonical GAP HTTP endpoints for `cui doctor`.
    pub async fn probe_gap_endpoints(&self) -> Value {
        let graphql_ok = matches!(
            self.graphql("{ __metaGraph { generation } }", None, None, Duration::from_secs(2))
                .await,
            HttpOutcome::Ok(v) if v.get("data").is_some()
        );
        let agent_card_ok = self
            .client
            .get(format!("{}/.well-known/agent-card.json", self.base_url))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        let jwks_ok = self
            .client
            .get(format!("{}/.well-known/gap-jwks.json", self.base_url))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        let mcp_ok = self
            .client
            .post(format!("{}/mcp", self.base_url))
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());

        json!({
            "graphql": graphql_ok,
            "agentCard": agent_card_ok,
            "jwks": jwks_ok,
            "mcp": mcp_ok,
        })
    }

    /// Streams GraphQL subscriptions over `POST /graphql/stream` (`graphql-sse`).
    pub async fn stream_graphql_sse<F>(
        &self,
        topics: Option<&str>,
        filter: Option<&str>,
        limit: Option<usize>,
        timeout: Option<Duration>,
        mut on_event: F,
    ) -> Result<Vec<Value>, String>
    where
        F: FnMut(&Value),
    {
        let raw_topics: Vec<String> = topics
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();

        let (sub_field, default_topics): (&str, Vec<String>) = if raw_topics.iter().any(|t| {
            let l = t.to_ascii_lowercase();
            l.contains("instance") || l.contains("colima")
        }) {
            (
                "instanceEvents",
                vec![
                    "instance-state-updated".to_owned(),
                    "colima-not-detected".to_owned(),
                ],
            )
        } else if raw_topics.iter().any(|t| {
            let l = t.to_ascii_lowercase();
            l.contains("metric") || l.contains("alert") || l.contains("heal")
        }) {
            (
                "metricsAndAlerts",
                vec![
                    "metrics-updated".to_owned(),
                    "alert-fired".to_owned(),
                    "self-heal-action".to_owned(),
                ],
            )
        } else if raw_topics.iter().any(|t| {
            let l = t.to_ascii_lowercase();
            l.contains("security") || l.contains("falco") || l.contains("detonation")
        }) {
            (
                "securityEvents",
                vec![
                    "security-scan-progress".to_owned(),
                    "security-scan-complete".to_owned(),
                    "falco-alert".to_owned(),
                ],
            )
        } else if raw_topics.iter().any(|t| {
            let l = t.to_ascii_lowercase();
            l.contains("ui") || l.contains("chat")
        }) {
            (
                "uiEvents",
                vec![
                    "ui-navigate".to_owned(),
                    "agent-external-chat-turn".to_owned(),
                ],
            )
        } else {
            (
                "dockerEvents",
                vec![
                    "docker-state-updated".to_owned(),
                    "docker-connection-lost".to_owned(),
                    "docker-reconnected".to_owned(),
                ],
            )
        };

        let selected_topics = if raw_topics.is_empty() {
            default_topics
        } else {
            raw_topics
        };

        let query = format!(
            "subscription($topics: [String!]) {{ {sub_field}(topics: $topics) {{ topic data }} }}"
        );

        let url = format!("{}/graphql/stream", self.base_url);
        let mut req = self
            .client
            .post(url)
            .header("Accept", "text/event-stream")
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {}", self.token))
            .json(&json!({
                "query": query,
                "variables": { "topics": selected_topics },
            }));

        if let Some(t) = timeout {
            req = req.timeout(t);
        }

        let mut resp = req
            .send()
            .await
            .map_err(|e| format!("Failed to connect to /graphql/stream: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("/graphql/stream returned HTTP {}", resp.status()));
        }

        let filter_lower = filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);

        let mut collected = Vec::new();
        let mut line_buf = String::new();
        let mut pending_bytes: Vec<u8> = Vec::new();
        let mut current_event = String::from("next");
        let mut current_data_lines: Vec<String> = Vec::new();

        loop {
            if limit.is_some_and(|max| collected.len() >= max) {
                break;
            }

            let next_chunk = if let Some(wait) = timeout {
                match tokio::time::timeout(wait, resp.chunk()).await {
                    Ok(res) => res.map_err(|e| format!("SSE stream read error: {e}"))?,
                    Err(_) => break,
                }
            } else {
                resp.chunk()
                    .await
                    .map_err(|e| format!("SSE stream read error: {e}"))?
            };

            let Some(chunk) = next_chunk else {
                break;
            };

            pending_bytes.extend_from_slice(&chunk);
            let valid_up_to = match std::str::from_utf8(&pending_bytes) {
                Ok(valid) => {
                    line_buf.push_str(valid);
                    pending_bytes.len()
                }
                Err(err) => {
                    let valid_len = err.valid_up_to();
                    if valid_len > 0 {
                        if let Ok(valid) = std::str::from_utf8(&pending_bytes[..valid_len]) {
                            line_buf.push_str(valid);
                        }
                    }
                    valid_len
                }
            };
            if valid_up_to > 0 {
                pending_bytes.drain(..valid_up_to);
            }

            while let Some(newline_pos) = line_buf.find('\n') {
                let raw_line = line_buf[..newline_pos].trim_end_matches('\r').to_string();
                line_buf.drain(..=newline_pos);

                if raw_line.is_empty() {
                    if !current_data_lines.is_empty() {
                        let data_joined = current_data_lines.join("\n");
                        let parsed = serde_json::from_str::<Value>(&data_joined)
                            .unwrap_or_else(|_| Value::String(data_joined.clone()));

                        let inner = parsed
                            .pointer(&format!("/payload/data/{sub_field}"))
                            .or_else(|| parsed.pointer(&format!("/data/{sub_field}")))
                            .cloned()
                            .unwrap_or_else(|| parsed.clone());

                        let topic_name = inner
                            .get("topic")
                            .and_then(Value::as_str)
                            .unwrap_or(&current_event)
                            .to_owned();
                        let event_payload = inner.get("data").cloned().unwrap_or(inner);

                        let envelope = json!({
                            "event": topic_name,
                            "data": event_payload,
                        });

                        let matches_filter = match &filter_lower {
                            Some(needle) => {
                                current_event.to_ascii_lowercase().contains(needle)
                                    || topic_name.to_ascii_lowercase().contains(needle)
                                    || data_joined.to_ascii_lowercase().contains(needle)
                            }
                            None => true,
                        };

                        if matches_filter && current_event != "complete" {
                            on_event(&envelope);
                            collected.push(envelope);
                        }

                        current_event = String::from("next");
                        current_data_lines.clear();

                        if limit.is_some_and(|max| collected.len() >= max) {
                            return Ok(collected);
                        }
                    }
                    continue;
                }

                if raw_line.starts_with(':') {
                    continue;
                }

                if let Some(ev) = raw_line.strip_prefix("event:") {
                    current_event = ev.trim().to_string();
                } else if let Some(data) = raw_line.strip_prefix("data:") {
                    current_data_lines.push(data.trim_start().to_string());
                }
            }
        }

        Ok(collected)
    }
}

fn unwrap_graphql_op_envelope(envelope: &Value, field: &str) -> HttpOutcome {
    if let Some(errs) = envelope.get("errors").and_then(Value::as_array) {
        if !errs.is_empty() {
            let joined: Vec<String> = errs
                .iter()
                .map(|e| {
                    e.get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("GraphQL error")
                        .to_owned()
                })
                .collect();
            return HttpOutcome::ApiErr(joined.join("; "));
        }
    }

    if let Some(op_node) = envelope.get("data").and_then(|d| d.get(field)) {
        if op_node.get("ok").and_then(Value::as_bool) == Some(false) {
            return HttpOutcome::ApiErr(extract_error_string(op_node, "Operation returned ok=false"));
        }
        if let Some(data) = op_node.get("data") {
            return HttpOutcome::Ok(data.clone());
        }
        return HttpOutcome::Ok(op_node.clone());
    }

    if let Some(data) = envelope.get("data") {
        return HttpOutcome::Ok(data.clone());
    }

    HttpOutcome::ApiErr(format!("Missing GraphQL data for `{field}`: {envelope}"))
}

/// Executes a standard `{ <field>(input: $input) { ok data } }` operation against the live
/// Desktop `/graphql` server or, when offline, the embedded `ColimaGapGateway` in-process.
pub async fn gap_call(
    client: Option<&DesktopClient>,
    kind: &str,
    field: &str,
    input: Value,
    timeout: Duration,
) -> Result<Value, String> {
    if let Some(c) = client {
        match c.graphql_op(kind, field, Some(input.clone()), timeout).await {
            HttpOutcome::Ok(v) => return Ok(v),
            HttpOutcome::ApiErr(e) => return Err(e),
            HttpOutcome::Unavailable(_) => {}
        }
    }

    super::ensure_kb_init();
    let gw = global_gateway().await?;
    let mut vars = serde_json::Map::new();
    vars.insert("input".to_owned(), input);
    let doc = format!("{kind}($input: JSON) {{ {field}(input: $input) {{ ok data }} }}");
    let resp = gw
        .execute_local(GapExecuteRequest {
            query: doc,
            variables: vars,
            ..GapExecuteRequest::default()
        })
        .await;

    let val = serde_json::to_value(&resp).map_err(|e| e.to_string())?;
    match unwrap_graphql_op_envelope(&val, field) {
        HttpOutcome::Ok(v) => Ok(v),
        HttpOutcome::ApiErr(e) | HttpOutcome::Unavailable(e) => Err(e),
    }
}

/// Converts a typed return value cleanly when calling `gap_call` expecting `T`.
pub async fn gap_call_typed<T: for<'de> Deserialize<'de>>(
    client: Option<&DesktopClient>,
    kind: &str,
    field: &str,
    input: Value,
    timeout: Duration,
) -> Result<T, String> {
    let val = gap_call(client, kind, field, input, timeout).await?;
    serde_json::from_value(val).map_err(|e| format!("Failed decoding `{field}` payload: {e}"))
}

/// Executes an arbitrary GraphQL document over live HTTP `/graphql` or offline embedded gateway,
/// returning the raw `{ data, errors, extensions }` JSON value.
pub async fn gap_raw(
    client: Option<&DesktopClient>,
    query: &str,
    variables: Option<Value>,
    include_receipt: bool,
    dry_run: bool,
    timeout: Duration,
) -> Result<Value, String> {
    let mut gap_ext = serde_json::Map::new();
    if dry_run {
        gap_ext.insert("dryRun".to_owned(), Value::Bool(true));
    }
    if include_receipt {
        gap_ext.insert(
            "requires".to_owned(),
            Value::Array(vec![Value::String("executionReceipt".to_owned())]),
        );
    }
    let extensions = if gap_ext.is_empty() {
        None
    } else {
        Some(json!({ "gap": gap_ext }))
    };

    if let Some(c) = client {
        match c
            .graphql(query, variables.clone(), extensions.clone(), timeout)
            .await
        {
            HttpOutcome::Ok(v) => return Ok(v),
            HttpOutcome::ApiErr(e) => return Err(e),
            HttpOutcome::Unavailable(_) => {}
        }
    }

    super::ensure_kb_init();
    let gw = global_gateway().await?;
    let var_map = variables
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let resp = gw
        .execute_local(GapExecuteRequest {
            query: query.to_owned(),
            variables: var_map,
            include_receipt,
            dry_run,
            extensions,
            ..GapExecuteRequest::default()
        })
        .await;
    serde_json::to_value(resp).map_err(|e| e.to_string())
}

fn extract_error_string(err_val: &Value, fallback: &str) -> String {
    err_val
        .as_str()
        .map(str::to_string)
        .or_else(|| {
            err_val
                .get("detail")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .or_else(|| {
            err_val
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            if err_val.is_null() {
                fallback.to_string()
            } else {
                err_val.to_string()
            }
        })
}

pub fn unwrap_response_json(status: StatusCode, text: &str) -> HttpOutcome {
    if let Ok(parsed) = serde_json::from_str::<Value>(text) {
        if let Some(success) = parsed.get("success").and_then(Value::as_bool) {
            if success {
                if let Some(reply) = parsed.get("reply").and_then(Value::as_str) {
                    return HttpOutcome::Ok(json!({
                        "reply": reply,
                        "raw": parsed,
                    }));
                }
                return HttpOutcome::Ok(parsed.get("data").cloned().unwrap_or(Value::Null));
            }
            let msg = parsed
                .get("error")
                .map_or_else(|| text.to_string(), |v| extract_error_string(v, text));
            return HttpOutcome::ApiErr(msg);
        }
        if status.is_success() {
            return HttpOutcome::Ok(parsed);
        }
        return HttpOutcome::ApiErr(text.to_string());
    }

    if status.is_success() {
        HttpOutcome::Ok(Value::String(text.to_string()))
    } else {
        HttpOutcome::ApiErr(format!("HTTP {status}: {text}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn loopback_http_client_connects_directly_without_proxy() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback listener");
        let addr = listener.local_addr().expect("local addr");

        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf).await;
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        )
                        .await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let url = format!("http://127.0.0.1:{}/api/health", addr.port());

        let direct_resp = loopback_http_client()
            .get(&url)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .expect("loopback_http_client must reach local listener directly");
        assert_eq!(direct_resp.status(), StatusCode::OK);
        assert_eq!(direct_resp.text().await.expect("body"), "ok");

        let unreachable_proxy =
            reqwest::Proxy::all("http://127.0.0.1:1").expect("valid proxy definition");
        let no_proxy_resp = loopback_http_client_from_builder(Client::builder().proxy(unreachable_proxy))
            .get(&url)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .expect("no_proxy client must bypass proxy for loopback");
        assert_eq!(no_proxy_resp.status(), StatusCode::OK);
        assert_eq!(no_proxy_resp.text().await.expect("body"), "ok");

        server.abort();
    }
}
