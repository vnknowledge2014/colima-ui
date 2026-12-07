//! Native Model Context Protocol (MCP) Server over `stdin` / `stdout`.
//!
//! Speaks JSON-RPC 2.0 supporting both newline-delimited JSON (MCP 2024-11-05+ stdio)
//! and `Content-Length:` header framing so every MCP client works out of the box.
//! Never writes diagnostic logs to `stdout`; all non-protocol diagnostics go to `stderr`.

use std::fs;
use std::io;
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};

use crate::cli_engine::args::DEFAULT_A2A_SESSION_ID;
use crate::cli_engine::handlers_infra::{
    config_changes_to_json, parse_inline_yaml_to_config_changes, resolve_compose_file_path,
};
use crate::cli_engine::handlers_ops::{fresh_scan_id, parse_sbom_format, run_sbom_export};
use crate::commands::{
    agent_loop::{self, HeadlessChatRequest},
    ai_chat, colima, colima_config, compose, compose_autofix, compose_autofix_apply,
    compose_diagnose, compose_intel, container_diagnose, container_fs, containers,
    engine_migration, file_watch_bridge, image_needs, k8s_cluster, knowledge_bank, kubernetes,
    lima, local_domains, networks, resolution, security_catalog, security_history,
    security_rules, security_scan, share_tunnel, volumes,
};
use crate::tls_roots;

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
];
const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;
const PORT_RANGE: std::ops::RangeInclusive<u16> = 11420..=11429;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramingStyle {
    JsonLines,
    ContentLength,
}

#[derive(Debug, Clone)]
struct DesktopApiTarget {
    client: Client,
    base_url: String,
    token: String,
}

enum ProxyOutcome {
    Unavailable,
    Completed { text: String, is_error: bool },
}

/// Entrypoint invoked by `cui mcp` and `colimaui mcp`.
pub async fn run_stdio_server() -> Result<(), String> {
    crate::cli_engine::init_process_env();

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    serve_mcp_stream(stdin, stdout)
        .await
        .map_err(|e| format!("MCP stdio transport error: {e}"))
}

/// Entrypoint invoked by `cui mcp --gap` and `colimaui mcp --gap`.
pub async fn run_stdio_server_gap() -> Result<(), String> {
    crate::cli_engine::init_process_env();

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    serve_gap_mcp_stream(stdin, stdout)
        .await
        .map_err(|e| format!("GAP MCP stdio transport error: {e}"))
}

/// Serve GraphProtocol (`GAP v1.2.4`) MCP requests over `reader` and write JSON-RPC responses to `writer`.
pub async fn serve_gap_mcp_stream<R, W>(reader: R, mut writer: W) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf_reader = BufReader::new(reader);
    while let Some((raw_payload, style)) = read_mcp_frame(&mut buf_reader).await? {
        let req_val = match serde_json::from_str::<Value>(raw_payload.trim()) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32700,
                        "message": format!("Invalid JSON-RPC payload: {e}"),
                    }
                });
                write_mcp_frame(&mut writer, &err_resp, style).await?;
                continue;
            }
        };
        if let Some(response) = crate::gap::mcp_facade::handle_mcp_jsonrpc(req_val).await {
            write_mcp_frame(&mut writer, &response, style).await?;
        }
    }
    Ok(())
}

/// Serve MCP requests from `reader` and write JSON-RPC responses to `writer`.
pub async fn serve_mcp_stream<R, W>(reader: R, mut writer: W) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf_reader = BufReader::new(reader);
    while let Some((raw_payload, style)) = read_mcp_frame(&mut buf_reader).await? {
        if let Some(response) = handle_raw_jsonrpc(&raw_payload).await {
            write_mcp_frame(&mut writer, &response, style).await?;
        }
    }
    Ok(())
}

/// Read a single MCP message frame, auto-detecting JSON-lines vs `Content-Length` headers.
pub async fn read_mcp_frame<R>(reader: &mut R) -> io::Result<Option<(String, FramingStyle)>>
where
    R: AsyncBufRead + Unpin,
{
    let mut line = String::new();
    loop {
        line.clear();
        let bytes_read = reader.read_line(&mut line).await?;
        if bytes_read == 0 {
            return Ok(None);
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            return Ok(Some((trimmed.to_string(), FramingStyle::JsonLines)));
        }

        if let Some(first_len) = parse_content_length_header(trimmed) {
            let content_length = consume_remaining_headers(reader, Some(first_len)).await?;
            let body = read_exact_utf8(reader, content_length).await?;
            return Ok(Some((body, FramingStyle::ContentLength)));
        }

        // Handle optional other HTTP-like headers preceding `Content-Length:` (e.g. `Content-Type:`).
        if trimmed.contains(':') && !trimmed.starts_with('"') {
            let content_length = consume_remaining_headers(reader, None).await?;
            let body = read_exact_utf8(reader, content_length).await?;
            return Ok(Some((body, FramingStyle::ContentLength)));
        }

        // Unrecognized raw line: hand off to JSON-RPC parser so it emits -32700 Parse error.
        return Ok(Some((trimmed.to_string(), FramingStyle::JsonLines)));
    }
}

fn parse_content_length_header(line: &str) -> Option<usize> {
    let (name, value) = line.split_once(':')?;
    if !name.trim().eq_ignore_ascii_case("content-length") {
        return None;
    }
    value.trim().parse::<usize>().ok()
}

async fn consume_remaining_headers<R>(
    reader: &mut R,
    mut content_length: Option<usize>,
) -> io::Result<usize>
where
    R: AsyncBufRead + Unpin,
{
    let mut header_line = String::new();
    loop {
        header_line.clear();
        let n = reader.read_line(&mut header_line).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "EOF while reading MCP headers",
            ));
        }
        let trimmed = header_line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(parsed) = parse_content_length_header(trimmed) {
            content_length = Some(parsed);
        }
    }

    let len = content_length.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Missing Content-Length header in framed MCP message",
        )
    })?;

    if len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("MCP frame exceeds maximum allowed size ({len} bytes)"),
        ));
    }

    Ok(len)
}

async fn read_exact_utf8<R>(reader: &mut R, len: usize) -> io::Result<String>
where
    R: AsyncRead + Unpin,
{
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Write a single JSON-RPC response frame matching the client's framing style.
pub async fn write_mcp_frame<W>(
    writer: &mut W,
    payload: &Value,
    style: FramingStyle,
) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    let encoded = serde_json::to_string(payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    match style {
        FramingStyle::JsonLines => {
            writer.write_all(encoded.as_bytes()).await?;
            writer.write_all(b"\n").await?;
        }
        FramingStyle::ContentLength => {
            let header = format!("Content-Length: {}\r\n\r\n", encoded.len());
            writer.write_all(header.as_bytes()).await?;
            writer.write_all(encoded.as_bytes()).await?;
        }
    }
    writer.flush().await
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        }
    })
}

/// Parse and handle a raw JSON-RPC 2.0 string. Returns `None` for notifications.
pub async fn handle_raw_jsonrpc(raw: &str) -> Option<Value> {
    match serde_json::from_str::<Value>(raw) {
        Ok(val) => handle_jsonrpc_value(val).await,
        Err(err) => Some(jsonrpc_error(
            Value::Null,
            -32700,
            format!("Parse error: {err}"),
        )),
    }
}

/// Handle a parsed JSON-RPC 2.0 message value. Returns `None` for notifications.
pub async fn handle_jsonrpc_value(msg: Value) -> Option<Value> {
    let Value::Object(map) = msg else {
        return Some(jsonrpc_error(
            Value::Null,
            -32600,
            "Invalid Request: expected JSON object",
        ));
    };

    let has_id = map.contains_key("id");
    let id = map.get("id").cloned().unwrap_or(Value::Null);
    let method = map.get("method").and_then(Value::as_str).unwrap_or("");

    // Notifications (no `id` field or `notifications/*` method) MUST NOT produce a response frame.
    if !has_id || method.starts_with("notifications/") {
        return None;
    }

    if method.is_empty() {
        return Some(jsonrpc_error(
            id,
            -32600,
            "Invalid Request: missing 'method'",
        ));
    }

    let params = map.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "initialize" => Some(jsonrpc_ok(id, handle_initialize(&params))),
        "ping" => Some(jsonrpc_ok(id, json!({}))),
        "tools/list" => Some(jsonrpc_ok(id, json!({ "tools": mcp_tool_definitions() }))),
        "tools/call" => {
            let Some(tool_name) = params
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Some(jsonrpc_error(
                    id,
                    -32602,
                    "Invalid params: 'name' is required for tools/call",
                ));
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let (text, is_error) = execute_mcp_tool(tool_name, &arguments).await;
            Some(jsonrpc_ok(
                id,
                json!({
                    "content": [
                        {
                            "type": "text",
                            "text": text
                        }
                    ],
                    "isError": is_error
                }),
            ))
        }
        _ => Some(jsonrpc_error(
            id,
            -32601,
            format!("Method not found: {method}"),
        )),
    }
}

fn handle_initialize(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    let protocol_version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
        requested
    } else {
        DEFAULT_PROTOCOL_VERSION
    };

    json!({
        "protocolVersion": protocol_version,
        "capabilities": {
            "tools": {
                "listChanged": false
            }
        },
        "serverInfo": {
            "name": "colima-ui",
            "version": env!("CARGO_PKG_VERSION")
        }
    })
}

