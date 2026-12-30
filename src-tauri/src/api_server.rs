//! Native GraphProtocol (`GAP v2.2.0`) HTTP/SSE Server + Thin Shell Streaming Endpoints (`ARC-002`).
//!
//! Mounts `EmbeddedGateway::routes_explicit()` (`/graphql`, `/graphql/stream`, `/mcp`, `/a2a`,
//! `/.well-known/agent-card.json`, `/ag-ui`, `/ag-ui/capabilities`, and opt-in `/gap/ngc/v1/*`)
//! alongside only three host/Thin Shell endpoints:
//! - `GET /api/health` (unauthenticated loopback port discovery)
//! - `GET /.well-known/gap-jwks.json` (public Ed25519 + ML-DSA-65 JWK Set)
//! - `POST /api/ai/chat/stream` (bearer-authenticated LLM token SSE streaming)
//! - `POST /api/ai/agui`, `POST /api/ai/agui/resume`, `POST /api/ai/truncate`,
//!   `GET|POST /api/ai/schedules`, `DELETE /api/ai/schedules/{id}` (bearer-authenticated AG-UI shell)
//!
//! All legacy `/api/*` REST CRUD endpoints, `/api/events`, and `/mcp/gap` are permanently removed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::{
    extract::{DefaultBodyLimit, State},
    http::{HeaderValue, StatusCode},
    middleware,
    response::Json,
    routing::{delete, get, post},
    Router,
};
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

pub use crate::auth::{auth_middleware, get_api_token};
use crate::gap::{ColimaGapGateway, global_gateway};
use crate::helpers::PORT_FORWARDS;
use crate::sse::{get_sse_tx, sse_docker_watcher, sse_instance_publisher};

/// Reject requests carrying a non-loopback `Host` header (DNS rebinding protection).
async fn validate_host_header(
    req: axum::http::Request<axum::body::Body>,
    next: middleware::Next,
) -> Result<axum::response::Response, StatusCode> {
    if let Some(host_val) = req.headers().get(axum::http::header::HOST) {
        let host_str = host_val.to_str().map_err(|_| StatusCode::BAD_REQUEST)?;
        let host_only = if let Some(rest) = host_str.strip_prefix('[') {
            rest.split(']').next().unwrap_or("")
        } else {
            host_str.split(':').next().unwrap_or("")
        };
        if !matches!(host_only, "127.0.0.1" | "localhost" | "::1") {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    Ok(next.run(req).await)
}

async fn api_health() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "ok": true,
        "service": "colima-ui",
        "protocol": "gap-v2.2.0",
    }))
}

async fn api_gap_jwks(State(gw): State<Arc<ColimaGapGateway>>) -> Json<serde_json::Value> {
    Json(gw.receipts.export_pubkeys().jwks)
}

fn cors_layer() -> CorsLayer {
    let allowed_origins = AllowOrigin::predicate(|origin: &HeaderValue, _req| {
        let Ok(s) = origin.to_str() else {
            return false;
        };
        if matches!(
            s,
            "tauri://localhost" | "https://tauri.localhost" | "http://tauri.localhost"
        ) {
            return true;
        }
        #[cfg(debug_assertions)]
        if matches!(s, "http://localhost:1420" | "http://127.0.0.1:1420") {
            return true;
        }
        if let Some(rest) = s
            .strip_prefix("http://127.0.0.1:")
            .or_else(|| s.strip_prefix("http://localhost:"))
        {
            if let Ok(port) = rest.parse::<u16>() {
                return (11420..=11429).contains(&port);
            }
        }
        false
    });

    CorsLayer::new()
        .allow_origin(allowed_origins)
        .allow_methods(Any)
        .allow_headers(Any)
}

/// Builds the Axum router backed by an explicit [`ColimaGapGateway`] instance.
pub async fn build_router_with_gateway(gw: Arc<ColimaGapGateway>) -> Router {
    let jwks_route = Router::new()
        .route("/.well-known/gap-jwks.json", get(api_gap_jwks))
        .with_state(Arc::clone(&gw));

    let public_routes = Router::new()
        .route("/api/health", get(api_health))
        .merge(jwks_route);

    let agui_route = Router::new()
        .route("/api/ai/agui", post(crate::routes::ai::api_ai_agui))
        .with_state(Arc::clone(&gw));

    let protected_thin_routes = Router::new()
        .route(
            "/api/ai/chat/stream",
            post(crate::routes::ai::api_ai_chat_stream),
        )
        .merge(agui_route)
        .route(
            "/api/ai/agui/resume",
            post(crate::routes::ai::api_ai_agui_resume),
        )
        .route("/api/ai/truncate", post(crate::routes::ai::api_ai_truncate))
        .route(
            "/api/ai/schedules",
            get(crate::routes::ai::api_ai_list_schedules)
                .post(crate::routes::ai::api_ai_save_schedule),
        )
        .route(
            "/api/ai/schedules/{id}",
            delete(crate::routes::ai::api_ai_delete_schedule),
        )
        .route_layer(middleware::from_fn(auth_middleware));

    Router::new()
        .merge(public_routes)
        .merge(protected_thin_routes)
        .merge(gw.gateway().routes_explicit())
        .layer(DefaultBodyLimit::max(10 * 1024 * 1024))
        .layer(middleware::from_fn(validate_host_header))
        .layer(cors_layer())
}

