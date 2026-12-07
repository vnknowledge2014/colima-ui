//! Axum HTTP handlers for GraphProtocol (`GAP v1.2.4`) protocol facades and `/api/gap/*` routes.
//!
//! Protocol facades:
//! - `POST /graphql` (`Content-Type: application/graphql-response+json`)
//! - `POST /mcp/gap` (MCP `2026-07-28` + `2025-11-25`)
//! - `POST /ag-ui` & `GET /ag-ui/capabilities` (AG-UI v1.0 SSE)
//! - `GET /.well-known/agent-card.json` & `GET /.well-known/gap-jwks.json` (A2A v1.0)
//!
//! Browser-mode REST parity (`/api/gap/*`) wrapping `ApiResponse<T>`.

use axum::{
    body::Bytes,
    extract::Query,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Json, Response},
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api_server::{err, ok, ApiResponse};
use crate::commands::gap as gap_cmds;
use crate::error::ColimaError;
use crate::gap::receipts::{GatewayPubkeyExport, ReceiptVerifyReport, StoredReceiptSummary};
use crate::gap::{a2a_v1, agui_facade, gateway, mcp_facade, GapExecuteRequest};

fn map_res<T: serde::Serialize>(res: Result<T, String>) -> (StatusCode, Json<ApiResponse<T>>) {
    match res {
        Ok(v) => ok(v),
        Err(e) => err(ColimaError::from(e)),
    }
}

fn graphql_response(status: StatusCode, payload: Value) -> Response {
    let body = serde_json::to_vec(&payload)
        .unwrap_or_else(|_| b"{\"errors\":[{\"message\":\"serialization error\"}]}".to_vec());
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/graphql-response+json"),
    );
    (status, headers, body).into_response()
}

fn enrich_req_from_extensions(mut req: GapExecuteRequest) -> GapExecuteRequest {
    let gap_ext = req
        .extensions
        .as_ref()
        .and_then(|e| e.get("gap"))
        .and_then(Value::as_object);
    let features_receipt = gap_ext
        .and_then(|g| g.get("features"))
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("executionReceipt")));
    req.include_receipt = req.include_receipt
        || features_receipt
        || gap_ext
            .and_then(|g| g.get("includeReceipt"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
    req.dry_run = req.dry_run
        || gap_ext
            .and_then(|g| g.get("dryRun"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if req.idempotency_key.is_none() {
        req.idempotency_key = gap_ext
            .and_then(|g| g.get("idempotencyKey"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    if req.approved_by.is_none() {
        req.approved_by = gap_ext
            .and_then(|g| g.get("approvedBy"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    if req.approval_id.is_none() {
        req.approval_id = gap_ext
            .and_then(|g| g.get("approvalId"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    req
}

// ---------------------------------------------------------------------------
// Protocol Facades: /graphql, /mcp/gap, /ag-ui, /.well-known/agent-card.json
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphqlHttpBody {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    variables: Option<Value>,
    #[serde(default, alias = "operation_name")]
    operation_name: Option<String>,
    #[serde(default)]
    extensions: Option<Value>,
}

/// `POST /graphql` — GraphQL-over-HTTP handler (`application/graphql-response+json`).
pub async fn api_gap_graphql(body: Bytes) -> Response {
    let parsed: GraphqlHttpBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(e) => {
            return graphql_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": [{
                        "message": crate::redact::redact(&format!("Invalid GraphQL JSON request body: {e}")),
                        "extensions": { "code": "GAP_PARSE_ERROR" }
                    }]
                }),
            );
        }
    };

    let Some(query) = parsed.query.filter(|q| !q.trim().is_empty()) else {
        return graphql_response(
            StatusCode::BAD_REQUEST,
            json!({
                "errors": [{
                    "message": "Missing required GraphQL `query` string",
                    "extensions": { "code": "GAP_PARSE_ERROR" }
                }]
            }),
        );
    };

    if let Err(parse_errs) = gap_ql::parse_executable_ast(&query, "request.graphql") {
        let errs: Vec<Value> = parse_errs
            .into_iter()
            .map(|e| {
                serde_json::to_value(&e).unwrap_or_else(|_| json!({ "message": e.to_string() }))
            })
            .collect();
        return graphql_response(StatusCode::BAD_REQUEST, json!({ "errors": errs }));
    }

    let vars = match gap_cmds::parse_variables_object(parsed.variables) {
        Ok(v) => v,
        Err(msg) => {
            return graphql_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": [{
                        "message": msg,
                        "extensions": { "code": "GAP_VALIDATION_ERROR" }
                    }]
                }),
            );
        }
    };

    let gw = match gateway() {
        Ok(g) => g,
        Err(e) => {
            return graphql_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "errors": [{
                        "message": crate::redact::redact(&e),
                        "extensions": { "code": "GAP_INTERNAL" }
                    }]
                }),
            );
        }
    };

    let req = enrich_req_from_extensions(GapExecuteRequest {
        query,
        variables: vars,
        operation_name: parsed.operation_name,
        include_receipt: false,
        dry_run: false,
        idempotency_key: None,
        approved_by: None,
        approval_id: None,
        extensions: parsed.extensions,
    });
    let result = gw.execute(req).await;
    graphql_response(StatusCode::OK, result)
}