/// Return all 22 strongly-typed MCP tool definitions.
pub fn mcp_tool_definitions() -> Vec<Value> {
    vec![
        // 1
        json!({
            "name": "colima_list_instances",
            "description": "List all Colima VM instances/profiles with status, architecture, CPU, memory, disk, runtime, and IP address.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        // 2
        json!({
            "name": "colima_instance_action",
            "description": "Start, stop, or restart a Colima VM instance while preserving existing colima.yaml settings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["start", "stop", "restart"],
                        "description": "Lifecycle action to perform on the Colima instance."
                    },
                    "profile": {
                        "type": "string",
                        "default": "default",
                        "description": "Colima profile name (defaults to 'default')."
                    }
                },
                "required": ["action"]
            }
        }),
        // 3
        json!({
            "name": "docker_list_containers",
            "description": "List containers across the active Docker or containerd runtime.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "all": {
                        "type": "boolean",
                        "default": true,
                        "description": "Include stopped containers when true (default: true)."
                    }
                },
                "required": []
            }
        }),
        // 4
        json!({
            "name": "docker_container_action",
            "description": "Execute a lifecycle action (start, stop, restart, pause, unpause, remove) on a container.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["start", "stop", "restart", "pause", "unpause", "remove"],
                        "description": "Action to run on the target container."
                    },
                    "container_id": {
                        "type": "string",
                        "description": "Container ID or container name."
                    }
                },
                "required": ["action", "container_id"]
            }
        }),
        // 5
        json!({
            "name": "docker_container_logs",
            "description": "Retrieve recent stdout/stderr log lines from a container.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "container_id": {
                        "type": "string",
                        "description": "Container ID or container name."
                    },
                    "tail": {
                        "type": "integer",
                        "default": 100,
                        "minimum": 1,
                        "description": "Number of recent log lines to fetch (default: 100)."
                    }
                },
                "required": ["container_id"]
            }
        }),
        // 6
        json!({
            "name": "docker_list_images",
            "description": "List local container images with repository, tag, ID, and size.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        // 7
        json!({
            "name": "docker_pull_image",
            "description": "Pull a container image from a registry.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "image": {
                        "type": "string",
                        "description": "Image reference to pull (e.g. 'nginx:alpine')."
                    }
                },
                "required": ["image"]
            }
        }),
        // 8
        json!({
            "name": "docker_list_volumes",
            "description": "List Docker or containerd volumes.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        // 9
        json!({
            "name": "docker_list_networks",
            "description": "List Docker or containerd networks.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        // 10
        json!({
            "name": "compose_list_projects",
            "description": "List Docker Compose projects and their current status.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        // 11
        json!({
            "name": "k8s_list_pods",
            "description": "List Kubernetes pods in a specific namespace or across all namespaces.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "namespace": {
                        "type": "string",
                        "description": "Optional Kubernetes namespace (defaults to all namespaces)."
                    }
                },
                "required": []
            }
        }),
        // 12
        json!({
            "name": "k8s_cluster_status",
            "description": "Inspect Kubernetes cluster health, node readiness, and cluster summary.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        // 13
        json!({
            "name": "environment_resolutions",
            "description": "Inspect host DevOps binary resolutions (Colima, Docker, Lima, kubectl, Helm) and environment duality diagnostics.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        // 14
        json!({
            "name": "system_diagnostics",
            "description": "Collect Colima VM and container daemon diagnostic logs for troubleshooting.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "profile": {
                        "type": "string",
                        "description": "Optional Colima profile name (defaults to 'default')."
                    }
                },
                "required": []
            }
        }),
        // 15
        json!({
            "name": "colima_ai_ask",
            "description": "Ask ColimaUI's headless AI DevOps agent to inspect or manage local container/VM infrastructure.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": {
                        "type": "string",
                        "description": "Natural-language question or DevOps instruction."
                    },
                    "allow_actions": {
                        "type": "boolean",
                        "default": false,
                        "description": "Allow the AI agent to run mutating actions when true (default: false)."
                    },
                    "session_id": {
                        "type": "string",
                        "default": DEFAULT_A2A_SESSION_ID,
                        "description": "Isolated conversation thread ID (defaults to 'colima-a2a-default-session')."
                    },
                    "mirror_ui": {
                        "type": "boolean",
                        "default": false,
                        "description": "Mirror this AI turn into the open ColimaUI Desktop chat panel when true (default: false)."
                    }
                },
                "required": ["prompt"]
            }
        }),
        // 16
        json!({
            "name": "security_scan_image",
            "description": "Run container image vulnerability scans, posture audits, CycloneDX SBOM exports, hardened image alternatives, or Falco runtime event queries.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["scan", "audit", "sbom", "alternatives", "falco_events"],
                        "description": "Security operation to execute."
                    },
                    "image": {
                        "type": "string",
                        "description": "Target container image reference (required for scan, audit, sbom, and alternatives)."
                    }
                },
                "required": ["action"]
            }
        }),
        // 17
        json!({
            "name": "compose_diagnose_autofix",
            "description": "Diagnose Docker Compose YAML anti-patterns, propose non-destructive autofix patches, or list recorded autofix history.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["diagnose", "propose", "history"],
                        "description": "Compose diagnostic or autofix operation."
                    },
                    "path": {
                        "type": "string",
                        "description": "Path to a compose file or project directory (required for diagnose and propose)."
                    }
                },
                "required": ["action"]
            }
        }),
        // 18
        json!({
            "name": "lima_manage",
            "description": "List standalone Lima VMs, inspect Lima host info, or start/stop a named Lima VM.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "info", "start", "stop"],
                        "description": "Lima VM action to perform."
                    },
                    "name": {
                        "type": "string",
                        "description": "Lima VM name (required for start and stop; optional filter for info)."
                    }
                },
                "required": ["action"]
            }
        }),
        // 19
        json!({
            "name": "colima_config",
            "description": "Inspect, preview diff, or apply changes to a Colima profile's colima.yaml configuration.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["get", "preview", "apply"],
                        "description": "Configuration operation to execute."
                    },
                    "profile": {
                        "type": "string",
                        "default": "default",
                        "description": "Colima profile name (defaults to 'default')."
                    },
                    "yaml": {
                        "type": "string",
                        "description": "YAML/JSON configuration snippet or '@path/to/file.yaml' (required for preview and apply)."
                    },
                    "restart": {
                        "type": "boolean",
                        "default": false,
                        "description": "Restart the Colima instance after applying changes when true (default: false)."
                    }
                },
                "required": ["action"]
            }
        }),
        // 20
        json!({
            "name": "kb_memories",
            "description": "Query Knowledge Bank error solutions or list, add, and delete persistent agent memories.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["query", "list", "add", "delete"],
                        "description": "Knowledge Bank / memory operation."
                    },
                    "text": {
                        "type": "string",
                        "description": "Error text to query or memory content to store (required for query and add)."
                    },
                    "category": {
                        "type": "string",
                        "default": "learned",
                        "description": "Memory category when adding an entry (default: 'learned')."
                    },
                    "id": {
                        "type": ["string", "integer"],
                        "description": "Memory entry ID to remove (required for delete)."
                    }
                },
                "required": ["action"]
            }
        }),
        // 21
        json!({
            "name": "chat_sessions",
            "description": "List AI chat sessions, read conversation message history, clear messages, or delete a session.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "history", "clear", "delete"],
                        "description": "Chat session management action."
                    },
                    "session_id": {
                        "type": "string",
                        "description": "Session ID (defaults to 'default' for history/clear; required for delete)."
                    },
                    "include_a2a": {
                        "type": "boolean",
                        "default": false,
                        "description": "Include automated A2A session ('colima-a2a-default-session') when listing sessions."
                    }
                },
                "required": ["action"]
            }
        }),
        // 22
        json!({
            "name": "ui_navigate",
            "description": "Navigate the open ColimaUI Desktop window to a specific page/section and optionally display a toast notification.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page": {
                        "type": "string",
                        "description": "Target UI page (e.g. 'containers', 'instances', 'images', 'compose', 'kubernetes', 'security', 'ai', 'settings')."
                    },
                    "section": {
                        "type": "string",
                        "description": "Optional sub-section or tab identifier on the target page."
                    },
                    "toast": {
                        "type": "string",
                        "description": "Optional toast banner message to display in ColimaUI Desktop."
                    }
                },
                "required": ["page"]
            }
        }),
        // 23
        json!({
            "name": "container_diagnose",
            "description": "Deterministically diagnose why a stopped/exited container failed (< 5ms offline) with quick-fix actions and redacted log evidence.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "container_id": {
                        "type": "string",
                        "description": "Container ID or name to diagnose."
                    }
                },
                "required": ["container_id"]
            }
        }),
        // 24
        json!({
            "name": "image_inspect_needs",
            "description": "Inspect a container image's entrypoint script and curated heuristics to predict required/recommended environment variables, exposed ports, and volumes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "image": {
                        "type": "string",
                        "description": "Container image reference (e.g. 'postgres:16', 'nginx:alpine')."
                    }
                },
                "required": ["image"]
            }
        }),
        // 25
        json!({
            "name": "local_domains_manage",
            "description": "Manage the *.colima.localhost reverse proxy, step_aside port-yield state, active container routes, and constrained NameConstraints local Root CA.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["status", "list", "start", "stop", "refresh", "ca_status", "ca_init"],
                        "description": "Local domains or constrained Root CA action."
                    },
                    "http_port": {
                        "type": "integer",
                        "description": "HTTP bind port when starting proxy (default: 8080)."
                    },
                    "https_port": {
                        "type": "integer",
                        "description": "HTTPS bind port when starting proxy with TLS (default: 8443)."
                    },
                    "tls_enabled": {
                        "type": "boolean",
                        "description": "Enable HTTPS listener using the local constrained Root CA."
                    }
                },
                "required": ["action"]
            }
        }),
        // 26
        json!({
            "name": "compose_stack_intel",
            "description": "Inspect a Docker Compose stack to resolve service roles (database, cache, queue, proxy, etc.), tech badges, and dependency edges.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_name": {
                        "type": "string",
                        "description": "Docker Compose project name."
                    },
                    "config_files": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Paths to compose YAML files."
                    }
                },
                "required": ["project_name"]
            }
        }),
        // 27
        json!({
            "name": "engine_migration",
            "description": "Detect external container engines (Docker Desktop, OrbStack, Podman, Rancher Desktop), inspect source images/volumes read-only, or preview/execute migration into Colima.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["detect", "inspect", "migrate"],
                        "description": "Migration action to perform."
                    },
                    "socket_path": {
                        "type": "string",
                        "description": "External engine Unix socket path (required for inspect)."
                    },
                    "source_engine": {
                        "type": "string",
                        "enum": ["docker_desktop", "orb_stack", "podman", "rancher_desktop"],
                        "description": "Source engine kind (required for migrate)."
                    },
                    "target_profile": {
                        "type": "string",
                        "default": "default",
                        "description": "Target Colima profile name (defaults to 'default')."
                    },
                    "selected_images": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Image references to stream into Colima."
                    },
                    "selected_volumes": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Volume names to copy read-only with preserved uid/gid."
                    },
                    "dry_run": {
                        "type": "boolean",
                        "default": true,
                        "description": "Preview planned migration steps without modifying Colima (defaults to true)."
                    }
                },
                "required": ["action"]
            }
        }),
        // 28
        json!({
            "name": "colima_share_port",
            "description": "Detect public share providers (cloudflared / tailscale funnel), list active tunnels with traffic counters, or start/stop a metered HTTPS share tunnel.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["providers", "list", "start", "stop"],
                        "description": "Share tunnel action to execute."
                    },
                    "provider": {
                        "type": "string",
                        "enum": ["cloudflared", "tailscaleFunnel"],
                        "default": "cloudflared",
                        "description": "Tunnel provider when starting a share tunnel."
                    },
                    "container_id": {
                        "type": "string",
                        "description": "Target container ID or name (required for start)."
                    },
                    "container_name": {
                        "type": "string",
                        "description": "Optional display label for the shared container."
                    },
                    "target_port": {
                        "type": "integer",
                        "description": "Localhost TCP port exposed by the container (required for start)."
                    },
                    "tunnel_id": {
                        "type": "string",
                        "description": "Active share tunnel ID (required for stop)."
                    }
                },
                "required": ["action"]
            }
        }),
        // 29
        json!({
            "name": "colima_watch_bridge",
            "description": "Detect container bind mounts and list, start, or stop debounced host-to-guest inotify file watch bridges.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["mounts", "list", "start", "stop"],
                        "description": "Watch bridge action to execute."
                    },
                    "container_id": {
                        "type": "string",
                        "description": "Container ID or name (required for mounts and start)."
                    },
                    "host_path": {
                        "type": "string",
                        "description": "Validated host bind-mount directory path (required for start)."
                    },
                    "guest_path": {
                        "type": "string",
                        "description": "Guest container mount directory path (required for start)."
                    },
                    "bridge_id": {
                        "type": "string",
                        "description": "Running watch bridge ID (required for stop)."
                    }
                },
                "required": ["action"]
            }
        }),
        // 30
        json!({
            "name": "colima_container_fs",
            "description": "Browse container directories, preview redacted text files read-only (256 KiB cap), open read-only host snapshots in Finder, or clean up cached views.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["ls", "cat", "open", "cleanup"],
                        "description": "Read-only container filesystem operation."
                    },
                    "container_id": {
                        "type": "string",
                        "description": "Container ID or name (required for ls, cat, and open)."
                    },
                    "path": {
                        "type": "string",
                        "default": "/",
                        "description": "Anchored container path (required for cat; defaults to '/' for ls and open)."
                    }
                },
                "required": ["action"]
            }
        }),
        // 31
        json!({
            "name": "colima_tls_trust_status",
            "description": "Inspect the merged TLS trust store counts (OS Keychain roots, Mozilla WebPKI roots, and SSL_CERT_FILE/REQUESTS_CA_BUNDLE custom CA certificates).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
    ]
}