/// Builds the default Axum router backed by the process-wide [`global_gateway`].
///
/// # Panics
///
/// Panics only if initializing the embedded GraphProtocol gateway fails at startup.
pub async fn build_router() -> Router {
    let gw = global_gateway()
        .await
        .expect("Embedded GraphProtocol gateway must initialize");
    build_router_with_gateway(gw).await
}

static HTTP_SERVER_ACTIVE: AtomicBool = AtomicBool::new(false);

fn parse_ipc_only_flag(val: &str) -> bool {
    matches!(val.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
}

fn parse_http_disabled_flag(val: &str) -> bool {
    matches!(val.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off")
}

/// Returns `true` when `COLIMA_UI_IPC_ONLY=1` or `COLIMA_UI_HTTP_SERVER=0` forces Pure Child mode.
pub fn is_ipc_only_env() -> bool {
    if std::env::var("COLIMA_UI_IPC_ONLY").is_ok_and(|v| parse_ipc_only_flag(&v)) {
        return true;
    }
    std::env::var("COLIMA_UI_HTTP_SERVER").is_ok_and(|v| parse_http_disabled_flag(&v))
}

/// Returns `true` if the loopback HTTP server should bind on startup (defaults to `true`).
pub async fn is_http_server_enabled() -> bool {
    if is_ipc_only_env() {
        return false;
    }
    crate::commands::knowledge_bank::get_setting("gap_http_server".to_owned())
        .await
        .ok()
        .flatten()
        .is_none_or(|v| !parse_http_disabled_flag(&v))
}

/// Returns `true` while the loopback HTTP TCP server is actively bound and serving.
pub fn is_http_server_running() -> bool {
    HTTP_SERVER_ACTIVE.load(Ordering::Acquire)
}

/// Starts the loopback GraphProtocol + Thin Shell HTTP/SSE server on `127.0.0.1:11420..=11429`,
/// unless Pure Child IPC-only mode is enabled (`COLIMA_UI_IPC_ONLY=1` or `gap_http_server=false`).
pub fn start_api_server() {
    let _ = get_sse_tx();

    tauri::async_runtime::spawn(async {
        if !is_http_server_enabled().await {
            eprintln!(
                "[API Server] Pure Child IPC-only mode active (0 TCP ports; serving in-process IPC + hub.sock + ~/.gap/run/colima-ui.sock)"
            );
            crate::auth::cleanup_session_credentials();
            HTTP_SERVER_ACTIVE.store(false, Ordering::Release);
            if let Err(e) = global_gateway().await {
                eprintln!("[API Server] Fatal: GraphProtocol gateway init failed: {e}");
            }
            return;
        }

        let mut listener_opt = None;
        let mut bound_port = 11420u16;
        'port_scan: for port in 11420..=11429 {
            for attempt in 0..3 {
                match tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await {
                    Ok(l) => {
                        listener_opt = Some(l);
                        bound_port = port;
                        break 'port_scan;
                    }
                    Err(e) => {
                        if attempt < 2 {
                            eprintln!(
                                "[API Server] Port {port} attempt {}/3 failed: {e} — retrying",
                                attempt + 1
                            );
                            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                        }
                    }
                }
            }
        }

        let Some(listener) = listener_opt else {
            eprintln!("[API Server] Could not bind to any port 11420-11429 — API server disabled");
            return;
        };

        if let Err(e) = crate::auth::persist_session_credentials(bound_port) {
            eprintln!("[API Server] Warning: could not persist session credentials: {e}");
        }

        let gw = match global_gateway().await {
            Ok(gw) => gw,
            Err(e) => {
                eprintln!("[API Server] Fatal: GraphProtocol gateway init failed: {e}");
                crate::auth::cleanup_session_credentials();
                return;
            }
        };

        let app = build_router_with_gateway(gw).await;

        tokio::spawn(sse_docker_watcher());
        tokio::spawn(sse_instance_publisher());

        #[cfg(debug_assertions)]
        println!("Browser mode: http://localhost:1420/#token={}", get_api_token());

        HTTP_SERVER_ACTIVE.store(true, Ordering::Release);
        if let Err(e) = axum::serve(listener, app).await {
            eprintln!("[API Server] Server error: {e}");
        }
        HTTP_SERVER_ACTIVE.store(false, Ordering::Release);

        crate::commands::share_tunnel::reap_all_tunnels();
        crate::commands::file_watch_bridge::reap_all_watch_bridges();
        if let Ok(fwds) = PORT_FORWARDS.lock() {
            for pid in fwds.values() {
                #[cfg(unix)]
                unsafe {
                    libc::kill(*pid as i32, libc::SIGTERM);
                }
            }
        }
        crate::auth::cleanup_session_credentials();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use std::time::Duration;
    use tower::ServiceExt;

    async fn status_of(method: &str, uri: &str, auth: Option<&str>, body: Body) -> StatusCode {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(a) = auth {
            req = req.header("authorization", a);
        }
        if method == "POST" {
            req = req.header("content-type", "application/json");
        }
        build_router()
            .await
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn no_route_hands_out_the_api_token() {
        for path in [
            "/api/auth/token",
            "/api/token",
            "/auth/token",
            "/token",
            "/api/health",
        ] {
            let res = build_router()
                .await
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let body = to_bytes(res.into_body(), 64 * 1024).await.unwrap();
            let s = String::from_utf8_lossy(&body);
            assert!(
                !s.contains(&get_api_token()),
                "{path} leaked the API token"
            );
        }
    }

    #[test]
    fn ipc_only_flag_parsers_accept_canonical_booleans() {
        assert!(parse_ipc_only_flag("1"));
        assert!(parse_ipc_only_flag("true"));
        assert!(!parse_ipc_only_flag("0"));
        assert!(parse_http_disabled_flag("0"));
        assert!(parse_http_disabled_flag("false"));
        assert!(!parse_http_disabled_flag("true"));
    }

    #[tokio::test]
    async fn health_agent_card_and_jwks_stay_public() {
        assert_eq!(
            status_of("GET", "/api/health", None, Body::empty()).await,
            StatusCode::OK
        );
        assert_eq!(
            status_of("GET", "/.well-known/gap-jwks.json", None, Body::empty()).await,
            StatusCode::OK
        );
        assert_eq!(
            status_of("GET", "/.well-known/agent-card.json", None, Body::empty()).await,
            StatusCode::UNAUTHORIZED
        );
        let bearer = format!("Bearer {}", get_api_token());
        assert_eq!(
            status_of("GET", "/.well-known/agent-card.json", Some(&bearer), Body::empty()).await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn everything_else_requires_a_token() {
        let graphql_body = r#"{"query":"{ __metaGraph { generation } }"}"#;
        assert_eq!(
            status_of("POST", "/graphql", None, Body::from(graphql_body)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status_of(
                "POST",
                "/graphql",
                Some("Bearer not-the-real-token"),
                Body::from(graphql_body),
            )
            .await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status_of(
                "POST",
                "/api/ai/chat/stream",
                None,
                Body::from("{}"),
            )
            .await,
            StatusCode::UNAUTHORIZED
        );
        for (method, path) in [
            ("POST", "/api/ai/agui"),
            ("POST", "/api/ai/agui/resume"),
            ("POST", "/api/ai/truncate"),
            ("GET", "/api/ai/schedules"),
            ("POST", "/api/ai/schedules"),
            ("DELETE", "/api/ai/schedules/sched-1"),
        ] {
            assert_eq!(
                status_of(method, path, None, Body::from("{}")).await,
                StatusCode::UNAUTHORIZED,
                "protected route {method} {path} must require Bearer auth"
            );
        }

        let bearer = format!("Bearer {}", get_api_token());
        assert_eq!(
            status_of("POST", "/graphql", Some(&bearer), Body::from(graphql_body)).await,
            StatusCode::OK
        );

        // Legacy control-plane routes are permanently gone.
        for legacy in [
            ("GET", "/api/containers"),
            ("GET", "/api/events"),
            ("GET", "/api/gap/status"),
        ] {
            assert_eq!(
                status_of(legacy.0, legacy.1, Some(&bearer), Body::empty()).await,
                StatusCode::NOT_FOUND,
                "legacy route {} {} must return 404",
                legacy.0,
                legacy.1
            );
        }
        assert_ne!(
            status_of("POST", "/mcp/gap", Some(&bearer), Body::empty()).await,
            StatusCode::OK,
            "removed /mcp/gap facade must never succeed"
        );
    }

    #[tokio::test]
    async fn a_stream_is_counted_for_as_long_as_the_client_holds_it() {
        let topic = "docker-state-updated";
        let before = crate::sse::subscriber_count(topic);
        let bearer = format!("Bearer {}", get_api_token());
        let sub_body = serde_json::json!({
            "query": r#"subscription { dockerEvents(topics: ["docker-state-updated"]) { topic data } }"#,
        })
        .to_string();

        let res = build_router()
            .await
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/graphql/stream")
                    .header("authorization", &bearer)
                    .header("content-type", "application/json")
                    .header("accept", "text/event-stream")
                    .body(Body::from(sub_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        let mut observed = false;
        for _ in 0..20 {
            if crate::sse::subscriber_count(topic) > before {
                observed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(observed, "open /graphql/stream subscription must increment subscriber count");

        drop(res);

        let mut drained = false;
        for _ in 0..30 {
            if crate::sse::subscriber_count(topic) == before {
                drained = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(
            drained,
            "subscriber count outlived the closed /graphql/stream client"
        );
    }
}