/// `POST /mcp/gap` — Streamable MCP (`2026-07-28` + `2025-11-25`) endpoint.
pub async fn api_gap_mcp(headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    mcp_facade::handle_mcp_http(headers, body).await
}

/// `POST /ag-ui` — AG-UI v1.0 SSE execution and interrupt/resume endpoint.
pub async fn api_gap_agui(Json(body): Json<Value>) -> Response {
    let (status, headers, bytes) = agui_facade::handle_agui_run(body).await;
    (status, headers, bytes).into_response()
}

/// `GET /ag-ui/capabilities` — AG-UI v1.0 capability descriptor.
#[allow(clippy::unused_async)]
pub async fn api_gap_agui_capabilities() -> (StatusCode, Json<Value>) {
    (StatusCode::OK, Json(agui_facade::capabilities_json()))
}

/// `GET /.well-known/agent-card.json` — Signed A2A v1.0 `AgentCard`.
#[allow(clippy::unused_async)]
pub async fn api_gap_agent_card() -> (StatusCode, Json<Value>) {
    (StatusCode::OK, Json(a2a_v1::build_signed_agent_card_v1()))
}

/// `GET /.well-known/gap-jwks.json` — Public JWK Set for offline receipt/card verification.
#[allow(clippy::unused_async)]
pub async fn api_gap_jwks() -> (StatusCode, Json<Value>) {
    (StatusCode::OK, Json(a2a_v1::build_jwks_v1()))
}