// ============================================================
// Dual-Mode Tool Execution (Desktop HTTP Proxy -> Lib Fallback)
// ============================================================

fn parse_recorded_port(raw: &str) -> Option<u16> {
    raw.trim()
        .parse::<u16>()
        .ok()
        .filter(|port| PORT_RANGE.contains(port))
}

async fn probe_health(client: &Client, port: u16) -> bool {
    let url = format!("http://127.0.0.1:{port}/api/health");
    client
        .get(&url)
        .timeout(Duration::from_millis(250))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success())
}

async fn discover_desktop_api() -> Option<DesktopApiTarget> {
    let data_dir = crate::path_util::app_data_dir();
    let token = fs::read_to_string(data_dir.join("api_token"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;

    let client = Client::new();
    let recorded = fs::read_to_string(data_dir.join("api_port"))
        .ok()
        .and_then(|raw| parse_recorded_port(&raw));

    if let Some(port) = recorded {
        if probe_health(&client, port).await {
            return Some(DesktopApiTarget {
                client,
                base_url: format!("http://127.0.0.1:{port}"),
                token,
            });
        }
    }

    for port in PORT_RANGE {
        if recorded == Some(port) {
            continue;
        }
        if probe_health(&client, port).await {
            return Some(DesktopApiTarget {
                client,
                base_url: format!("http://127.0.0.1:{port}"),
                token,
            });
        }
    }

    None
}

fn unwrap_api_response_body(status: StatusCode, body_text: &str) -> ProxyOutcome {
    if matches!(
        status,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ) {
        return ProxyOutcome::Unavailable;
    }

    if let Ok(parsed) = serde_json::from_str::<Value>(body_text) {
        if let Some(success) = parsed.get("success").and_then(Value::as_bool) {
            if success {
                if let Some(reply) = parsed.get("reply").and_then(Value::as_str) {
                    return ProxyOutcome::Completed {
                        text: reply.to_string(),
                        is_error: false,
                    };
                }
                if let Some(data) = parsed.get("data") {
                    let rendered = match data {
                        Value::String(s) => s.clone(),
                        other => serde_json::to_string_pretty(other)
                            .unwrap_or_else(|_| other.to_string()),
                    };
                    return ProxyOutcome::Completed {
                        text: rendered,
                        is_error: false,
                    };
                }
            } else {
                let err_msg = parsed.get("error").map_or_else(
                    || body_text.to_string(),
                    |err_val| {
                        err_val
                            .as_str()
                            .map(str::to_string)
                            .or_else(|| {
                                err_val
                                    .get("detail")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                            })
                            .unwrap_or_else(|| err_val.to_string())
                    },
                );
                return ProxyOutcome::Completed {
                    text: err_msg,
                    is_error: true,
                };
            }
        }
    }

    ProxyOutcome::Completed {
        text: body_text.to_string(),
        is_error: !status.is_success(),
    }
}

async fn send_proxy_request(req: reqwest::RequestBuilder, timeout: Duration) -> ProxyOutcome {
    let Ok(resp) = req.timeout(timeout).send().await else {
        return ProxyOutcome::Unavailable;
    };
    let status = resp.status();
    let Ok(body_text) = resp.text().await else {
        return ProxyOutcome::Unavailable;
    };
    unwrap_api_response_body(status, &body_text)
}

fn build_colima_start_config(profile: &str) -> colima::StartConfig {
    let normalized_profile = if profile.trim().is_empty() {
        "default".to_string()
    } else {
        profile.trim().to_string()
    };
    let yaml_exists = crate::instance_reader::colima_home()
        .join(&normalized_profile)
        .join("colima.yaml")
        .exists();

    if yaml_exists {
        colima::StartConfig {
            profile: normalized_profile,
            runtime: String::new(),
            cpus: 0,
            memory: 0,
            disk: 0,
            vm_type: String::new(),
            kubernetes: false,
            kubernetes_version: String::new(),
            arch: String::new(),
            mount_type: String::new(),
            mounts: Vec::new(),
            dns: Vec::new(),
            network_address: false,
        }
    } else {
        colima::StartConfig {
            profile: normalized_profile,
            runtime: "docker".to_string(),
            cpus: 2,
            memory: 2,
            disk: 60,
            vm_type: String::new(),
            kubernetes: false,
            kubernetes_version: String::new(),
            arch: String::new(),
            mount_type: String::new(),
            mounts: Vec::new(),
            dns: Vec::new(),
            network_address: false,
        }
    }
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Missing or empty required parameter '{key}'"))
}

fn optional_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn optional_str_vec(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
}

fn required_id_string(args: &Value, key: &str) -> Result<String, String> {
    match args.get(key) {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.trim().to_string()),
        Some(Value::Number(n)) => Ok(n.to_string()),
        _ => Err(format!("Missing or empty required parameter '{key}'")),
    }
}

fn to_tool_tuple(res: Result<String, String>) -> (String, bool) {
    match res {
        Ok(text) => (text, false),
        Err(err) => (err, true),
    }
}

fn percent_encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut out, "%{byte:02X}");
            }
        }
    }
    out
}

fn build_query_url(base: &str, path: &str, params: &[(&str, &str)]) -> String {
    if params.is_empty() {
        return format!("{base}{path}");
    }
    let query_str: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode_component(k), percent_encode_component(v)))
        .collect();
    format!("{base}{path}?{}", query_str.join("&"))
}