// ---------------------------------------------------------------------------
// Browser-mode REST endpoints: /api/gap/*
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct GapSearchBody {
    pub query: String,
    #[serde(default)]
    pub kinds: Option<Vec<String>>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct GapExecuteBody {
    pub query: String,
    #[serde(default)]
    pub variables: Option<Value>,
    #[serde(default, alias = "operationName")]
    pub operation_name: Option<String>,
    #[serde(default, alias = "includeReceipt")]
    pub include_receipt: bool,
    #[serde(default, alias = "dryRun")]
    pub dry_run: bool,
    #[serde(default, alias = "idempotencyKey")]
    pub idempotency_key: Option<String>,
    #[serde(default, alias = "approvedBy")]
    pub approved_by: Option<String>,
    #[serde(default, alias = "approvalId")]
    pub approval_id: Option<String>,
    #[serde(default)]
    pub extensions: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct GapExplainBody {
    pub query: String,
    #[serde(default)]
    pub variables: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct GapLimitQuery {
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct GapVerifyReceiptBody {
    #[serde(alias = "receiptJson")]
    pub receipt_json: Value,
    #[serde(default, alias = "requirePqc")]
    pub require_pqc: bool,
    #[serde(default, alias = "expectedPolicyVersion")]
    pub expected_policy_version: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GapDecideApprovalBody {
    #[serde(alias = "approvalId")]
    pub approval_id: String,
    pub decision: String,
    #[serde(default)]
    pub note: Option<String>,
}

/// `GET /api/gap/status`
pub async fn api_gap_status() -> (StatusCode, Json<ApiResponse<Value>>) {
    map_res(gap_cmds::gap_status().await)
}

/// `GET /api/gap/metagraph`
pub async fn api_gap_metagraph() -> (StatusCode, Json<ApiResponse<Value>>) {
    map_res(gap_cmds::gap_metagraph().await)
}

/// `POST /api/gap/search`
#[allow(clippy::unused_async)]
pub async fn api_gap_search(
    Json(body): Json<GapSearchBody>,
) -> (StatusCode, Json<ApiResponse<Value>>) {
    match gateway() {
        Ok(gw) => ok(gw.search(
            &body.query,
            body.kinds.as_deref(),
            body.limit.unwrap_or(8).clamp(1, 50),
        )),
        Err(e) => err(ColimaError::from(e)),
    }
}

/// `POST /api/gap/query`
pub async fn api_gap_query(
    Json(body): Json<GapExecuteBody>,
) -> (StatusCode, Json<ApiResponse<Value>>) {
    if body.query.trim().is_empty() {
        return err(ColimaError::validation("GraphQL query must not be empty"));
    }
    let vars = match gap_cmds::parse_variables_object(body.variables) {
        Ok(v) => v,
        Err(e) => return err(ColimaError::validation(e)),
    };
    let gw = match gateway() {
        Ok(g) => g,
        Err(e) => return err(ColimaError::from(e)),
    };
    let req = enrich_req_from_extensions(GapExecuteRequest {
        query: body.query,
        variables: vars,
        operation_name: body.operation_name,
        include_receipt: body.include_receipt,
        dry_run: body.dry_run,
        idempotency_key: body.idempotency_key,
        approved_by: body.approved_by,
        approval_id: body.approval_id,
        extensions: body.extensions,
    });
    ok(gw.execute(req).await)
}

/// `POST /api/gap/explain`
pub async fn api_gap_explain(
    Json(body): Json<GapExplainBody>,
) -> (StatusCode, Json<ApiResponse<Value>>) {
    match gap_cmds::gap_explain(body.query, body.variables).await {
        Ok(report) => ok(report),
        Err(e) => err(ColimaError::validation(e)),
    }
}

/// `GET /api/gap/receipts`
pub async fn api_gap_receipts(
    Query(q): Query<GapLimitQuery>,
) -> (StatusCode, Json<ApiResponse<Vec<StoredReceiptSummary>>>) {
    map_res(gap_cmds::gap_list_receipts(q.limit).await)
}

/// `POST /api/gap/receipts/verify`
pub async fn api_gap_receipts_verify(
    Json(body): Json<GapVerifyReceiptBody>,
) -> (StatusCode, Json<ApiResponse<ReceiptVerifyReport>>) {
    let raw = match body.receipt_json {
        Value::String(s) => s,
        other => match serde_json::to_string(&other) {
            Ok(s) => s,
            Err(e) => return err(ColimaError::validation(e.to_string())),
        },
    };
    match gap_cmds::gap_verify_receipt(raw, Some(body.require_pqc), body.expected_policy_version)
        .await
    {
        Ok(report) => ok(report),
        Err(e) => err(ColimaError::validation(e)),
    }
}

/// `GET /api/gap/approvals`
pub async fn api_gap_approvals() -> (StatusCode, Json<ApiResponse<Value>>) {
    map_res(gap_cmds::gap_list_approvals().await)
}

/// `POST /api/gap/approvals/decide`
pub async fn api_gap_approvals_decide(
    Json(body): Json<GapDecideApprovalBody>,
) -> (StatusCode, Json<ApiResponse<Value>>) {
    match gap_cmds::gap_decide_approval(body.approval_id, body.decision, body.note).await {
        Ok(res) => ok(res),
        Err(e) => err(ColimaError::validation(e)),
    }
}

/// `GET /api/gap/pubkey`
pub async fn api_gap_pubkey() -> (StatusCode, Json<ApiResponse<GatewayPubkeyExport>>) {
    map_res(gap_cmds::gap_export_pubkey().await)
}

/// `GET /api/gap/provo`
pub async fn api_gap_provo(
    Query(q): Query<GapLimitQuery>,
) -> (StatusCode, Json<ApiResponse<Value>>) {
    map_res(gap_cmds::gap_export_provo(q.limit).await)
}