async fn try_proxy_tool(target: &DesktopApiTarget, name: &str, args: &Value) -> ProxyOutcome {
    let auth = format!("Bearer {}", target.token);
    let base = &target.base_url;

    match name {
        "colima_list_instances" => {
            let req = target
                .client
                .get(format!("{base}/api/instances"))
                .header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(10)).await
        }
        "colima_instance_action" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            let profile = optional_str(args, "profile").unwrap_or("default");
            match action {
                "start" => {
                    let cfg = build_colima_start_config(profile);
                    let req = target
                        .client
                        .post(format!("{base}/api/instances/start"))
                        .header("Authorization", auth)
                        .json(&cfg);
                    send_proxy_request(req, Duration::from_secs(180)).await
                }
                "stop" => {
                    let url = build_query_url(
                        base,
                        "/api/instances/stop",
                        &[("profile", profile), ("force", "false")],
                    );
                    let req = target.client.post(url).header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(60)).await
                }
                "restart" => {
                    let stop_url = build_query_url(
                        base,
                        "/api/instances/stop",
                        &[("profile", profile), ("force", "false")],
                    );
                    let stop_req = target.client.post(stop_url).header("Authorization", &auth);
                    let _ = send_proxy_request(stop_req, Duration::from_secs(60)).await;
                    let cfg = build_colima_start_config(profile);
                    let start_req = target
                        .client
                        .post(format!("{base}/api/instances/start"))
                        .header("Authorization", auth)
                        .json(&cfg);
                    send_proxy_request(start_req, Duration::from_secs(180)).await
                }
                _ => ProxyOutcome::Unavailable,
            }
        }
        "docker_list_containers" => {
            let all = args.get("all").and_then(Value::as_bool).unwrap_or(true);
            let url = build_query_url(
                base,
                "/api/containers",
                &[("all", if all { "true" } else { "false" })],
            );
            let req = target.client.get(url).header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(15)).await
        }
        "docker_container_action" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            let container_id = args
                .get("container_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let path = format!("/api/containers/{action}");
            let url = build_query_url(base, &path, &[("containerId", container_id)]);
            let req = target.client.post(url).header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(30)).await
        }
        "docker_container_logs" => {
            let container_id = args
                .get("container_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let tail = args
                .get("tail")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(100)
                .max(1);
            let tail_str = tail.to_string();
            let url = build_query_url(
                base,
                "/api/containers/logs",
                &[("containerId", container_id), ("lines", tail_str.as_str())],
            );
            let req = target.client.get(url).header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(15)).await
        }
        "docker_list_images" => {
            let req = target
                .client
                .get(format!("{base}/api/images"))
                .header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(15)).await
        }
        "docker_pull_image" => {
            let image = args.get("image").and_then(Value::as_str).unwrap_or("");
            let url = build_query_url(base, "/api/images/pull", &[("imageName", image)]);
            let req = target.client.post(url).header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(300)).await
        }
        "docker_list_volumes" => {
            let req = target
                .client
                .get(format!("{base}/api/volumes"))
                .header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(15)).await
        }
        "docker_list_networks" => {
            let req = target
                .client
                .get(format!("{base}/api/networks"))
                .header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(15)).await
        }
        "compose_list_projects" => {
            let req = target
                .client
                .get(format!("{base}/api/compose"))
                .header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(15)).await
        }
        "k8s_list_pods" => {
            let ns = optional_str(args, "namespace").unwrap_or("all");
            let url = build_query_url(base, "/api/k8s/pods", &[("namespace", ns)]);
            let req = target.client.get(url).header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(15)).await
        }
        "k8s_cluster_status" => {
            let req = target
                .client
                .get(format!("{base}/api/k8s/cluster-health"))
                .header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(15)).await
        }
        "environment_resolutions" => {
            let req = target
                .client
                .get(format!("{base}/api/environment/resolutions"))
                .header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(10)).await
        }
        "system_diagnostics" => {
            let profile = optional_str(args, "profile").unwrap_or("default");
            let url = build_query_url(base, "/api/diagnostics/logs", &[("profile", profile)]);
            let req = target.client.get(url).header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(20)).await
        }
        "colima_ai_ask" => {
            let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
            let allow_actions = args
                .get("allow_actions")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let session_id = optional_str(args, "session_id").unwrap_or(DEFAULT_A2A_SESSION_ID);
            let mirror_ui = args
                .get("mirror_ui")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let req = target
                .client
                .post(format!("{base}/api/cli/chat"))
                .header("Authorization", auth)
                .json(&json!({
                    "prompt": prompt,
                    "allow_actions": allow_actions,
                    "session_id": session_id,
                    "mirror_ui": mirror_ui,
                }));
            send_proxy_request(req, Duration::from_secs(120)).await
        }
        "security_scan_image" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "scan" => {
                    let image = optional_str(args, "image").unwrap_or("");
                    let req = target
                        .client
                        .post(format!("{base}/api/security/scan"))
                        .header("Authorization", auth)
                        .json(&json!({
                            "scanId": fresh_scan_id("mcp-scan"),
                            "imageRef": image,
                            "refresh": false,
                        }));
                    send_proxy_request(req, Duration::from_secs(300)).await
                }
                "audit" => {
                    let image = optional_str(args, "image").unwrap_or("");
                    let req = target
                        .client
                        .post(format!("{base}/api/security/audit"))
                        .header("Authorization", auth)
                        .json(&json!({
                            "scanId": fresh_scan_id("mcp-audit"),
                            "imageRef": image,
                            "refresh": false,
                        }));
                    send_proxy_request(req, Duration::from_secs(300)).await
                }
                "alternatives" => {
                    let image = optional_str(args, "image").unwrap_or("");
                    let url =
                        build_query_url(base, "/api/security/alternatives", &[("image", image)]);
                    let req = target.client.get(url).header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "falco_events" => {
                    let url =
                        build_query_url(base, "/api/security/falco/events", &[("limit", "50")]);
                    let req = target.client.get(url).header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                // `sbom` reads back and cleans up the generated temp JSON file in fallback helper.
                _ => ProxyOutcome::Unavailable,
            }
        }
        "compose_diagnose_autofix" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "diagnose" => {
                    let resolved = resolve_compose_file_path(optional_str(args, "path").unwrap_or(""));
                    let req = target
                        .client
                        .post(format!("{base}/api/compose/diagnose"))
                        .header("Authorization", auth)
                        .json(&json!({ "filePath": resolved }));
                    send_proxy_request(req, Duration::from_secs(30)).await
                }
                "propose" => {
                    let resolved = resolve_compose_file_path(optional_str(args, "path").unwrap_or(""));
                    let req = target
                        .client
                        .post(format!("{base}/api/compose/autofix/propose"))
                        .header("Authorization", auth)
                        .json(&json!({ "filePath": resolved }));
                    send_proxy_request(req, Duration::from_secs(60)).await
                }
                "history" => {
                    let req = target
                        .client
                        .get(format!("{base}/api/compose/autofix/history"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                _ => ProxyOutcome::Unavailable,
            }
        }
        "lima_manage" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "list" => {
                    let req = target
                        .client
                        .get(format!("{base}/api/lima"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                "info" if optional_str(args, "name").is_none() => {
                    let req = target
                        .client
                        .get(format!("{base}/api/lima/info"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                "start" => {
                    let vm_name = optional_str(args, "name").unwrap_or("");
                    let req = target
                        .client
                        .post(format!("{base}/api/lima/start"))
                        .header("Authorization", auth)
                        .json(&json!({ "name": vm_name }));
                    send_proxy_request(req, Duration::from_secs(240)).await
                }
                "stop" => {
                    let vm_name = optional_str(args, "name").unwrap_or("");
                    let req = target
                        .client
                        .post(format!("{base}/api/lima/stop"))
                        .header("Authorization", auth)
                        .json(&json!({ "name": vm_name }));
                    send_proxy_request(req, Duration::from_secs(90)).await
                }
                _ => ProxyOutcome::Unavailable,
            }
        }
        "colima_config" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            let profile = optional_str(args, "profile").unwrap_or("default");
            let restart = args
                .get("restart")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match action {
                "get" => {
                    let url =
                        build_query_url(base, "/api/instances/config", &[("profile", profile)]);
                    let req = target.client.get(url).header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "preview" => {
                    let yaml = optional_str(args, "yaml").unwrap_or("");
                    let changes = match parse_inline_yaml_to_config_changes(yaml) {
                        Ok(c) => c,
                        Err(e) => {
                            return ProxyOutcome::Completed {
                                text: e,
                                is_error: true,
                            }
                        }
                    };
                    let req = target
                        .client
                        .post(format!("{base}/api/instances/config/preview"))
                        .header("Authorization", auth)
                        .json(&json!({
                            "profile": profile,
                            "changes": config_changes_to_json(&changes),
                        }));
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                "apply" if !restart => {
                    let yaml = optional_str(args, "yaml").unwrap_or("");
                    let changes = match parse_inline_yaml_to_config_changes(yaml) {
                        Ok(c) => c,
                        Err(e) => {
                            return ProxyOutcome::Completed {
                                text: e,
                                is_error: true,
                            }
                        }
                    };
                    let snap_url =
                        build_query_url(base, "/api/instances/config", &[("profile", profile)]);
                    let expected_mtime = match send_proxy_request(
                        target
                            .client
                            .get(snap_url)
                            .header("Authorization", &auth),
                        Duration::from_secs(10),
                    )
                    .await
                    {
                        ProxyOutcome::Completed {
                            ref text,
                            is_error: false,
                        } => serde_json::from_str::<Value>(text)
                            .ok()
                            .and_then(|v| v.get("mtime").and_then(Value::as_i64))
                            .unwrap_or(0),
                        _ => 0,
                    };
                    let req = target
                        .client
                        .post(format!("{base}/api/instances/config/apply"))
                        .header("Authorization", auth)
                        .json(&json!({
                            "profile": profile,
                            "changes": config_changes_to_json(&changes),
                            "expectedMtime": expected_mtime,
                        }));
                    send_proxy_request(req, Duration::from_secs(20)).await
                }
                _ => ProxyOutcome::Unavailable,
            }
        }
        "kb_memories" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "query" => {
                    let text = optional_str(args, "text").unwrap_or("");
                    let req = target
                        .client
                        .post(format!("{base}/api/kb/query"))
                        .header("Authorization", auth)
                        .json(&json!({ "error_text": text }));
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                "list" => {
                    let req = target
                        .client
                        .get(format!("{base}/api/kb/memories"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "add" => {
                    let text = optional_str(args, "text").unwrap_or("");
                    let category = optional_str(args, "category").unwrap_or("learned");
                    let req = target
                        .client
                        .post(format!("{base}/api/kb/memories/add"))
                        .header("Authorization", auth)
                        .json(&json!({
                            "memory_type": category,
                            "content": text,
                        }));
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "delete" => {
                    let Ok(id) = required_id_string(args, "id") else {
                        return ProxyOutcome::Unavailable;
                    };
                    let req = target
                        .client
                        .post(format!("{base}/api/kb/memories/delete"))
                        .header("Authorization", auth)
                        .json(&json!({ "id": id }));
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                _ => ProxyOutcome::Unavailable,
            }
        }
        "chat_sessions" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "list" => {
                    let include_a2a = args
                        .get("include_a2a")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let include_str = if include_a2a { "true" } else { "false" };
                    let url = build_query_url(
                        base,
                        "/api/ai/conversations",
                        &[("include_a2a", include_str)],
                    );
                    let req = target.client.get(url).header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "history" => {
                    let sid = optional_str(args, "session_id")
                        .unwrap_or(ai_chat::DEFAULT_CONVERSATION_ID);
                    let url =
                        build_query_url(base, "/api/ai/history", &[("conversationId", sid)]);
                    let req = target.client.get(url).header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "clear" => {
                    let sid = optional_str(args, "session_id")
                        .unwrap_or(ai_chat::DEFAULT_CONVERSATION_ID);
                    let req = target
                        .client
                        .post(format!("{base}/api/ai/history/clear"))
                        .header("Authorization", auth)
                        .json(&json!({ "conversationId": sid }));
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "delete" => {
                    let sid = optional_str(args, "session_id").unwrap_or("");
                    let req = target
                        .client
                        .post(format!("{base}/api/ai/conversations/delete"))
                        .header("Authorization", auth)
                        .json(&json!({ "id": sid }));
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                _ => ProxyOutcome::Unavailable,
            }
        }
        "ui_navigate" => {
            let page = optional_str(args, "page").unwrap_or("");
            let section = optional_str(args, "section");
            let toast = optional_str(args, "toast");
            let req = target
                .client
                .post(format!("{base}/api/ui/navigate"))
                .header("Authorization", auth)
                .json(&json!({
                    "page": page,
                    "section": section,
                    "toast": toast,
                }));
            send_proxy_request(req, Duration::from_secs(5)).await
        }
        "container_diagnose" => {
            let container_id = optional_str(args, "container_id").unwrap_or("");
            let url = build_query_url(
                base,
                "/api/containers/diagnose",
                &[("containerId", container_id)],
            );
            let req = target.client.get(url).header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(15)).await
        }
        "image_inspect_needs" => {
            let image = optional_str(args, "image").unwrap_or("");
            let url = build_query_url(base, "/api/images/needs", &[("image", image)]);
            let req = target.client.get(url).header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(15)).await
        }
        "local_domains_manage" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "status" => {
                    let req = target
                        .client
                        .get(format!("{base}/api/local-domains/status"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "list" => {
                    let req = target
                        .client
                        .get(format!("{base}/api/local-domains"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                "start" => {
                    let req = target
                        .client
                        .post(format!("{base}/api/local-domains/start"))
                        .header("Authorization", auth)
                        .json(&json!({
                            "httpPort": args.get("http_port").and_then(Value::as_u64),
                            "httpsPort": args.get("https_port").and_then(Value::as_u64),
                            "tlsEnabled": args.get("tls_enabled").and_then(Value::as_bool),
                        }));
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                "stop" => {
                    let req = target
                        .client
                        .post(format!("{base}/api/local-domains/stop"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "refresh" => {
                    let req = target
                        .client
                        .post(format!("{base}/api/local-domains/refresh"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                "ca_status" => {
                    let req = target
                        .client
                        .get(format!("{base}/api/local-domains/ca/status"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "ca_init" => {
                    let req = target
                        .client
                        .post(format!("{base}/api/local-domains/ca/init"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                _ => ProxyOutcome::Unavailable,
            }
        }
        "compose_stack_intel" => {
            let project_name = optional_str(args, "project_name").unwrap_or("");
            let config_files = optional_str_vec(args, "config_files");
            let req = target
                .client
                .post(format!("{base}/api/compose/intel"))
                .header("Authorization", auth)
                .json(&json!({
                    "projectName": project_name,
                    "configFiles": config_files,
                }));
            send_proxy_request(req, Duration::from_secs(20)).await
        }
        "engine_migration" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "detect" => {
                    let req = target
                        .client
                        .get(format!("{base}/api/migration/engines"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                "inspect" => {
                    let socket_path = optional_str(args, "socket_path").unwrap_or("");
                    let url = build_query_url(
                        base,
                        "/api/migration/inspect",
                        &[("socketPath", socket_path)],
                    );
                    let req = target.client.get(url).header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(20)).await
                }
                "migrate" => {
                    let source_engine = optional_str(args, "source_engine").unwrap_or("");
                    let target_profile = optional_str(args, "target_profile").unwrap_or("default");
                    let selected_images = optional_str_vec(args, "selected_images");
                    let selected_volumes = optional_str_vec(args, "selected_volumes");
                    let dry_run = args
                        .get("dry_run")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    let req = target
                        .client
                        .post(format!("{base}/api/migration/execute"))
                        .header("Authorization", auth)
                        .json(&json!({
                            "source_engine": source_engine,
                            "target_profile": target_profile,
                            "selected_images": selected_images,
                            "selected_volumes": selected_volumes,
                            "dry_run": dry_run,
                        }));
                    send_proxy_request(req, Duration::from_secs(600)).await
                }
                _ => ProxyOutcome::Unavailable,
            }
        }
        "colima_share_port" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "providers" => {
                    let req = target
                        .client
                        .get(format!("{base}/api/share-tunnels/providers"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "list" => {
                    let req = target
                        .client
                        .get(format!("{base}/api/share-tunnels"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "start" => {
                    let raw_provider = optional_str(args, "provider").unwrap_or("cloudflared");
                    let Ok(provider) =
                        crate::cli_engine::handlers_kiri::parse_share_provider_kind(raw_provider)
                    else {
                        return ProxyOutcome::Unavailable;
                    };
                    let container_id = optional_str(args, "container_id").unwrap_or("");
                    let container_name = optional_str(args, "container_name").unwrap_or("");
                    let target_port = args.get("target_port").and_then(Value::as_u64).unwrap_or(0);
                    let req = target
                        .client
                        .post(format!("{base}/api/share-tunnels/start"))
                        .header("Authorization", auth)
                        .json(&json!({
                            "provider": provider,
                            "containerId": container_id,
                            "containerName": container_name,
                            "targetPort": target_port,
                        }));
                    send_proxy_request(req, Duration::from_secs(20)).await
                }
                "stop" => {
                    let tunnel_id = optional_str(args, "tunnel_id").unwrap_or("");
                    let req = target
                        .client
                        .post(format!("{base}/api/share-tunnels/stop"))
                        .header("Authorization", auth)
                        .json(&json!({ "tunnelId": tunnel_id }));
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                _ => ProxyOutcome::Unavailable,
            }
        }
        "colima_watch_bridge" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "mounts" => {
                    let container_id = optional_str(args, "container_id").unwrap_or("");
                    let url = build_query_url(
                        base,
                        "/api/watch-bridges/mounts",
                        &[("containerId", container_id)],
                    );
                    let req = target.client.get(url).header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                "list" => {
                    let req = target
                        .client
                        .get(format!("{base}/api/watch-bridges"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(10)).await
                }
                "start" => {
                    let container_id = optional_str(args, "container_id").unwrap_or("");
                    let host_path = optional_str(args, "host_path").unwrap_or("");
                    let guest_path = optional_str(args, "guest_path").unwrap_or("");
                    let req = target
                        .client
                        .post(format!("{base}/api/watch-bridges/start"))
                        .header("Authorization", auth)
                        .json(&json!({
                            "containerId": container_id,
                            "hostPath": host_path,
                            "guestPath": guest_path,
                        }));
                    send_proxy_request(req, Duration::from_secs(20)).await
                }
                "stop" => {
                    let bridge_id = optional_str(args, "bridge_id").unwrap_or("");
                    let req = target
                        .client
                        .post(format!("{base}/api/watch-bridges/stop"))
                        .header("Authorization", auth)
                        .json(&json!({ "bridgeId": bridge_id }));
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                _ => ProxyOutcome::Unavailable,
            }
        }
        "colima_container_fs" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            match action {
                "ls" => {
                    let container_id = optional_str(args, "container_id").unwrap_or("");
                    let path = optional_str(args, "path").unwrap_or("/");
                    let url = build_query_url(
                        base,
                        "/api/container-fs/browse",
                        &[("containerId", container_id), ("path", path)],
                    );
                    let req = target.client.get(url).header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                "cat" => {
                    let container_id = optional_str(args, "container_id").unwrap_or("");
                    let path = optional_str(args, "path").unwrap_or("");
                    let url = build_query_url(
                        base,
                        "/api/container-fs/preview",
                        &[("containerId", container_id), ("path", path)],
                    );
                    let req = target.client.get(url).header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(20)).await
                }
                "open" => {
                    let container_id = optional_str(args, "container_id").unwrap_or("");
                    let subpath = optional_str(args, "path").unwrap_or("/");
                    let req = target
                        .client
                        .post(format!("{base}/api/container-fs/open"))
                        .header("Authorization", auth)
                        .json(&json!({
                            "containerId": container_id,
                            "subpath": subpath,
                        }));
                    send_proxy_request(req, Duration::from_secs(60)).await
                }
                "cleanup" => {
                    let req = target
                        .client
                        .post(format!("{base}/api/container-fs/cleanup"))
                        .header("Authorization", auth);
                    send_proxy_request(req, Duration::from_secs(15)).await
                }
                _ => ProxyOutcome::Unavailable,
            }
        }
        "colima_tls_trust_status" => {
            let req = target
                .client
                .get(format!("{base}/api/tls/trust-status"))
                .header("Authorization", auth);
            send_proxy_request(req, Duration::from_secs(10)).await
        }
        _ => ProxyOutcome::Unavailable,
    }
}

/// Validate arguments, attempt Desktop Local HTTP API proxy when running, and fall back to `colima_ui_lib`.
pub async fn execute_mcp_tool(name: &str, args: &Value) -> (String, bool) {
    // 1. Validate tool name and required arguments upfront before network I/O.
    match name {
        "colima_list_instances"
        | "docker_list_containers"
        | "docker_list_images"
        | "docker_list_volumes"
        | "docker_list_networks"
        | "compose_list_projects"
        | "k8s_list_pods"
        | "k8s_cluster_status"
        | "environment_resolutions"
        | "system_diagnostics"
        | "colima_tls_trust_status" => {}
        "colima_instance_action" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(action, "start" | "stop" | "restart") {
                return (
                    format!("Invalid action '{action}'. Expected one of: start, stop, restart."),
                    true,
                );
            }
        }
        "docker_container_action" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(
                action,
                "start" | "stop" | "restart" | "pause" | "unpause" | "remove"
            ) {
                return (
                    format!(
                        "Invalid action '{action}'. Expected one of: start, stop, restart, pause, unpause, remove."
                    ),
                    true,
                );
            }
            if let Err(e) = required_str(args, "container_id") {
                return (e, true);
            }
        }
        "docker_container_logs" => {
            if let Err(e) = required_str(args, "container_id") {
                return (e, true);
            }
        }
        "docker_pull_image" => {
            if let Err(e) = required_str(args, "image") {
                return (e, true);
            }
        }
        "colima_ai_ask" => {
            if let Err(e) = required_str(args, "prompt") {
                return (e, true);
            }
        }
        "security_scan_image" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(
                action,
                "scan" | "audit" | "sbom" | "alternatives" | "falco_events"
            ) {
                return (
                    format!(
                        "Invalid action '{action}'. Expected one of: scan, audit, sbom, alternatives, falco_events."
                    ),
                    true,
                );
            }
            if matches!(action, "scan" | "audit" | "sbom" | "alternatives") {
                if let Err(e) = required_str(args, "image") {
                    return (e, true);
                }
            }
        }
        "compose_diagnose_autofix" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(action, "diagnose" | "propose" | "history") {
                return (
                    format!(
                        "Invalid action '{action}'. Expected one of: diagnose, propose, history."
                    ),
                    true,
                );
            }
            if matches!(action, "diagnose" | "propose") {
                if let Err(e) = required_str(args, "path") {
                    return (e, true);
                }
            }
        }
        "lima_manage" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(action, "list" | "info" | "start" | "stop") {
                return (
                    format!("Invalid action '{action}'. Expected one of: list, info, start, stop."),
                    true,
                );
            }
            if matches!(action, "start" | "stop") {
                if let Err(e) = required_str(args, "name") {
                    return (e, true);
                }
            }
        }
        "colima_config" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(action, "get" | "preview" | "apply") {
                return (
                    format!("Invalid action '{action}'. Expected one of: get, preview, apply."),
                    true,
                );
            }
            if matches!(action, "preview" | "apply") {
                if let Err(e) = required_str(args, "yaml") {
                    return (e, true);
                }
            }
        }
        "kb_memories" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(action, "query" | "list" | "add" | "delete") {
                return (
                    format!(
                        "Invalid action '{action}'. Expected one of: query, list, add, delete."
                    ),
                    true,
                );
            }
            if matches!(action, "query" | "add") {
                if let Err(e) = required_str(args, "text") {
                    return (e, true);
                }
            }
            if action == "delete" {
                if let Err(e) = required_id_string(args, "id") {
                    return (e, true);
                }
            }
        }
        "chat_sessions" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(action, "list" | "history" | "clear" | "delete") {
                return (
                    format!(
                        "Invalid action '{action}'. Expected one of: list, history, clear, delete."
                    ),
                    true,
                );
            }
            if action == "delete" {
                if let Err(e) = required_str(args, "session_id") {
                    return (e, true);
                }
            }
        }
        "ui_navigate" => {
            if let Err(e) = required_str(args, "page") {
                return (e, true);
            }
        }
        "container_diagnose" => {
            if let Err(e) = required_str(args, "container_id") {
                return (e, true);
            }
        }
        "image_inspect_needs" => {
            if let Err(e) = required_str(args, "image") {
                return (e, true);
            }
        }
        "local_domains_manage" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(
                action,
                "status" | "list" | "start" | "stop" | "refresh" | "ca_status" | "ca_init"
            ) {
                return (
                    format!(
                        "Invalid action '{action}'. Expected one of: status, list, start, stop, refresh, ca_status, ca_init."
                    ),
                    true,
                );
            }
        }
        "compose_stack_intel" => {
            if let Err(e) = required_str(args, "project_name") {
                return (e, true);
            }
        }
        "engine_migration" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(action, "detect" | "inspect" | "migrate") {
                return (
                    format!("Invalid action '{action}'. Expected one of: detect, inspect, migrate."),
                    true,
                );
            }
            if action == "inspect" {
                if let Err(e) = required_str(args, "socket_path") {
                    return (e, true);
                }
            }
            if action == "migrate" {
                if let Err(e) = required_str(args, "source_engine") {
                    return (e, true);
                }
            }
        }
        "colima_share_port" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(action, "providers" | "list" | "start" | "stop") {
                return (
                    format!("Invalid action '{action}'. Expected one of: providers, list, start, stop."),
                    true,
                );
            }
            if action == "start" {
                if let Err(e) = required_str(args, "container_id") {
                    return (e, true);
                }
                let raw_provider = optional_str(args, "provider").unwrap_or("cloudflared");
                if let Err(e) =
                    crate::cli_engine::handlers_kiri::parse_share_provider_kind(raw_provider)
                {
                    return (e, true);
                }
                let valid_port = args
                    .get("target_port")
                    .and_then(Value::as_u64)
                    .and_then(|p| u16::try_from(p).ok())
                    .is_some_and(|p| p > 0);
                if !valid_port {
                    return (
                        "Missing or invalid 'target_port' (must be 1..=65535)".to_string(),
                        true,
                    );
                }
            }
            if action == "stop" {
                if let Err(e) = required_str(args, "tunnel_id") {
                    return (e, true);
                }
            }
        }
        "colima_watch_bridge" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(action, "mounts" | "list" | "start" | "stop") {
                return (
                    format!("Invalid action '{action}'. Expected one of: mounts, list, start, stop."),
                    true,
                );
            }
            if matches!(action, "mounts" | "start") {
                if let Err(e) = required_str(args, "container_id") {
                    return (e, true);
                }
            }
            if action == "start" {
                if let Err(e) = required_str(args, "host_path") {
                    return (e, true);
                }
                if let Err(e) = required_str(args, "guest_path") {
                    return (e, true);
                }
            }
            if action == "stop" {
                if let Err(e) = required_str(args, "bridge_id") {
                    return (e, true);
                }
            }
        }
        "colima_container_fs" => {
            let action = match required_str(args, "action") {
                Ok(a) => a,
                Err(e) => return (e, true),
            };
            if !matches!(action, "ls" | "cat" | "open" | "cleanup") {
                return (
                    format!("Invalid action '{action}'. Expected one of: ls, cat, open, cleanup."),
                    true,
                );
            }
            if matches!(action, "ls" | "cat" | "open") {
                if let Err(e) = required_str(args, "container_id") {
                    return (e, true);
                }
            }
            if action == "cat" {
                if let Err(e) = required_str(args, "path") {
                    return (e, true);
                }
            }
        }
        _ => return (format!("Unknown tool: {name}"), true),
    }

    // 2. If ColimaUI Desktop HTTP server is reachable, proxy through it so Activity feed & UI stay synced.
    if let Some(target) = discover_desktop_api().await {
        if let ProxyOutcome::Completed { text, is_error } = try_proxy_tool(&target, name, args).await
        {
            return (text, is_error);
        }
    }

    // 3. Direct library fallback when ColimaUI Desktop is closed.
    to_tool_tuple(execute_direct_fallback(name, args).await)
}

async fn execute_direct_fallback(name: &str, args: &Value) -> Result<String, String> {
    match name {
        "colima_list_instances" => {
            let instances = crate::instance_reader::list_instances_fast();
            serde_json::to_string_pretty(&instances).map_err(|e| e.to_string())
        }
        "colima_instance_action" => {
            let action = required_str(args, "action")?;
            let profile = optional_str(args, "profile").unwrap_or("default");
            match action {
                "start" => colima::start_instance(build_colima_start_config(profile))
                    .await
                    .map_err(|e| e.to_string()),
                "stop" => colima::stop_instance_cli(profile.to_string(), false)
                    .await
                    .map_err(|e| e.to_string()),
                "restart" => {
                    let _ = colima::stop_instance_cli(profile.to_string(), false).await;
                    colima::start_instance(build_colima_start_config(profile))
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(format!("Colima instance '{profile}' restarted"))
                }
                _ => Err(format!("Unsupported action: {action}")),
            }
        }
        "docker_list_containers" => {
            let all = args.get("all").and_then(Value::as_bool).unwrap_or(true);
            let list = containers::list_containers_cli(all).await?;
            serde_json::to_string_pretty(&list).map_err(|e| e.to_string())
        }
        "docker_container_action" => {
            let action = required_str(args, "action")?;
            let container_id = required_str(args, "container_id")?.to_string();
            match action {
                "start" => containers::start_container(container_id)
                    .await
                    .map_err(|e| e.to_string()),
                "stop" => containers::stop_container(container_id)
                    .await
                    .map_err(|e| e.to_string()),
                "restart" => containers::restart_container(container_id)
                    .await
                    .map_err(|e| e.to_string()),
                "pause" => containers::pause_container(container_id)
                    .await
                    .map_err(|e| e.to_string()),
                "unpause" => containers::unpause_container(container_id)
                    .await
                    .map_err(|e| e.to_string()),
                "remove" => containers::remove_container(container_id, false)
                    .await
                    .map_err(|e| e.to_string()),
                _ => Err(format!("Unsupported container action: {action}")),
            }
        }
        "docker_container_logs" => {
            let container_id = required_str(args, "container_id")?.to_string();
            let tail = args
                .get("tail")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(100)
                .max(1);
            containers::container_logs(container_id, tail)
                .await
                .map_err(|e| e.to_string())
        }
        "docker_list_images" => {
            let images = crate::services::container::ContainerService::auto_detect()
                .list_images()
                .await
                .map_err(|e| e.to_string())?;
            serde_json::to_string_pretty(&images).map_err(|e| e.to_string())
        }
        "docker_pull_image" => {
            let image = required_str(args, "image")?;
            crate::services::container::ContainerService::auto_detect()
                .pull_image(image)
                .await
                .map_err(|e| e.to_string())
        }
        "docker_list_volumes" => {
            let vols = volumes::list_volumes().await.map_err(|e| e.to_string())?;
            serde_json::to_string_pretty(&vols).map_err(|e| e.to_string())
        }
        "docker_list_networks" => {
            let nets = networks::list_networks().await.map_err(|e| e.to_string())?;
            serde_json::to_string_pretty(&nets).map_err(|e| e.to_string())
        }
        "compose_list_projects" => {
            let projects = compose::list_compose_projects()
                .await
                .map_err(|e| e.to_string())?;
            serde_json::to_string_pretty(&projects).map_err(|e| e.to_string())
        }
        "k8s_list_pods" => {
            let ns = optional_str(args, "namespace").unwrap_or("all");
            let pods = kubernetes::k8s_pods(ns.to_string())
                .await
                .map_err(|e| e.to_string())?;
            serde_json::to_string_pretty(&pods).map_err(|e| e.to_string())
        }
        "k8s_cluster_status" => k8s_cluster::k8s_cluster_health()
            .await
            .map_err(|e| e.to_string()),
        "environment_resolutions" => {
            let report = tokio::task::spawn_blocking(resolution::get_environment_resolutions)
                .await
                .map_err(|e| format!("Task join error: {e}"))?;
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())
        }
        "system_diagnostics" => {
            let profile = optional_str(args, "profile").unwrap_or("default");
            colima::collect_diagnostic_logs(profile.to_string())
                .await
                .map_err(|e| e.to_string())
        }
        "colima_ai_ask" => {
            crate::cli_engine::ensure_kb_init();
            let prompt = required_str(args, "prompt")?.to_string();
            let allow_actions = args
                .get("allow_actions")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let session_id = optional_str(args, "session_id")
                .unwrap_or(DEFAULT_A2A_SESSION_ID)
                .to_string();
            let mirror_ui = args
                .get("mirror_ui")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            agent_loop::run_headless_agent(HeadlessChatRequest {
                prompt,
                provider: None,
                model: None,
                allow_actions,
                session_id: Some(session_id),
                mirror_ui,
            })
            .await
            .map_err(|e| e.to_string())
        }
        "security_scan_image" => {
            let action = required_str(args, "action")?;
            match action {
                "scan" => {
                    let image = required_str(args, "image")?.to_string();
                    let res = security_scan::security_scan_image(
                        fresh_scan_id("mcp-scan"),
                        image,
                        Some(false),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&res).map_err(|e| e.to_string())
                }
                "audit" => {
                    let image = required_str(args, "image")?.to_string();
                    let res = security_scan::security_audit_image(
                        fresh_scan_id("mcp-audit"),
                        image,
                        Some(security_rules::Level::default()),
                        Some(false),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&res).map_err(|e| e.to_string())
                }
                "sbom" => {
                    let image = required_str(args, "image")?;
                    let fmt = parse_sbom_format("cyclonedx-json")?;
                    let val = run_sbom_export(image, fmt, None, None).await?;
                    serde_json::to_string_pretty(&val).map_err(|e| e.to_string())
                }
                "alternatives" => {
                    let image = required_str(args, "image")?;
                    let sug = security_catalog::suggestions_for(image);
                    serde_json::to_string_pretty(&sug).map_err(|e| e.to_string())
                }
                "falco_events" => {
                    let evs =
                        crate::helpers::run_blocking(|| security_history::falco_events(50)).await?;
                    serde_json::to_string_pretty(&evs).map_err(|e| e.to_string())
                }
                _ => Err(format!("Unsupported security action: {action}")),
            }
        }
        "compose_diagnose_autofix" => {
            crate::cli_engine::ensure_kb_init();
            let action = required_str(args, "action")?;
            match action {
                "diagnose" => {
                    let resolved = resolve_compose_file_path(required_str(args, "path")?);
                    let diag = compose_diagnose::compose_diagnose(resolved)
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&diag).map_err(|e| e.to_string())
                }
                "propose" => {
                    let resolved = resolve_compose_file_path(required_str(args, "path")?);
                    let prop = compose_autofix::compose_autofix_propose(resolved)
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&prop).map_err(|e| e.to_string())
                }
                "history" => {
                    let hist = compose_autofix_apply::compose_autofix_history()
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&hist).map_err(|e| e.to_string())
                }
                _ => Err(format!("Unsupported compose_diagnose_autofix action: {action}")),
            }
        }
        "lima_manage" => {
            let action = required_str(args, "action")?;
            match action {
                "list" => {
                    let vms = lima::lima_list().await.map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&vms).map_err(|e| e.to_string())
                }
                "info" => {
                    let vm_name = optional_str(args, "name").unwrap_or("").to_string();
                    lima::lima_info(vm_name).await.map_err(|e| e.to_string())
                }
                "start" => {
                    let vm_name = required_str(args, "name")?.to_string();
                    lima::lima_start(vm_name).await.map_err(|e| e.to_string())
                }
                "stop" => {
                    let vm_name = required_str(args, "name")?.to_string();
                    lima::lima_stop(vm_name).await.map_err(|e| e.to_string())
                }
                _ => Err(format!("Unsupported lima_manage action: {action}")),
            }
        }
        "colima_config" => {
            let action = required_str(args, "action")?;
            let profile = optional_str(args, "profile").unwrap_or("default").to_string();
            match action {
                "get" => {
                    let snap = colima_config::get_colima_config(profile)
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&snap).map_err(|e| e.to_string())
                }
                "preview" => {
                    let yaml = required_str(args, "yaml")?;
                    let changes = parse_inline_yaml_to_config_changes(yaml)?;
                    let diff = colima_config::preview_colima_config(profile, changes)
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&diff).map_err(|e| e.to_string())
                }
                "apply" => {
                    let yaml = required_str(args, "yaml")?;
                    let restart = args
                        .get("restart")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let changes = parse_inline_yaml_to_config_changes(yaml)?;
                    let expected_mtime = colima_config::get_colima_config(profile.clone())
                        .await
                        .ok()
                        .map_or(0, |s| s.mtime);
                    let applied_res = colima_config::apply_colima_config(
                        profile.clone(),
                        changes,
                        expected_mtime,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    let mut val = serde_json::to_value(&applied_res).map_err(|e| e.to_string())?;
                    if restart {
                        let _ = colima::stop_instance_cli(profile.clone(), false).await;
                        colima::start_instance(build_colima_start_config(&profile))
                            .await
                            .map_err(|e| e.to_string())?;
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("restarted".into(), json!(true));
                        }
                    }
                    serde_json::to_string_pretty(&val).map_err(|e| e.to_string())
                }
                _ => Err(format!("Unsupported colima_config action: {action}")),
            }
        }
        "kb_memories" => {
            crate::cli_engine::ensure_kb_init();
            let action = required_str(args, "action")?;
            match action {
                "query" => {
                    let text = required_str(args, "text")?.to_string();
                    let res = knowledge_bank::kb_query(text)
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&res).map_err(|e| e.to_string())
                }
                "list" => {
                    let items = knowledge_bank::get_all_memories()
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&items).map_err(|e| e.to_string())
                }
                "add" => {
                    let text = required_str(args, "text")?.to_string();
                    let category = optional_str(args, "category")
                        .unwrap_or("learned")
                        .to_string();
                    knowledge_bank::add_memory(category, text)
                        .await
                        .map_err(|e| e.to_string())
                }
                "delete" => {
                    let id = required_id_string(args, "id")?;
                    knowledge_bank::delete_memory(id)
                        .await
                        .map_err(|e| e.to_string())
                }
                _ => Err(format!("Unsupported kb_memories action: {action}")),
            }
        }
        "chat_sessions" => {
            crate::cli_engine::ensure_kb_init();
            let action = required_str(args, "action")?;
            match action {
                "list" => {
                    let include_a2a = args
                        .get("include_a2a")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let filtered = ai_chat::ai_chat_list_conversations_filtered(include_a2a)
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&filtered).map_err(|e| e.to_string())
                }
                "history" => {
                    let sid = optional_str(args, "session_id")
                        .unwrap_or(ai_chat::DEFAULT_CONVERSATION_ID)
                        .to_string();
                    let msgs = ai_chat::ai_chat_load_history(Some(sid))
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&msgs).map_err(|e| e.to_string())
                }
                "clear" => {
                    let sid = optional_str(args, "session_id")
                        .unwrap_or(ai_chat::DEFAULT_CONVERSATION_ID)
                        .to_string();
                    ai_chat::ai_chat_clear_history(Some(sid.clone()))
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(format!("Cleared chat history for session '{sid}'"))
                }
                "delete" => {
                    let sid = required_str(args, "session_id")?.to_string();
                    ai_chat::ai_chat_delete_conversation(sid.clone())
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(format!("Deleted chat session '{sid}'"))
                }
                _ => Err(format!("Unsupported chat_sessions action: {action}")),
            }
        }
        "ui_navigate" => Err(
            "ColimaUI Desktop is not running (or UI navigation endpoint is unavailable). Launch ColimaUI Desktop to navigate the UI."
                .to_string(),
        ),
        "container_diagnose" => {
            let container_id = required_str(args, "container_id")?.to_string();
            let diag = container_diagnose::diagnose_stopped_container(container_id).await?;
            serde_json::to_string_pretty(&diag).map_err(|e| e.to_string())
        }
        "image_inspect_needs" => {
            let image = required_str(args, "image")?.to_string();
            let report = image_needs::inspect_image_needs(image).await?;
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())
        }
        "local_domains_manage" => {
            let action = required_str(args, "action")?;
            match action {
                "status" => {
                    let st = local_domains::get_local_domains_status()
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&st).map_err(|e| e.to_string())
                }
                "list" => {
                    let routes = local_domains::list_local_domains()
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&routes).map_err(|e| e.to_string())
                }
                "start" => {
                    let http_port = args
                        .get("http_port")
                        .and_then(Value::as_u64)
                        .and_then(|p| u16::try_from(p).ok());
                    let https_port = args
                        .get("https_port")
                        .and_then(Value::as_u64)
                        .and_then(|p| u16::try_from(p).ok());
                    let tls_enabled = args.get("tls_enabled").and_then(Value::as_bool);
                    let st = local_domains::start_local_domains_proxy(
                        http_port,
                        https_port,
                        tls_enabled,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&st).map_err(|e| e.to_string())
                }
                "stop" => {
                    let st = local_domains::stop_local_domains_proxy()
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&st).map_err(|e| e.to_string())
                }
                "refresh" => {
                    let routes = local_domains::refresh_local_domains()
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&routes).map_err(|e| e.to_string())
                }
                "ca_status" => {
                    let ca = local_domains::get_local_ca_status()
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&ca).map_err(|e| e.to_string())
                }
                "ca_init" => {
                    let ca = local_domains::init_local_ca()
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_string_pretty(&ca).map_err(|e| e.to_string())
                }
                _ => Err(format!("Unsupported local_domains_manage action: {action}")),
            }
        }
        "compose_stack_intel" => {
            let project_name = required_str(args, "project_name")?.to_string();
            let config_files = optional_str_vec(args, "config_files");
            let intel =
                compose_intel::inspect_compose_stack_intel(project_name, config_files).await?;
            serde_json::to_string_pretty(&intel).map_err(|e| e.to_string())
        }
        "engine_migration" => {
            let action = required_str(args, "action")?;
            match action {
                "detect" => {
                    let engines = engine_migration::detect_external_engines().await?;
                    serde_json::to_string_pretty(&engines).map_err(|e| e.to_string())
                }
                "inspect" => {
                    let socket_path = required_str(args, "socket_path")?.to_string();
                    let inv = engine_migration::inspect_engine_migration_source(socket_path).await?;
                    serde_json::to_string_pretty(&inv).map_err(|e| e.to_string())
                }
                "migrate" => {
                    let raw_engine = required_str(args, "source_engine")?;
                    let source_engine =
                        crate::cli_engine::handlers_kiri::parse_external_engine_kind(raw_engine)?;
                    let target_profile = optional_str(args, "target_profile")
                        .unwrap_or("default")
                        .to_string();
                    let selected_images = optional_str_vec(args, "selected_images");
                    let selected_volumes = optional_str_vec(args, "selected_volumes");
                    let dry_run = args
                        .get("dry_run")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    let plan = engine_migration::MigrationPlan {
                        source_engine,
                        target_profile,
                        selected_images,
                        selected_volumes,
                        dry_run,
                    };
                    let report = engine_migration::migrate_from_external_engine(plan).await?;
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())
                }
                _ => Err(format!("Unsupported engine_migration action: {action}")),
            }
        }
        "colima_share_port" => {
            let action = required_str(args, "action")?;
            match action {
                "providers" => {
                    let list = share_tunnel::detect_share_providers().await?;
                    serde_json::to_string_pretty(&list).map_err(|e| e.to_string())
                }
                "list" => {
                    let list = share_tunnel::list_share_tunnels().await?;
                    serde_json::to_string_pretty(&list).map_err(|e| e.to_string())
                }
                "start" => {
                    let provider = crate::cli_engine::handlers_kiri::parse_share_provider_kind(
                        optional_str(args, "provider").unwrap_or("cloudflared"),
                    )?;
                    let container_id = required_str(args, "container_id")?.to_string();
                    let container_name = optional_str(args, "container_name")
                        .unwrap_or("")
                        .to_string();
                    let target_port = args
                        .get("target_port")
                        .and_then(Value::as_u64)
                        .and_then(|p| u16::try_from(p).ok())
                        .filter(|&p| p > 0)
                        .ok_or_else(|| {
                            "Missing or invalid 'target_port' (must be 1..=65535)".to_string()
                        })?;
                    let info = share_tunnel::start_share_tunnel(
                        provider,
                        container_id,
                        container_name,
                        target_port,
                    )
                    .await?;
                    serde_json::to_string_pretty(&info).map_err(|e| e.to_string())
                }
                "stop" => {
                    let tunnel_id = required_str(args, "tunnel_id")?.to_string();
                    let info = share_tunnel::stop_share_tunnel(tunnel_id).await?;
                    serde_json::to_string_pretty(&info).map_err(|e| e.to_string())
                }
                _ => Err(format!("Unsupported colima_share_port action: {action}")),
            }
        }
        "colima_watch_bridge" => {
            let action = required_str(args, "action")?;
            match action {
                "mounts" => {
                    let container_id = required_str(args, "container_id")?.to_string();
                    let mounts =
                        file_watch_bridge::detect_container_bind_mounts(container_id).await?;
                    serde_json::to_string_pretty(&mounts).map_err(|e| e.to_string())
                }
                "list" => {
                    let list = file_watch_bridge::list_file_watch_bridges().await?;
                    serde_json::to_string_pretty(&list).map_err(|e| e.to_string())
                }
                "start" => {
                    let container_id = required_str(args, "container_id")?.to_string();
                    let host_path = required_str(args, "host_path")?.to_string();
                    let guest_path = required_str(args, "guest_path")?.to_string();
                    let st = file_watch_bridge::start_file_watch_bridge(
                        container_id,
                        host_path,
                        guest_path,
                    )
                    .await?;
                    serde_json::to_string_pretty(&st).map_err(|e| e.to_string())
                }
                "stop" => {
                    let bridge_id = required_str(args, "bridge_id")?.to_string();
                    let st = file_watch_bridge::stop_file_watch_bridge(bridge_id).await?;
                    serde_json::to_string_pretty(&st).map_err(|e| e.to_string())
                }
                _ => Err(format!("Unsupported colima_watch_bridge action: {action}")),
            }
        }
        "colima_container_fs" => {
            let action = required_str(args, "action")?;
            match action {
                "ls" => {
                    let container_id = required_str(args, "container_id")?.to_string();
                    let path = optional_str(args, "path").unwrap_or("/").to_string();
                    let entries = container_fs::browse_container_fs(container_id, path).await?;
                    serde_json::to_string_pretty(&entries).map_err(|e| e.to_string())
                }
                "cat" => {
                    let container_id = required_str(args, "container_id")?.to_string();
                    let path = required_str(args, "path")?.to_string();
                    let preview =
                        container_fs::preview_container_file(container_id, path).await?;
                    serde_json::to_string_pretty(&preview).map_err(|e| e.to_string())
                }
                "open" => {
                    let container_id = required_str(args, "container_id")?.to_string();
                    let subpath = optional_str(args, "path").unwrap_or("/").to_string();
                    let view =
                        container_fs::open_container_fs_readonly(container_id, subpath).await?;
                    serde_json::to_string_pretty(&view).map_err(|e| e.to_string())
                }
                "cleanup" => {
                    let removed = container_fs::cleanup_container_fs_views().await?;
                    serde_json::to_string_pretty(&json!({ "removed": removed }))
                        .map_err(|e| e.to_string())
                }
                _ => Err(format!("Unsupported colima_container_fs action: {action}")),
            }
        }
        "colima_tls_trust_status" => {
            let status = tls_roots::get_tls_trust_status().await?;
            serde_json::to_string_pretty(&status).map_err(|e| e.to_string())
        }
        _ => Err(format!("Unknown tool: {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn initialize_echoes_supported_version_and_falls_back_cleanly() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test-host", "version": "1.0.0" }
            }
        });
        let resp = handle_jsonrpc_value(req).await.expect("initialize response");
        assert_eq!(resp["id"], 1);
        assert_eq!(resp["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(resp["result"]["capabilities"]["tools"]["listChanged"], false);
        assert_eq!(resp["result"]["serverInfo"]["name"], "colima-ui");
        assert_eq!(
            resp["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );

        let fallback_req = json!({
            "jsonrpc": "2.0",
            "id": "init-2",
            "method": "initialize",
            "params": { "protocolVersion": "1999-01-01" }
        });
        let fallback_resp = handle_jsonrpc_value(fallback_req)
            .await
            .expect("fallback initialize response");
        assert_eq!(fallback_resp["id"], "init-2");
        assert_eq!(fallback_resp["result"]["protocolVersion"], "2024-11-05");
    }

    #[tokio::test]
    async fn notifications_do_not_emit_response_frames() {
        let initialized = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        assert!(handle_jsonrpc_value(initialized).await.is_none());

        let generic_notification = json!({
            "jsonrpc": "2.0",
            "method": "some/notification",
            "params": {}
        });
        assert!(handle_jsonrpc_value(generic_notification).await.is_none());
    }

    #[tokio::test]
    async fn ping_returns_empty_object() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "ping"
        });
        let resp = handle_jsonrpc_value(req).await.expect("ping response");
        assert_eq!(resp["id"], 42);
        assert_eq!(resp["result"], json!({}));
    }

    #[tokio::test]
    async fn tools_list_returns_all_22_well_typed_tools() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        });
        let resp = handle_jsonrpc_value(req).await.expect("tools/list response");
        let tools = resp["result"]["tools"]
            .as_array()
            .expect("tools must be an array");

        let expected_names = [
            "colima_list_instances",
            "colima_instance_action",
            "docker_list_containers",
            "docker_container_action",
            "docker_container_logs",
            "docker_list_images",
            "docker_pull_image",
            "docker_list_volumes",
            "docker_list_networks",
            "compose_list_projects",
            "k8s_list_pods",
            "k8s_cluster_status",
            "environment_resolutions",
            "system_diagnostics",
            "colima_ai_ask",
            "security_scan_image",
            "compose_diagnose_autofix",
            "lima_manage",
            "colima_config",
            "kb_memories",
            "chat_sessions",
            "ui_navigate",
            "container_diagnose",
            "image_inspect_needs",
            "local_domains_manage",
            "compose_stack_intel",
            "engine_migration",
            "colima_share_port",
            "colima_watch_bridge",
            "colima_container_fs",
            "colima_tls_trust_status",
        ];

        assert_eq!(tools.len(), 31);
        let actual_names: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().expect("tool name string"))
            .collect();
        assert_eq!(actual_names, expected_names);

        for tool in tools {
            let desc = tool["description"].as_str().expect("tool description");
            assert!(!desc.trim().is_empty());
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert!(tool["inputSchema"]["properties"].is_object());
            assert!(tool["inputSchema"]["required"].is_array());
        }

        // Verify colima_ai_ask exposes session_id (defaulting to colima-a2a-default-session) & mirror_ui.
        let ai_tool = tools
            .iter()
            .find(|t| t["name"] == "colima_ai_ask")
            .expect("colima_ai_ask present");
        assert_eq!(
            ai_tool["inputSchema"]["properties"]["session_id"]["default"],
            DEFAULT_A2A_SESSION_ID
        );
        assert_eq!(
            ai_tool["inputSchema"]["properties"]["mirror_ui"]["default"],
            false
        );
    }

    #[tokio::test]
    async fn tools_call_validates_new_22_tool_parameters_and_executes_catalog_lookup() {
        // Hardened alternatives works purely in-memory with zero external daemon dependencies.
        let (alt_text, alt_err) = execute_mcp_tool(
            "security_scan_image",
            &json!({ "action": "alternatives", "image": "ubuntu:latest" }),
        )
        .await;
        assert!(!alt_err, "unexpected error: {alt_text}");
        let parsed_alts: Value = serde_json::from_str(&alt_text).expect("valid JSON object");
        assert!(parsed_alts["alternatives"].is_array());

        // Missing required parameters on new tools must fail fast with isError = true.
        let (_, scan_missing_img) =
            execute_mcp_tool("security_scan_image", &json!({ "action": "scan" })).await;
        assert!(scan_missing_img);

        let (_, compose_missing_path) =
            execute_mcp_tool("compose_diagnose_autofix", &json!({ "action": "diagnose" })).await;
        assert!(compose_missing_path);

        let (_, lima_missing_name) =
            execute_mcp_tool("lima_manage", &json!({ "action": "start" })).await;
        assert!(lima_missing_name);

        let (_, cfg_missing_yaml) =
            execute_mcp_tool("colima_config", &json!({ "action": "preview" })).await;
        assert!(cfg_missing_yaml);

        let (_, kb_missing_id) =
            execute_mcp_tool("kb_memories", &json!({ "action": "delete" })).await;
        assert!(kb_missing_id);

        let (_, sess_missing_id) =
            execute_mcp_tool("chat_sessions", &json!({ "action": "delete" })).await;
        assert!(sess_missing_id);

        let (_, ui_missing_page) = execute_mcp_tool("ui_navigate", &json!({})).await;
        assert!(ui_missing_page);

        let (_, diag_missing_id) = execute_mcp_tool("container_diagnose", &json!({})).await;
        assert!(diag_missing_id);

        let (_, needs_missing_img) = execute_mcp_tool("image_inspect_needs", &json!({})).await;
        assert!(needs_missing_img);

        let (needs_text, needs_err) =
            execute_mcp_tool("image_inspect_needs", &json!({ "image": "postgres:16" })).await;
        assert!(!needs_err, "unexpected error: {needs_text}");
        assert!(needs_text.contains("POSTGRES_PASSWORD"));

        let (_, ld_bad_action) =
            execute_mcp_tool("local_domains_manage", &json!({ "action": "bogus" })).await;
        assert!(ld_bad_action);

        let (_, intel_missing) = execute_mcp_tool("compose_stack_intel", &json!({})).await;
        assert!(intel_missing);

        let (_, mig_missing) =
            execute_mcp_tool("engine_migration", &json!({ "action": "inspect" })).await;
        assert!(mig_missing);

        // P2 MCP tools validation & safe read-only execution checks
        let (_, share_missing_port) = execute_mcp_tool(
            "colima_share_port",
            &json!({ "action": "start", "container_id": "web-1", "target_port": 0 }),
        )
        .await;
        assert!(share_missing_port);

        let (share_prov_text, share_prov_err) =
            execute_mcp_tool("colima_share_port", &json!({ "action": "providers" })).await;
        assert!(!share_prov_err, "unexpected error: {share_prov_text}");
        let share_provs: Value = serde_json::from_str(&share_prov_text).expect("valid JSON");
        assert!(share_provs.is_array());

        let (_, watch_missing_paths) = execute_mcp_tool(
            "colima_watch_bridge",
            &json!({ "action": "start", "container_id": "web-1" }),
        )
        .await;
        assert!(watch_missing_paths);

        let (watch_list_text, watch_list_err) =
            execute_mcp_tool("colima_watch_bridge", &json!({ "action": "list" })).await;
        assert!(!watch_list_err, "unexpected error: {watch_list_text}");
        assert!(serde_json::from_str::<Value>(&watch_list_text).is_ok());

        let (_, fs_missing_path) = execute_mcp_tool(
            "colima_container_fs",
            &json!({ "action": "cat", "container_id": "web-1" }),
        )
        .await;
        assert!(fs_missing_path);

        let (tls_text, tls_err) =
            execute_mcp_tool("colima_tls_trust_status", &json!({})).await;
        assert!(!tls_err, "unexpected error: {tls_text}");
        let tls_val: Value = serde_json::from_str(&tls_text).expect("valid TLS trust JSON");
        assert!(tls_val["mozillaRootsLoaded"].as_u64().unwrap_or(0) > 100);
    }

    #[tokio::test]
    async fn tools_call_handles_environment_resolutions_and_unknown_tools() {
        let ok_call = json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "environment_resolutions",
                "arguments": {}
            }
        });
        let ok_resp = handle_jsonrpc_value(ok_call)
            .await
            .expect("tools/call response");
        assert_eq!(ok_resp["id"], 10);
        assert_eq!(ok_resp["result"]["isError"], false);
        let text = ok_resp["result"]["content"][0]["text"]
            .as_str()
            .expect("content text");
        let parsed: Value = serde_json::from_str(text).expect("valid JSON environment report");
        assert!(parsed.get("rows").is_some());

        let unknown_call = json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "nonexistent_tool",
                "arguments": {}
            }
        });
        let unknown_resp = handle_jsonrpc_value(unknown_call)
            .await
            .expect("unknown tool response");
        assert_eq!(unknown_resp["id"], 11);
        assert_eq!(unknown_resp["result"]["isError"], true);
        assert!(unknown_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("Unknown tool"));
    }

    #[tokio::test]
    async fn unknown_jsonrpc_method_returns_minus_32601() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "unknown/method"
        });
        let resp = handle_jsonrpc_value(req)
            .await
            .expect("method not found response");
        assert_eq!(resp["id"], 99);
        assert_eq!(resp["error"]["code"], -32601);
    }

    #[tokio::test]
    async fn stream_framing_supports_json_lines_and_content_length() {
        let cl_body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let notif_line = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let jl_body = r#"{"jsonrpc":"2.0","id":2,"method":"unknown/op"}"#;

        let input = format!(
            "Content-Length: {}\r\n\r\n{}{}\n{}\n",
            cl_body.len(),
            cl_body,
            notif_line,
            jl_body
        );

        let mut output = Vec::new();
        serve_mcp_stream(std::io::Cursor::new(input.into_bytes()), &mut output)
            .await
            .expect("serve_mcp_stream succeeds");

        let mut reader = BufReader::new(std::io::Cursor::new(output));
        let (first_payload, first_style) = read_mcp_frame(&mut reader)
            .await
            .expect("read first frame")
            .expect("first frame present");
        assert_eq!(first_style, FramingStyle::ContentLength);
        let first_json: Value = serde_json::from_str(&first_payload).unwrap();
        assert_eq!(first_json["id"], 1);
        assert_eq!(first_json["result"], json!({}));

        let (second_payload, second_style) = read_mcp_frame(&mut reader)
            .await
            .expect("read second frame")
            .expect("second frame present");
        assert_eq!(second_style, FramingStyle::JsonLines);
        let second_json: Value = serde_json::from_str(&second_payload).unwrap();
        assert_eq!(second_json["id"], 2);
        assert_eq!(second_json["error"]["code"], -32601);

        assert!(read_mcp_frame(&mut reader).await.unwrap().is_none());
    }
}
