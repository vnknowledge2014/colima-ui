//! Integration tests for native `GraphProtocol v2.2.0` (`gap_server::EmbeddedGateway` v2)
//! wired into `ColimaGapGateway` and `api_server::build_router_with_gateway`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::{Arc, Once};

use axum::body::{to_bytes, Body};
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use colima_ui_lib::build_router_with_gateway;
use colima_ui_lib::gap::{
    build_gateway_for_test, build_gateway_for_test_with_cache, ColimaGapGateway, GapExecuteRequest,
};
use gap_core::decision::{
    DecideBatchRequest, DecisionCriterionInput, DecisionQuestionInput, DecisionQuestionKind,
};
use serde_json::{json, Value};
use tower::ServiceExt as _;

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "cui-gap-int-{label}-{}",
            uuid::Uuid::now_v7()
        ));
        std::fs::create_dir_all(&dir).expect("create isolated test dir");
        Self(dir)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn send_http(
    app: &Router,
    method: Method,
    uri: &str,
    bearer_token: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: Option<&Value>,
) -> (StatusCode, String, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = bearer_token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let bytes = match body {
        Some(v) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            serde_json::to_vec(v).expect("serialize JSON request")
        }
        None => Vec::new(),
    };
    let req = builder.body(Body::from(bytes)).expect("build HTTP request");
    let resp = app.clone().oneshot(req).await.expect("oneshot request");
    let status = resp.status();
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let raw = to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .expect("read response body")
        .to_vec();
    (status, content_type, raw)
}

async fn post_graphql_http(
    app: &Router,
    bearer_token: &str,
    payload: &Value,
) -> (StatusCode, Value) {
    let (status, _ct, raw) = send_http(
        app,
        Method::POST,
        "/graphql",
        Some(bearer_token),
        &[],
        Some(payload),
    )
    .await;
    let parsed: Value = serde_json::from_slice(&raw).expect("parse GraphQL JSON response");
    (status, parsed)
}

async fn init_test_gateway(
    dir: &TestDir,
    tokens: &[(&str, &str)],
    peer_inbound: bool,
) -> Arc<ColimaGapGateway> {
    static INIT_KB: Once = Once::new();
    INIT_KB.call_once(colima_ui_lib::commands::knowledge_bank::init_knowledge_bank);

    build_gateway_for_test(&dir.0, tokens, peer_inbound)
        .await
        .expect("build isolated ColimaGapGateway")
}

#[tokio::test]
async fn supergraph_composes_all_8_branches_with_zero_warnings() {
    let dir = TestDir::new("supergraph");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    assert!(
        gw.gateway().warnings().is_empty(),
        "supergraph warnings must be empty: {:?}",
        gw.gateway().warnings()
    );

    let summary = gw.status_summary();
    assert_eq!(summary.protocol_version, "2.2.0");
    assert!(summary.operation_cache_enabled);
    assert!(summary.micro_batch_enabled);
    assert_eq!(summary.ipc_framing, "gapb-v1+ndjson");
    assert_eq!(summary.branch_count, 8, "expected 8 NGC branches: {summary:?}");
    assert!(
        summary.operation_count >= 280,
        "expected >= 280 supergraph operations, got {}",
        summary.operation_count
    );

    let meta_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"{
                __metaGraph {
                    generation
                    groupCount
                    tokensEstimate
                    branches { id protocol trust status operationCount }
                }
            }"#
            .to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        meta_res.errors.is_empty(),
        "__metaGraph errors: {:?}",
        meta_res.errors
    );
    let data = meta_res.data.expect("__metaGraph data");
    let branches = data["__metaGraph"]["branches"]
        .as_array()
        .expect("branches array");
    assert_eq!(branches.len(), 8);
    for expected in ["system", "colima", "docker", "k8s", "security", "net", "kb", "sandbox"] {
        assert!(
            branches
                .iter()
                .any(|b| b["id"].as_str() == Some(expected)),
            "missing branch `{expected}` in {branches:?}"
        );
    }

    // GQL-063: field suggestion hints must stay disabled.
    let typo_res = gw
        .execute_local(GapExecuteRequest {
            query: "{ nonexistentFieldz }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(!typo_res.errors.is_empty(), "expected typo validation error");
    let typo_msg = typo_res.errors[0].message.to_ascii_lowercase();
    assert!(
        !typo_msg.contains("did you mean"),
        "GQL-063 must scrub typo suggestions: {}",
        typo_res.errors[0].message
    );

    // GQL-004: non-introspection `__`-prefixed fields must be rejected.
    let reserved_res = gw
        .execute_local(GapExecuteRequest {
            query: "{ __nonStandardField }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        !reserved_res.errors.is_empty(),
        "GQL-004 must reject custom double-underscore field"
    );
}

#[tokio::test]
async fn http_auth_matrix_and_legacy_cutover_404() {
    let dir = TestDir::new("http");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;
    let app = build_router_with_gateway(Arc::clone(&gw)).await;

    // 1. Public endpoints (port discovery & JWKS) return 200 without Bearer auth.
    let (health_status, _, health_raw) =
        send_http(&app, Method::GET, "/api/health", None, &[], None).await;
    assert_eq!(health_status, StatusCode::OK);
    let health_json: Value = serde_json::from_slice(&health_raw).expect("health json");
    assert_eq!(health_json["ok"], true);
    assert_eq!(health_json["protocol"], "gap-v2.2.0");

    let (jwks_status, _, jwks_raw) =
        send_http(&app, Method::GET, "/.well-known/gap-jwks.json", None, &[], None).await;
    assert_eq!(jwks_status, StatusCode::OK);
    let jwks_json: Value = serde_json::from_slice(&jwks_raw).expect("jwks json");
    assert!(
        !jwks_json["keys"].as_array().is_none_or(Vec::is_empty),
        "JWKS must publish keys: {jwks_json}"
    );

    // 2. Protected GAP + Thin Shell endpoints return 401 when unauthenticated.
    for (method, path, body) in [
        (
            Method::POST,
            "/graphql",
            Some(json!({ "query": "{ __metaGraph { generation } }" })),
        ),
        (
            Method::POST,
            "/graphql/stream",
            Some(json!({ "query": "subscription { dockerEvents { topic data } }" })),
        ),
        (
            Method::POST,
            "/mcp",
            Some(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} })),
        ),
        (
            Method::POST,
            "/a2a",
            Some(json!({ "jsonrpc": "2.0", "id": 1, "method": "SendMessage" })),
        ),
        (Method::GET, "/.well-known/agent-card.json", None),
        (
            Method::POST,
            "/ag-ui",
            Some(json!({ "threadId": "t1", "runId": "r1" })),
        ),
        (Method::GET, "/ag-ui/capabilities", None),
        (
            Method::POST,
            "/api/ai/chat/stream",
            Some(json!({ "prompt": "hi" })),
        ),
    ] {
        let (st, _, _) = send_http(&app, method.clone(), path, None, &[], body.as_ref()).await;
        assert_eq!(
            st,
            StatusCode::UNAUTHORIZED,
            "{method} {path} without Bearer auth must return 401"
        );
    }

    // 3. Permanently removed legacy routes return 404 (with or without Bearer token).
    for legacy_path in ["/api/containers", "/api/events", "/api/gap/status"] {
        let (st_unauth, _, _) =
            send_http(&app, Method::GET, legacy_path, None, &[], None).await;
        assert_eq!(
            st_unauth,
            StatusCode::NOT_FOUND,
            "removed legacy route {legacy_path} must return 404"
        );
        let (st_auth, _, _) =
            send_http(&app, Method::GET, legacy_path, Some("agent-tok"), &[], None).await;
        assert_eq!(
            st_auth,
            StatusCode::NOT_FOUND,
            "removed legacy route {legacy_path} with auth must return 404"
        );
    }

    // 4. DNS-rebinding non-loopback Host header is rejected with 403.
    let (host_status, _, _) = send_http(
        &app,
        Method::GET,
        "/api/health",
        None,
        &[("host", "evil.example")],
        None,
    )
    .await;
    assert_eq!(host_status, StatusCode::FORBIDDEN);

    // 5. Authenticated requests succeed across GraphQL, MCP 2026-07-28, AgentCard, and AG-UI.
    let (gql_status, gql_json) = post_graphql_http(
        &app,
        "agent-tok",
        &json!({ "query": "{ __metaGraph { generation groupCount } }" }),
    )
    .await;
    assert_eq!(gql_status, StatusCode::OK, "GraphQL failed: {gql_json}");
    assert_eq!(gql_json["data"]["__metaGraph"]["generation"], 1);

    let (mcp_status, _, mcp_raw) = send_http(
        &app,
        Method::POST,
        "/mcp",
        Some("agent-tok"),
        &[
            ("mcp-protocol-version", "2026-07-28"),
            ("accept", "application/json, text/event-stream"),
            ("mcp-method", "tools/list"),
        ],
        Some(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }
        })),
    )
    .await;
    assert_eq!(
        mcp_status,
        StatusCode::OK,
        "MCP tools/list failed: {}",
        String::from_utf8_lossy(&mcp_raw)
    );
    let mcp_json: Value = serde_json::from_slice(&mcp_raw).expect("mcp json");
    assert!(
        !mcp_json["result"]["tools"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "MCP tools/list must return meta-tools: {mcp_json}"
    );

    let (card_status, _, card_raw) = send_http(
        &app,
        Method::GET,
        "/.well-known/agent-card.json",
        Some("agent-tok"),
        &[],
        None,
    )
    .await;
    assert_eq!(card_status, StatusCode::OK);
    let card_json: Value = serde_json::from_slice(&card_raw).expect("agent-card json");
    assert!(card_json.get("name").is_some(), "missing AgentCard name: {card_json}");

    let (caps_status, _, caps_raw) = send_http(
        &app,
        Method::GET,
        "/ag-ui/capabilities",
        Some("agent-tok"),
        &[],
        None,
    )
    .await;
    assert_eq!(caps_status, StatusCode::OK);
    let caps_json: Value = serde_json::from_slice(&caps_raw).expect("ag-ui capabilities json");
    assert!(caps_json.is_object(), "expected JSON object: {caps_json}");

    let (agui_status, agui_ct, agui_raw) = send_http(
        &app,
        Method::POST,
        "/ag-ui",
        Some("agent-tok"),
        &[("accept", "text/event-stream")],
        Some(&json!({
            "threadId": "gap-int-thread",
            "runId": "gap-int-run",
            "messages": [{ "role": "user", "content": "{ __metaGraph { generation } }" }]
        })),
    )
    .await;
    assert_eq!(agui_status, StatusCode::OK);
    assert!(
        agui_ct.contains("text/event-stream"),
        "expected text/event-stream on /ag-ui, got `{agui_ct}`"
    );
    let agui_text = String::from_utf8(agui_raw).expect("utf8 ag-ui stream");
    assert!(agui_text.contains("RUN_STARTED"), "missing RUN_STARTED: {agui_text}");
    assert!(agui_text.contains("RUN_FINISHED"), "missing RUN_FINISHED: {agui_text}");
}

#[tokio::test]
async fn peer_inbound_fails_closed_when_disabled() {
    let dir = TestDir::new("peer-closed");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;
    let app = build_router_with_gateway(gw).await;

    let (status, _, raw) = send_http(
        &app,
        Method::POST,
        "/gap/ngc/v1/describe",
        Some("agent-tok"),
        &[],
        Some(&json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "peer inbound disabled must fail closed with 403: {}",
        String::from_utf8_lossy(&raw)
    );
}

#[tokio::test]
async fn system1_decide_returns_calibrated_answers_with_zero_output_tokens() {
    let dir = TestDir::new("decide");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    let batch = gw
        .decide_local(DecideBatchRequest {
            state_jcs: r#"{"ready":true,"exitCode":137,"oomKilled":true}"#.to_owned(),
            questions: vec![
                DecisionQuestionInput {
                    key: "cause".to_owned(),
                    kind: DecisionQuestionKind::Choice,
                    instructions: "Classify exit cause".to_owned(),
                    criteria: vec![
                        DecisionCriterionInput {
                            key: "oom".to_owned(),
                            description: "Out of memory kill (137)".to_owned(),
                        },
                        DecisionCriterionInput {
                            key: "config".to_owned(),
                            description: "Bad container configuration".to_owned(),
                        },
                    ],
                },
                DecisionQuestionInput {
                    key: "risk".to_owned(),
                    kind: DecisionQuestionKind::Score,
                    instructions: "Rate operational risk 1..5".to_owned(),
                    criteria: Vec::new(),
                },
                DecisionQuestionInput {
                    key: "allow_restart".to_owned(),
                    kind: DecisionQuestionKind::Noul,
                    instructions: "Allow safe restart?".to_owned(),
                    criteria: Vec::new(),
                },
            ],
        })
        .await
        .expect("decide_local");

    assert_eq!(batch.output_tokens, 0, "System-1 must emit 0 output tokens");
    assert_eq!(batch.answers.len(), 3);
    assert_eq!(batch.answers[0].choice.as_deref(), Some("oom"));
    assert!(batch.answers[1].score.is_some());
    assert!(batch.answers[2].noul.is_some());

    // GraphQL Query.gap.decide path must also return outputTokens == 0.
    let gql = gw
        .execute_local(GapExecuteRequest {
            query: r#"query {
                gap {
                    decide(input: {
                        state: { ready: true, healthy: true }
                        questions: [
                            { key: "safe", kind: NOUL, instructions: "Allow safe restart?" }
                        ]
                    }) {
                        status
                        outputTokens
                        answers { key kind noul yes confidence }
                    }
                }
            }"#
            .to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(gql.errors.is_empty(), "gap.decide errors: {:?}", gql.errors);
    let dec_data = &gql.data.expect("decide data")["gap"]["decide"];
    assert_eq!(dec_data["outputTokens"], 0);
    assert_eq!(dec_data["answers"][0]["key"], "safe");

    // GAP v1.4.1 (M18 / RTE-047): NOUL supports explicit 2-key `{true, false}` criteria.
    let gql_criteria = gw
        .execute_local(GapExecuteRequest {
            query: r#"query {
                gap {
                    decide(input: {
                        state: { ready: true, healthy: true }
                        questions: [
                            {
                                key: "safe_with_criteria"
                                kind: NOUL
                                instructions: "Allow safe restart?"
                                criteria: [
                                    { key: "true", description: "Service is healthy and ready for safe restart" }
                                    { key: "false", description: "Service has critical OOM or corruption error" }
                                ]
                            }
                        ]
                    }) {
                        status
                        outputTokens
                        answers { key kind noul yes confidence }
                    }
                }
            }"#
            .to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        gql_criteria.errors.is_empty(),
        "gap.decide NOUL with true/false criteria errors: {:?}",
        gql_criteria.errors
    );
    let crit_ans = &gql_criteria.data.expect("criteria decide data")["gap"]["decide"];
    assert_eq!(crit_ans["outputTokens"], 0);
    assert_eq!(crit_ans["answers"][0]["key"], "safe_with_criteria");
    assert_eq!(crit_ans["answers"][0]["yes"], true);
    let noul_p = crit_ans["answers"][0]["noul"].as_f64().expect("noul float");
    assert!(noul_p > 0.5 && noul_p <= 1.0, "expected noul > 0.5, got {noul_p}");

    // Fail-closed validation: NOUL criteria with keys other than `{true, false}` must be rejected.
    let gql_bad_criteria = gw
        .execute_local(GapExecuteRequest {
            query: r#"query {
                gap {
                    decide(input: {
                        state: { ready: true }
                        questions: [
                            {
                                key: "bad_noul"
                                kind: NOUL
                                instructions: "Allow?"
                                criteria: [
                                    { key: "yes", description: "y" }
                                    { key: "no", description: "n" }
                                ]
                            }
                        ]
                    }) {
                        status
                    }
                }
            }"#
            .to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        !gql_bad_criteria.errors.is_empty(),
        "expected validation error for non-true/false NOUL criteria keys"
    );
    let bad_msg = gql_bad_criteria.errors[0].message.to_ascii_lowercase();
    assert!(
        bad_msg.contains("true") && bad_msg.contains("false"),
        "expected true/false validation message, got: {bad_msg}"
    );
}

#[tokio::test]
async fn dual_mode_a2a_supports_deterministic_gapql_and_text_agent() {
    let dir = TestDir::new("a2a");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;
    let app = build_router_with_gateway(gw).await;

    // 1. Structured `{ data: { gapql } }` runs deterministically via TaskEngine.
    let (st_gapql, _, raw_gapql) = send_http(
        &app,
        Method::POST,
        "/a2a",
        Some("agent-tok"),
        &[("a2a-version", "1.0")],
        Some(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "SendMessage",
            "params": {
                "message": {
                    "messageId": "m-gapql-1",
                    "role": "ROLE_USER",
                    "parts": [{ "data": { "gapql": "{ __metaGraph { generation branchCount: groupCount } }" } }]
                }
            }
        })),
    )
    .await;
    assert_eq!(st_gapql, StatusCode::OK);
    let v_gapql: Value = serde_json::from_slice(&raw_gapql).expect("a2a gapql json");
    assert_eq!(
        v_gapql["result"]["task"]["status"]["state"],
        "TASK_STATE_COMPLETED",
        "unexpected gapql A2A response: {v_gapql}"
    );
    assert!(
        v_gapql["result"]["task"].to_string().contains("generation"),
        "expected MetaGraph payload in A2A result: {v_gapql}"
    );

    // 2. Text prompt prefixed with `resolve:` delegates cleanly to built-in `gap.resolve` (`CMP-021`).
    let (st_text, _, raw_text) = send_http(
        &app,
        Method::POST,
        "/a2a",
        Some("agent-tok"),
        &[("a2a-version", "1.0")],
        Some(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "SendMessage",
            "params": {
                "message": {
                    "messageId": "m-resolve-2",
                    "role": "ROLE_USER",
                    "parts": [{ "text": "resolve: list containers" }]
                }
            }
        })),
    )
    .await;
    assert_eq!(st_text, StatusCode::OK);
    let v_text: Value = serde_json::from_slice(&raw_text).expect("a2a text json");
    assert!(
        v_text["result"]["task"]["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("a2a-resolve-")),
        "expected built-in gap.resolve fallback task: {v_text}"
    );
}

#[tokio::test]
async fn dry_run_idempotency_four_eyes_receipts_and_hot_reload() {
    let dir = TestDir::new("full-lifecycle");
    let gw = init_test_gateway(
        &dir,
        &[("agent", "agent-tok"), ("approver", "approver-tok")],
        false,
    )
    .await;
    let app = build_router_with_gateway(Arc::clone(&gw)).await;

    // 1. Dry-run mutation validates cleanly without executing side effects.
    let dry_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation {
                kbMemoryAdd(input: { memoryType: "preference", content: "dry-run-only" }) {
                    ok
                    data
                }
            }"#
            .to_owned(),
            dry_run: true,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        dry_res.errors.is_empty(),
        "dryRun mutation must succeed without errors: {:?}",
        dry_res.errors
    );
    assert_eq!(
        dry_res.data.as_ref().expect("dry_res data")["kbMemoryAdd"]["ok"],
        true
    );

    // 2. Four-eyes SeIrreversible gating via runPipeline + self-approval denial + idempotent distinct approval.
    let (susp_status, susp) = post_graphql_http(
        &app,
        "agent-tok",
        &json!({
            "query": r#"mutation {
                gap {
                    runPipeline(input: {
                        steps: [{
                            id: "del",
                            gapql: "mutation { kbMemoryDelete(input: { id: \"nonexistent-gap-test\" }) { ok data } }"
                        }]
                    }) {
                        taskId
                        state
                        pendingApproval { id }
                    }
                }
            }"#
        }),
    )
    .await;
    assert_eq!(susp_status, StatusCode::OK, "{susp}");
    let run_pipe = &susp["data"]["gap"]["runPipeline"];
    assert_eq!(
        run_pipe["state"], "INPUT_REQUIRED",
        "IRREVERSIBLE mutation by non-desktop agent must suspend for four-eyes approval: {susp}"
    );
    let tid = run_pipe["taskId"].as_str().expect("taskId");
    let aid = run_pipe["pendingApproval"]["id"]
        .as_str()
        .expect("pendingApproval.id");

    // Self-approval by the submitting `agent` MUST be rejected.
    let decide_query = format!(
        r#"mutation {{ gap {{ decideApproval(taskId: "{tid}", approvalId: "{aid}", decision: APPROVE) {{ id state }} }} }}"#
    );
    let (_, self_dec) =
        post_graphql_http(&app, "agent-tok", &json!({ "query": decide_query })).await;
    let self_rejected = self_dec["errors"].as_array().is_some_and(|e| !e.is_empty())
        || self_dec["data"]["gap"]["decideApproval"]["state"] != "COMPLETED";
    assert!(
        self_rejected,
        "four-eyes policy must forbid self-approval by creator: {self_dec}"
    );

    // Distinct `approver` completes approval with idempotencyKey replay.
    let approve_payload = json!({
        "query": decide_query,
        "extensions": { "gap": { "idempotencyKey": "decide-replay-gap-int-1" } }
    });
    let (_, dec1) = post_graphql_http(&app, "approver-tok", &approve_payload).await;
    assert_eq!(
        dec1["data"]["gap"]["decideApproval"]["state"], "COMPLETED",
        "distinct approver must complete task: {dec1}"
    );
    let (_, dec2) = post_graphql_http(&app, "approver-tok", &approve_payload).await;
    assert_eq!(
        dec2["data"]["gap"]["decideApproval"]["state"], "COMPLETED",
        "idempotent decideApproval replay must remain COMPLETED: {dec2}"
    );

    // 3. Hybrid W3C VC v2.0 (Ed25519 + ML-DSA-65) receipt issuance, verification, tamper check, & PROV-O export.
    let rec_res = gw
        .execute_local(GapExecuteRequest {
            query: "{ __metaGraph { generation groupCount } }".to_owned(),
            include_receipt: true,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        rec_res.errors.is_empty(),
        "receipt execute errors: {:?}",
        rec_res.errors
    );
    let ext = rec_res.extensions.expect("extensions");
    let mut receipt_val = ext["executionReceipt"].clone();
    assert!(
        receipt_val.is_object(),
        "expected extensions.executionReceipt: {ext}"
    );
    let raw_receipt = serde_json::to_string(&receipt_val).expect("serialize receipt");
    let report = gw.receipts.verify_receipt_json(&raw_receipt, true, None);
    assert!(report.valid, "receipt must verify offline: {report:?}");
    assert!(report.classical_valid);
    assert_eq!(report.pqc_valid, Some(true));
    assert_eq!(report.anchor_valid, Some(true));

    if let Some(subj) = receipt_val
        .get_mut("credentialSubject")
        .and_then(Value::as_object_mut)
    {
        subj.insert("resultHash".to_owned(), json!("0".repeat(64)));
    }
    let tampered_raw = serde_json::to_string(&receipt_val).expect("serialize tampered receipt");
    let tampered_report = gw.receipts.verify_receipt_json(&tampered_raw, true, None);
    assert!(
        !tampered_report.valid,
        "tampered receipt MUST fail verification"
    );

    let provo = gw.receipts.export_provo_jsonld(10).expect("export prov-o");
    assert!(provo.get("@context").is_some());
    assert!(
        !provo["@graph"].as_array().is_none_or(Vec::is_empty),
        "expected non-empty PROV-O @graph: {provo}"
    );

    // 4. Snapshot hot-reload (unregister + re-register k8s branch) preserves INV-01 generations.
    let gen1 = gw.gateway().assembled().snapshot_handle.pin().generation;
    let gen2 = gw
        .gateway()
        .unregister_branch("k8s")
        .await
        .expect("unregister k8s branch");
    assert!(gen2 > gen1, "expected gen2 ({gen2}) > gen1 ({gen1})");
    let gen3 = gw
        .hot_reload_k8s_branch()
        .await
        .expect("hot_reload_k8s_branch");
    assert!(gen3 > gen2, "expected gen3 ({gen3}) > gen2 ({gen2})");
    assert_eq!(gw.status_summary().branch_count, 8);
}

#[tokio::test]
async fn start_instance_deserializes_integer_start_config_through_protobuf_wire() {
    let dir = TestDir::new("start-instance-proto-int");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    let variables = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({
            "config": {
                "profile": "../invalid-profile",
                "cpus": 8,
                "memory": 24,
                "disk": 80
            }
        }),
    )]);

    let res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation ColimastartInstance($input: JSON) {
                startInstance(input: $input) {
                    ok
                    data
                }
            }"#
            .to_owned(),
            variables,
            operation_name: Some("ColimastartInstance".to_owned()),
            ..GapExecuteRequest::default()
        })
        .await;

    assert!(
        !res.errors.is_empty(),
        "expected profile validation rejection after StartConfig deserialized cleanly, got data={:?}",
        res.data
    );
    let err_msgs: Vec<&str> = res.errors.iter().map(|e| e.message.as_str()).collect();
    let joined = err_msgs.join(" | ");
    assert!(
        !joined.contains("floating point") && !joined.contains("expected u32"),
        "StartConfig integer fields failed protobuf->JSON deserialization: {joined}"
    );
    assert!(
        !joined.contains("Invalid input payload"),
        "expected profile validation error rather than input deserialization error: {joined}"
    );
}

#[tokio::test]
async fn metagraph_reports_all_8_branches_and_321_operations() {
    let dir = TestDir::new("metagraph-321");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    let res = gw
        .execute_local(GapExecuteRequest {
            query: r#"{
                __metaGraph {
                    generation
                    groupCount
                    tokensEstimate
                    branches { id operationCount readOnlyCount mutatingCount }
                }
            }"#
            .to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;

    assert!(res.errors.is_empty(), "__metaGraph errors: {:?}", res.errors);
    let mg = &res.data.expect("__metaGraph data")["__metaGraph"];
    let branches = mg["branches"].as_array().expect("branches array");
    assert_eq!(branches.len(), 8, "expected 8 branches in __metaGraph");

    let system_branch = branches
        .iter()
        .find(|b| b["id"].as_str() == Some("system"))
        .expect("system branch in __metaGraph");
    assert_eq!(system_branch["operationCount"].as_u64(), Some(76));

    let total_ops: u64 = branches
        .iter()
        .map(|b| b["operationCount"].as_u64().expect("operationCount"))
        .sum();
    assert_eq!(
        total_ops, 321,
        "sum of branch operationCounts must equal 321 (status={:?})",
        gw.status_summary()
    );
    let summary = gw.status_summary();
    assert_eq!(summary.operation_count as u64, total_ops);
    assert_eq!(summary.read_only_count, 164, "read_only_count={summary:?}");
    assert_eq!(summary.mutating_count, 157, "mutating_count={summary:?}");
}

#[tokio::test]
async fn explain_plans_domain_query_and_identifies_builtin_metagraph() {
    let dir = TestDir::new("explain-contract");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    // 1. Domain query produces an execution plan touching `docker` with zero warnings.
    let domain_vars = serde_json::Map::from_iter([
        (
            "doc".to_owned(),
            json!("query LiveContainersSnapshot { containers(input: { all: true }) { ok data } }"),
        ),
        ("vars".to_owned(), json!({})),
    ]);
    let domain_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"query GapExplain($doc: String!, $vars: JSON) {
                gap {
                    explain(document: $doc, variables: $vars) {
                        plan
                        branchesTouched
                        estimatedCost
                        pushdowns
                        warnings
                    }
                }
            }"#
            .to_owned(),
            variables: domain_vars,
            operation_name: Some("GapExplain".to_owned()),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        domain_res.errors.is_empty(),
        "domain gap.explain errors: {:?}",
        domain_res.errors
    );
    let explain = &domain_res.data.expect("explain data")["gap"]["explain"];
    let touched = explain["branchesTouched"]
        .as_array()
        .expect("branchesTouched array");
    assert!(
        touched.iter().any(|b| b.as_str() == Some("docker")),
        "expected docker in branchesTouched: {explain}"
    );
    assert!(
        explain["estimatedCost"].as_u64().unwrap_or(0) >= 1,
        "expected estimatedCost >= 1: {explain}"
    );

    // 2. Built-in `__metaGraph` returns explicit GAP_UNSUPPORTED_FEATURE message matched by gapApi.explain.
    let builtin_vars = serde_json::Map::from_iter([
        (
            "doc".to_owned(),
            json!("query MetaGraphSummary { __metaGraph { generation groupCount } }"),
        ),
        ("vars".to_owned(), json!({})),
    ]);
    let builtin_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"query GapExplain($doc: String!, $vars: JSON) {
                gap {
                    explain(document: $doc, variables: $vars) {
                        branchesTouched
                    }
                }
            }"#
            .to_owned(),
            variables: builtin_vars,
            operation_name: Some("GapExplain".to_owned()),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        !builtin_res.errors.is_empty(),
        "expected built-in discovery notice error on __metaGraph explain"
    );
    assert!(
        builtin_res.errors[0]
            .message
            .contains("is not planned as a branch Fetch"),
        "unexpected explain error message: {}",
        builtin_res.errors[0].message
    );
}

#[tokio::test]
async fn execute_with_receipt_emits_v126_cost_generation_and_verified_vc() {
    let dir = TestDir::new("v126-receipt");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    let res = gw
        .execute_local(GapExecuteRequest {
            query: "query { gapStatus { ok data } }".to_owned(),
            include_receipt: true,
            ..GapExecuteRequest::default()
        })
        .await;

    assert!(res.errors.is_empty(), "execute errors: {:?}", res.errors);
    let ext = res.extensions.expect("extensions must be populated");
    assert!(
        ext["gap"]["cost"]["actual"].as_u64().is_some(),
        "expected extensions.gap.cost.actual: {ext}"
    );
    assert!(
        ext["gap"]["cost"]["planned"].as_u64().is_some(),
        "expected extensions.gap.cost.planned: {ext}"
    );
    assert!(
        ext["gap"]["generation"].as_u64().unwrap_or(0) >= 1,
        "expected extensions.gap.generation >= 1: {ext}"
    );

    let receipt = ext["executionReceipt"].clone();
    assert!(receipt.is_object(), "expected executionReceipt object: {ext}");
    let raw_receipt = serde_json::to_string(&receipt).expect("serialize executionReceipt");
    let report = gw.receipts.verify_receipt_json(&raw_receipt, true, None);
    assert!(report.valid, "executionReceipt must verify offline: {report:?}");
    assert_eq!(report.pqc_valid, Some(true));
}

#[tokio::test]
async fn http_web_graphql_contract_routes_queries_across_branches() {
    let dir = TestDir::new("http-branches");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;
    let app = build_router_with_gateway(gw).await;

    for (op_name, query) in [
        ("gapStatus", "query { gapStatus { ok data } }"),
        ("tlsTrustStatus", "query { tlsTrustStatus { ok data } }"),
        ("instances", "query { instances { ok data } }"),
        ("aiConversations", "query { aiConversations { ok data } }"),
        ("securityRulePack", "query { securityRulePack { ok data } }"),
        ("localDomainsStatus", "query { localDomainsStatus { ok data } }"),
    ] {
        let (st, resp) = post_graphql_http(&app, "agent-tok", &json!({ "query": query })).await;
        assert_eq!(st, StatusCode::OK, "HTTP status for {op_name}");
        assert!(
            resp["errors"].as_array().is_none_or(Vec::is_empty),
            "GraphQL errors for {op_name}: {resp}"
        );
        assert_eq!(
            resp["data"][op_name]["ok"], true,
            "expected ok=true for {op_name}: {resp}"
        );
        assert!(
            resp["extensions"]["gap"]["cost"]["actual"].is_number(),
            "expected extensions.gap.cost.actual for {op_name}: {resp}"
        );
    }
}

#[cfg(unix)]
struct ShortIpcDir(PathBuf);

#[cfg(unix)]
impl ShortIpcDir {
    fn new() -> Self {
        let short_id = &uuid::Uuid::now_v7().simple().to_string()[..8];
        let dir = PathBuf::from("/tmp").join(format!("cui-ipc-{short_id}"));
        std::fs::create_dir_all(&dir).expect("create short ipc test dir");
        Self(dir)
    }
}

#[cfg(unix)]
impl Drop for ShortIpcDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn local_ipc_uds_roundtrip_and_teardown() {
    let dir = ShortIpcDir::new();
    let gw = build_gateway_for_test(&dir.0, &[("agent", "agent-tok")], false)
        .await
        .expect("build isolated ColimaGapGateway for UDS");

    let enabled_modes = gw
        .enable_local_ipc(true, None)
        .await
        .expect("enable local_ipc UDS listener");
    assert!(
        enabled_modes.local_ipc.enabled,
        "local_ipc must be active: {enabled_modes:?}"
    );

    let sock = gw.ipc_socket_path();
    assert!(
        sock.exists(),
        "expected UDS socket file at {}",
        sock.display()
    );

    let mut client = gap_server::local_ipc::LocalIpcClient::connect_unix(&sock)
        .await
        .expect("connect LocalIpcClient over Unix socket");
    let frame = serde_json::to_string(&json!({
        "query": "query { gapStatus { ok data } }",
        "authorization": "Bearer agent-tok"
    }))
    .expect("serialize UDS request frame");
    let resp = client
        .execute_raw_json(&frame)
        .await
        .expect("execute GraphQL over UDS IPC");

    assert!(resp.errors.is_empty(), "UDS errors: {:?}", resp.errors);
    let data = resp.data.expect("UDS data payload");
    assert_eq!(data["gapStatus"]["ok"], true);
    assert_eq!(
        data["gapStatus"]["data"]["protocolVersion"], "2.2.0",
        "unexpected UDS gapStatus: {data}"
    );

    // 2. Verify GAPB v1 binary Protobuf framing + pipelined requests (`GAP v2.2.0`)
    // on a dedicated persistent GAPB connection (protocol is auto-detected per connection
    // on the initial 4-byte `b"GAPB"` header).
    drop(client);
    let mut bin_client = gap_server::local_ipc::LocalIpcClient::connect_unix(&sock)
        .await
        .expect("connect dedicated GAPB LocalIpcClient over Unix socket");
    let mut bin_headers = vec![gap_server::proto_wire::GapWireHeader {
        key: "authorization".to_owned(),
        value: "Bearer agent-tok".to_owned(),
    }];
    let bin_req = gap_core::traits::GraphqlRequest {
        query: Some("query { gapStatus { ok data } }".to_owned()),
        operation_name: None,
        variables: serde_json::Map::new(),
        extensions: serde_json::Map::new(),
    };
    let bin_resp = bin_client
        .execute_binary_with_headers(&bin_req, bin_headers.clone(), None)
        .await
        .expect("execute GAPB v1 binary request over UDS IPC");
    assert!(bin_resp.errors.is_empty(), "GAPB errors: {:?}", bin_resp.errors);
    assert_eq!(
        bin_resp.data.as_ref().unwrap()["gapStatus"]["data"]["ipcFraming"],
        "gapb-v1+ndjson"
    );

    let pipe_reqs = vec![
        (
            gap_core::traits::GraphqlRequest {
                query: Some("query { __metaGraph { generation } }".to_owned()),
                operation_name: None,
                variables: serde_json::Map::new(),
                extensions: serde_json::Map::new(),
            },
            bin_headers.clone(),
        ),
        (bin_req, std::mem::take(&mut bin_headers)),
    ];
    let pipe_resps = bin_client
        .execute_binary_pipelined(pipe_reqs)
        .await
        .expect("execute pipelined GAPB requests over UDS IPC");
    assert_eq!(pipe_resps.len(), 2);
    assert!(pipe_resps.iter().all(|r| r.errors.is_empty()));

    drop(bin_client);
    let disabled_modes = gw
        .enable_local_ipc(false, None)
        .await
        .expect("disable local_ipc UDS listener");
    assert!(!disabled_modes.local_ipc.enabled);
    assert!(
        !sock.exists(),
        "socket file {} should be unlinked after disable",
        sock.display()
    );
}

#[tokio::test]
async fn snapshot_cache_warm_hit_and_tamper_fail_closed() {
    let dir = TestDir::new("snapcache");

    let (first_hash, entry_path) = {
        let gw1 = ColimaGapGateway::build_with_options_and_cache(
            &dir.0,
            &[("agent", "agent-tok")],
            false,
            false,
            Some("http://127.0.0.1:11420"),
        )
        .await
        .expect("build gw1");
        let summary1 = gw1.status_summary();
        assert!(
            !summary1.snapshot_cache_hit,
            "first boot should populate cold SnapshotCache"
        );
        (
            summary1.branch_set_hash,
            gw1.gateway().snapshot_cache_status().entry_path.clone(),
        )
    };

    {
        let gw2 = ColimaGapGateway::build_with_options_and_cache(
            &dir.0,
            &[("agent", "agent-tok")],
            false,
            false,
            Some("http://127.0.0.1:11420"),
        )
        .await
        .expect("build gw2");
        let summary2 = gw2.status_summary();
        assert!(
            summary2.snapshot_cache_hit,
            "second boot in same state dir should hit warm SnapshotCache"
        );
        assert_eq!(summary2.branch_set_hash, first_hash);
    }

    assert!(
        entry_path.exists(),
        "expected SnapshotCache file at {}",
        entry_path.display()
    );
    std::fs::write(&entry_path, b"corrupted-snapshot-cache").expect("tamper cache file");

    let gw3 = ColimaGapGateway::build_with_options_and_cache(
        &dir.0,
        &[("agent", "agent-tok")],
        false,
        false,
        Some("http://127.0.0.1:11420"),
    )
    .await
    .expect("gw3 must rebuild cleanly after cache tamper");
    let summary3 = gw3.status_summary();
    assert!(
        !summary3.snapshot_cache_hit,
        "tampered SnapshotCache must fail-closed and trigger cold rebuild"
    );
    assert_eq!(summary3.branch_count, 8);
    assert_eq!(summary3.operation_count, 321);
}

#[tokio::test]
async fn response_cache_http_hit_and_mutation_invalidation() {
    let dir = TestDir::new("respcache");
    let gw = build_gateway_for_test_with_cache(&dir.0, &[("agent", "agent-tok")], false, true)
        .await
        .expect("build gateway with ResponseCache enabled");
    let summary = gw.status_summary();
    assert!(summary.response_cache_enabled);
    assert!(summary.operation_cache_enabled);
    assert!(summary.pre_parse_response_cache);
    assert_eq!(summary.ipc_framing, "gapb-v1+ndjson");

    let app = build_router_with_gateway(Arc::clone(&gw)).await;
    let query_payload = json!({ "query": "query { gapStatus { ok data } }" });

    let (st1, r1) = post_graphql_http(&app, "agent-tok", &query_payload).await;
    assert_eq!(st1, StatusCode::OK);
    assert!(r1["errors"].as_array().is_none_or(Vec::is_empty), "{r1}");
    let stats1 = gw.gateway().assembled().response_cache.stats();
    assert!(
        stats1.misses >= 1,
        "first HTTP query must record cache miss: {stats1:?}"
    );

    let (st2, r2) = post_graphql_http(&app, "agent-tok", &query_payload).await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(r2["data"], r1["data"]);
    let stats2 = gw.gateway().assembled().response_cache.stats();
    assert!(
        stats2.hits > stats1.hits,
        "second identical HTTP query must hit ResponseCache (before={stats1:?}, after={stats2:?})"
    );

    // Executing a mutation against `system` branch must invalidate cached `system` entries.
    let (mst, mresp) = post_graphql_http(
        &app,
        "agent-tok",
        &json!({
            "query": r#"mutation { setSetting(input: { key: "gap_rc_test", value: "1" }) { ok data } }"#
        }),
    )
    .await;
    assert_eq!(mst, StatusCode::OK);
    assert_eq!(mresp["data"]["setSetting"]["ok"], true, "{mresp}");

    let (st3, r3) = post_graphql_http(&app, "agent-tok", &query_payload).await;
    assert_eq!(st3, StatusCode::OK);
    assert_eq!(r3["data"]["gapStatus"]["ok"], true);
    let stats3 = gw.gateway().assembled().response_cache.stats();
    assert!(
        stats3.misses > stats2.misses,
        "query after branch mutation must miss invalidated ResponseCache (before={stats2:?}, after={stats3:?})"
    );
}

#[tokio::test]
async fn lan_qr_pairing_lifecycle_t2_promote_t1_and_revoke() {
    let dir_a = TestDir::new("lan-a");
    let dir_b = TestDir::new("lan-b");

    let gw_a = Arc::new(
        ColimaGapGateway::build_with_options_and_cache(
            &dir_a.0,
            &[("agent", "agent-a")],
            false,
            false,
            Some("http://127.0.0.1:11420"),
        )
        .await
        .expect("build gw_a"),
    );
    gw_a.bind_self();
    let gw_b = Arc::new(
        ColimaGapGateway::build_with_options_and_cache(
            &dir_b.0,
            &[("agent", "agent-b")],
            false,
            false,
            Some("http://127.0.0.1:11421"),
        )
        .await
        .expect("build gw_b"),
    );
    gw_b.bind_self();

    let id_a = gw_a.lan_identity_summary().expect("id_a");
    let id_b = gw_b.lan_identity_summary().expect("id_b");
    assert!(!id_a["nodeId"].as_str().unwrap_or_default().is_empty());
    assert!(!id_a["fingerprint"].as_str().unwrap_or_default().is_empty());
    let pk_b = id_b["publicKey"].as_str().expect("pk_b").to_owned();

    let qr = gw_a
        .lan_issue_qr("lan+pqc://127.0.0.1:4443", &pk_b, 300_000)
        .expect("issue QR token");
    let qr_uri = qr["qrUri"].as_str().expect("qrUri");
    assert!(
        qr_uri.starts_with("gap-pair://v1/"),
        "unexpected qrUri: {qr_uri}"
    );

    let accepted = gw_b
        .lan_accept_qr(qr_uri, Some("127.0.0.1"))
        .expect("accept QR on gw_b");
    let peer_id = accepted["peerId"].as_str().expect("peerId").to_owned();
    assert_eq!(accepted["trustTier"], "T2", "{accepted}");
    assert_eq!(gw_b.lan_list_peers().as_array().map(Vec::len), Some(1));

    let promoted = gw_b.lan_promote_peer(&peer_id).expect("promote peer to T1");
    assert_eq!(promoted["trustTier"], "T1", "{promoted}");

    // Verify GraphQL `system` branch v1.4.1 ops work end-to-end.
    for (op, q) in [
        ("gapTransportStatus", "query { gapTransportStatus { ok data } }"),
        ("gapLanIdentity", "query { gapLanIdentity { ok data } }"),
    ] {
        let res = gw_b
            .execute_local(GapExecuteRequest {
                query: q.to_owned(),
                ..GapExecuteRequest::default()
            })
            .await;
        assert!(res.errors.is_empty(), "{op} errors: {:?}", res.errors);
        assert_eq!(res.data.unwrap()[op]["ok"], true);
    }

    let revoked = gw_b.lan_revoke_peer(&peer_id).expect("revoke peer");
    assert_eq!(revoked["revoked"], true, "{revoked}");
    assert_eq!(gw_b.lan_list_peers().as_array().map(Vec::len), Some(0));
}

#[tokio::test]
async fn sandbox_git_workspace_diff_patch_apply_and_remove_lifecycle() {
    use colima_ui_lib::commands::sandbox::sandbox_remove;

    let dir = TestDir::new("sandbox-lifecycle");
    let repo_dir = dir.0.join("repo");
    std::fs::create_dir_all(&repo_dir).expect("create repo dir");
    let repo_canon = std::fs::canonicalize(&repo_dir).expect("canonicalize repo");
    std::fs::write(repo_canon.join("README.md"), "# initial\n").expect("write initial README");

    let repo_str = repo_canon.to_string_lossy().into_owned();
    for args in [
        vec!["-C", repo_str.as_str(), "init", "-q"],
        vec![
            "-C",
            repo_str.as_str(),
            "-c",
            "core.hooksPath=/dev/null",
            "add",
            "README.md",
        ],
        vec![
            "-C",
            repo_str.as_str(),
            "-c",
            "user.name=Gap Tester",
            "-c",
            "user.email=tester@colima.local",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-q",
            "-m",
            "initial",
        ],
    ] {
        let out = std::process::Command::new("git")
            .args(&args)
            .output()
            .expect("run git init/commit");
        assert!(out.status.success(), "git setup failed: {:?}", out);
    }

    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    // 1. Query sandboxBranches via GraphQL.
    let branches_vars = serde_json::Map::from_iter([("input".to_owned(), json!({ "repo": repo_str }))]);
    let branches_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"query SandboxBranches($input: JSON) { sandboxBranches(input: $input) { ok data } }"#
                .to_owned(),
            variables: branches_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(branches_res.errors.is_empty(), "sandboxBranches errors: {:?}", branches_res.errors);
    let branch_arr = branches_res.data.as_ref().unwrap()["sandboxBranches"]["data"]
        .as_array()
        .expect("branches array");
    assert!(!branch_arr.is_empty(), "expected >= 1 branch in {branch_arr:?}");

    // 2. Create workspace-only sandbox via GraphQL.
    let create_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({
            "name": "int-lifecycle",
            "repo": repo_str,
            "workspaceOnly": true
        }),
    )]);
    let create_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation SandboxCreate($input: JSON) { sandboxCreate(input: $input) { ok data } }"#
                .to_owned(),
            variables: create_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(create_res.errors.is_empty(), "sandboxCreate errors: {:?}", create_res.errors);
    let created = &create_res.data.as_ref().unwrap()["sandboxCreate"]["data"];
    let sb_id = created["id"].as_str().expect("sandbox id").to_owned();
    let ws_path = PathBuf::from(created["workspacePath"].as_str().expect("workspacePath"));
    assert!(ws_path.is_dir(), "workspace dir should exist");

    // Mutate workspace files without touching host repo.
    std::fs::write(ws_path.join("README.md"), "# initial\nupdated-via-gap\n").expect("modify README");
    std::fs::write(ws_path.join("ADDED.txt"), "added file\n").expect("create ADDED.txt");

    let id_vars = || serde_json::Map::from_iter([("input".to_owned(), json!({ "id": sb_id }))]);

    // 3. sandboxDiff & sandboxExportPatch.
    let diff_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"query SandboxDiff($input: JSON) { sandboxDiff(input: $input) { ok data } }"#.to_owned(),
            variables: id_vars(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(diff_res.errors.is_empty(), "sandboxDiff errors: {:?}", diff_res.errors);
    let diff_data = &diff_res.data.as_ref().unwrap()["sandboxDiff"]["data"];
    assert_eq!(diff_data["filesChanged"].as_f64(), Some(2.0), "{diff_data}");
    assert!(diff_data["diff"].as_str().unwrap_or("").contains("updated-via-gap"));

    let export_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation SandboxExport($input: JSON) { sandboxExportPatch(input: $input) { ok data } }"#
                .to_owned(),
            variables: id_vars(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(export_res.errors.is_empty(), "sandboxExportPatch errors: {:?}", export_res.errors);
    let export_data = &export_res.data.as_ref().unwrap()["sandboxExportPatch"]["data"];
    assert_eq!(export_data["filesChanged"].as_f64(), Some(2.0));
    assert_eq!(export_data["sha256"].as_str().unwrap_or("").len(), 64);

    // 4. Dry-run apply leaves host repo untouched; live apply patches host repo.
    let dry_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({ "id": sb_id, "dryRun": true }),
    )]);
    let dry_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation SandboxApplyDry($input: JSON) { sandboxApplyPatch(input: $input) { ok data } }"#
                .to_owned(),
            variables: dry_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(dry_res.errors.is_empty(), "dry sandboxApplyPatch errors: {:?}", dry_res.errors);
    let dry_data = &dry_res.data.as_ref().unwrap()["sandboxApplyPatch"]["data"];
    assert_eq!(dry_data["canApply"], true, "{dry_data}");
    assert_eq!(dry_data["applied"], false, "{dry_data}");
    assert!(!repo_canon.join("ADDED.txt").exists());

    let apply_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({ "id": sb_id, "dryRun": false }),
    )]);
    let apply_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation SandboxApplyLive($input: JSON) { sandboxApplyPatch(input: $input) { ok data } }"#
                .to_owned(),
            variables: apply_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(apply_res.errors.is_empty(), "live sandboxApplyPatch errors: {:?}", apply_res.errors);
    let apply_data = &apply_res.data.as_ref().unwrap()["sandboxApplyPatch"]["data"];
    assert_eq!(apply_data["applied"], true, "{apply_data}");
    assert!(repo_canon.join("ADDED.txt").is_file());
    assert!(
        std::fs::read_to_string(repo_canon.join("README.md"))
            .unwrap()
            .contains("updated-via-gap")
    );

    // 5. sandboxMcpConfig.
    let mcp_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({ "scope": "sandbox", "target": sb_id }),
    )]);
    let mcp_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"query SandboxMcp($input: JSON) { sandboxMcpConfig(input: $input) { ok data } }"#
                .to_owned(),
            variables: mcp_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(mcp_res.errors.is_empty(), "sandboxMcpConfig errors: {:?}", mcp_res.errors);
    let mcp_args = mcp_res.data.as_ref().unwrap()["sandboxMcpConfig"]["data"]["args"]
        .as_array()
        .expect("mcp args");
    assert_eq!(mcp_args, &vec![json!("sandbox"), json!("mcp"), json!("--sandbox"), json!(sb_id)]);

    // 6. sandboxRemove via GraphQL cleans workspace directory (fallback remove ensures TestDir cleanliness).
    let rm_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation SandboxRemove($input: JSON) { sandboxRemove(input: $input) { ok data } }"#
                .to_owned(),
            variables: id_vars(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(rm_res.errors.is_empty(), "sandboxRemove errors: {:?}", rm_res.errors);
    assert_eq!(rm_res.data.as_ref().unwrap()["sandboxRemove"]["data"]["removed"], true);
    assert!(!ws_path.exists());
    let _ = sandbox_remove(&sb_id).await;
}

#[tokio::test]
async fn scoped_sandbox_mcp_enforces_strict_isolation() {
    use colima_ui_lib::commands::sandbox::{
        handle_scoped_mcp_request, sandbox_create, sandbox_remove, ScopedSandboxMcpScope,
    };

    let dir = TestDir::new("scoped-mcp-isolation");
    let repo_a = dir.0.join("repo-a");
    let repo_b = dir.0.join("repo-b");
    std::fs::create_dir_all(&repo_a).expect("create repo_a");
    std::fs::create_dir_all(&repo_b).expect("create repo_b");
    let repo_a_canon = std::fs::canonicalize(&repo_a).expect("canon repo_a");
    let repo_b_canon = std::fs::canonicalize(&repo_b).expect("canon repo_b");

    for r in [&repo_a_canon, &repo_b_canon] {
        std::fs::write(r.join("main.txt"), "seed\n").expect("seed file");
        let r_str = r.to_string_lossy().into_owned();
        for args in [
            vec!["-C", r_str.as_str(), "init", "-q"],
            vec!["-C", r_str.as_str(), "-c", "core.hooksPath=/dev/null", "add", "main.txt"],
            vec![
                "-C",
                r_str.as_str(),
                "-c",
                "user.name=Gap Tester",
                "-c",
                "user.email=tester@colima.local",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "-q",
                "-m",
                "init",
            ],
        ] {
            let out = std::process::Command::new("git")
                .args(&args)
                .output()
                .expect("git init");
            assert!(out.status.success(), "git setup failed: {:?}", out);
        }
    }

    let sb_a = sandbox_create(
        "scope-sb-a".to_owned(),
        repo_a_canon.to_string_lossy().into_owned(),
        None,
        None,
        false,
        true,
    )
    .await
    .expect("create sb_a");
    let sb_b = sandbox_create(
        "scope-sb-b".to_owned(),
        repo_b_canon.to_string_lossy().into_owned(),
        None,
        None,
        false,
        true,
    )
    .await
    .expect("create sb_b");

    let scope_sb = ScopedSandboxMcpScope::Sandbox(sb_a.id.clone());
    let tools_list = handle_scoped_mcp_request(
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        &scope_sb,
    )
    .await
    .expect("tools/list");
    let tools = tools_list["result"]["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 5, "unexpected scoped tools list: {tools:?}");

    let list_a = handle_scoped_mcp_request(
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"sandbox_list","arguments":{}}}),
        &scope_sb,
    )
    .await
    .expect("sandbox_list");
    let items_a = list_a["result"]["structuredContent"]
        .as_array()
        .expect("structuredContent array");
    assert!(items_a.iter().any(|item| item["id"] == sb_a.id));
    assert!(!items_a.iter().any(|item| item["id"] == sb_b.id));

    let cross_sb = handle_scoped_mcp_request(
        &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"sandbox_diff","arguments":{"id":sb_b.id}}}),
        &scope_sb,
    )
    .await
    .expect("cross sandbox call");
    assert_eq!(cross_sb["error"]["code"], -32602, "{cross_sb}");

    let scope_repo = ScopedSandboxMcpScope::Repo(repo_a_canon.clone());
    let list_repo = handle_scoped_mcp_request(
        &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"sandbox_list","arguments":{}}}),
        &scope_repo,
    )
    .await
    .expect("repo scoped list");
    let items_repo = list_repo["result"]["structuredContent"]
        .as_array()
        .expect("repo structuredContent");
    assert!(items_repo.iter().any(|item| item["id"] == sb_a.id));
    assert!(!items_repo.iter().any(|item| item["id"] == sb_b.id));

    let cross_repo = handle_scoped_mcp_request(
        &json!({
            "jsonrpc":"2.0",
            "id":5,
            "method":"tools/call",
            "params":{
                "name":"sandbox_apply_patch",
                "arguments":{
                    "id": sb_a.id,
                    "repo": repo_b_canon.to_string_lossy(),
                    "dryRun": true
                }
            }
        }),
        &scope_repo,
    )
    .await
    .expect("cross repo apply");
    assert_eq!(cross_repo["error"]["code"], -32602, "{cross_repo}");

    let _ = sandbox_remove(&sb_a.id).await;
    let _ = sandbox_remove(&sb_b.id).await;
}

#[tokio::test]
async fn registry_presets_proxy_and_cli_install_status_via_graphql() {
    let dir = TestDir::new("registry-cli");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    // 1. registryPresets returns 22 curated presets.
    let presets_res = gw
        .execute_local(GapExecuteRequest {
            query: "query { registryPresets { ok data } }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(presets_res.errors.is_empty(), "registryPresets errors: {:?}", presets_res.errors);
    let presets = presets_res.data.as_ref().unwrap()["registryPresets"]["data"]
        .as_array()
        .expect("presets array");
    assert_eq!(presets.len(), 22, "expected 22 registry presets");

    // 2. registryProxySet rejects embedded credentials (user:pass@).
    let bad_proxy_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({
            "mode": "manual",
            "httpProxy": "http://user:pass@proxy.local:8080"
        }),
    )]);
    let bad_proxy_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation BadProxy($input: JSON) { registryProxySet(input: $input) { ok data } }"#
                .to_owned(),
            variables: bad_proxy_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        !bad_proxy_res.errors.is_empty(),
        "embedded credentials in proxy URL must fail closed"
    );

    // 3. Valid manual proxy persists and can be read via registryProxyGet.
    let set_proxy_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({
            "mode": "manual",
            "httpProxy": "http://proxy.local:8080",
            "httpsProxy": "https://proxy.local:8443",
            "noProxy": "localhost,127.0.0.1"
        }),
    )]);
    let set_proxy_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation SetProxy($input: JSON) { registryProxySet(input: $input) { ok data } }"#
                .to_owned(),
            variables: set_proxy_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(set_proxy_res.errors.is_empty(), "registryProxySet errors: {:?}", set_proxy_res.errors);
    assert_eq!(
        set_proxy_res.data.as_ref().unwrap()["registryProxySet"]["data"]["mode"],
        "manual"
    );

    let get_proxy_res = gw
        .execute_local(GapExecuteRequest {
            query: "query { registryProxyGet { ok data } }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(get_proxy_res.errors.is_empty());
    let proxy_data = &get_proxy_res.data.as_ref().unwrap()["registryProxyGet"]["data"];
    assert_eq!(proxy_data["mode"], "manual");
    assert_eq!(proxy_data["httpProxy"], "http://proxy.local:8080");

    // Restore inherited mode so KB setting stays clean.
    let reset_proxy_vars = serde_json::Map::from_iter([("input".to_owned(), json!({ "mode": "inherited" }))]);
    let reset_proxy = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation ResetProxy($input: JSON) { registryProxySet(input: $input) { ok data } }"#
                .to_owned(),
            variables: reset_proxy_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(reset_proxy.errors.is_empty());

    // 4. registryLogin / registryList / registryLogout round-trip in isolated test mode (never leaks secret).
    let login_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({
            "server": "ghcr.io",
            "username": "int-tester",
            "password": "ghp_secret_int_token_do_not_leak"
        }),
    )]);
    let login_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation RegLogin($input: JSON) { registryLogin(input: $input) { ok data } }"#
                .to_owned(),
            variables: login_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(login_res.errors.is_empty(), "registryLogin errors: {:?}", login_res.errors);
    let login_data = &login_res.data.as_ref().unwrap()["registryLogin"]["data"];
    assert_eq!(login_data["server"], "ghcr.io");
    assert_eq!(login_data["storedInKeychain"], true);
    assert_eq!(login_data["hasDockerAuth"], true);

    let list_res = gw
        .execute_local(GapExecuteRequest {
            query: "query { registryList { ok data } }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(list_res.errors.is_empty(), "registryList errors: {:?}", list_res.errors);
    let list_json = serde_json::to_string(&list_res.data).expect("serialize registryList");
    assert!(list_json.contains("ghcr.io"));
    assert!(
        !list_json.contains("ghp_secret_int_token_do_not_leak"),
        "registryList must never leak secret password/token"
    );

    let logout_vars = serde_json::Map::from_iter([("input".to_owned(), json!({ "server": "ghcr.io" }))]);
    let logout_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation RegLogout($input: JSON) { registryLogout(input: $input) { ok data } }"#
                .to_owned(),
            variables: logout_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(logout_res.errors.is_empty(), "registryLogout errors: {:?}", logout_res.errors);
    assert_eq!(
        logout_res.data.as_ref().unwrap()["registryLogout"]["data"]["loggedOut"],
        true
    );

    // 5. cliInstallStatus returns safe status payload without mutating system paths.
    let cli_res = gw
        .execute_local(GapExecuteRequest {
            query: "query { cliInstallStatus { ok data } }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(cli_res.errors.is_empty(), "cliInstallStatus errors: {:?}", cli_res.errors);
    let cli_data = &cli_res.data.as_ref().unwrap()["cliInstallStatus"]["data"];
    assert!(cli_data["targetPath"].as_str().is_some_and(|s| s.ends_with("cui")));
    assert!(cli_data["manualCommand"].as_str().is_some_and(|s| s.contains("ln -sf")));
}

#[tokio::test]
async fn buildx_and_image_inspect_validation_over_graphql() {
    let dir = TestDir::new("buildx-img-val");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    // 1. buildxRemove("default") MUST fail closed (protects built-in builder).
    let rm_default_vars = serde_json::Map::from_iter([("input".to_owned(), json!({ "name": "default" }))]);
    let rm_default = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation RmDefault($input: JSON) { buildxRemove(input: $input) { ok data } }"#
                .to_owned(),
            variables: rm_default_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        !rm_default.errors.is_empty(),
        "removing protected default Buildx builder must fail closed"
    );

    // 2. buildxCreate rejects invalid driver & flag injection before invoking docker.
    let bad_driver_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({ "name": "ok-name", "driver": "evil-driver" }),
    )]);
    let bad_driver = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation BadDriver($input: JSON) { buildxCreate(input: $input) { ok data } }"#
                .to_owned(),
            variables: bad_driver_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(!bad_driver.errors.is_empty(), "invalid Buildx driver must be rejected");

    let flag_name_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({ "name": "--help", "driver": "docker-container" }),
    )]);
    let flag_name = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation FlagName($input: JSON) { buildxCreate(input: $input) { ok data } }"#
                .to_owned(),
            variables: flag_name_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(!flag_name.errors.is_empty(), "flag-like Buildx builder name must be rejected");

    // 3. imageFsBrowse rejects invalid image refs and shell metacharacters in paths before touching Docker.
    let bad_img_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({ "image": "../escape:latest", "path": "/etc" }),
    )]);
    let bad_img = gw
        .execute_local(GapExecuteRequest {
            query: r#"query BadImg($input: JSON) { imageFsBrowse(input: $input) { ok data } }"#
                .to_owned(),
            variables: bad_img_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(!bad_img.errors.is_empty(), "invalid image ref must be rejected");

    let bad_path_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({ "image": "nginx:alpine", "path": "/etc;rm -rf /" }),
    )]);
    let bad_path = gw
        .execute_local(GapExecuteRequest {
            query: r#"query BadPath($input: JSON) { imageFsBrowse(input: $input) { ok data } }"#
                .to_owned(),
            variables: bad_path_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(!bad_path.errors.is_empty(), "shell metacharacters in imageFsBrowse path must be rejected");
}

#[tokio::test]
async fn k8s_workload_migrate_and_routes_validation_over_graphql() {
    let dir = TestDir::new("k8s-mig-val");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    // 1. Disallowed resource kinds like Secret or ClusterRole must be rejected before running kubectl.
    for kind in ["secret", "clusterrole"] {
        let vars = serde_json::Map::from_iter([(
            "input".to_owned(),
            json!({ "kind": kind, "namespace": "default", "name": "demo" }),
        )]);
        let res = gw
            .execute_local(GapExecuteRequest {
                query: r#"query BadExport($input: JSON) { k8sWorkloadExport(input: $input) { ok data } }"#
                    .to_owned(),
                variables: vars,
                ..GapExecuteRequest::default()
            })
            .await;
        assert!(
            !res.errors.is_empty(),
            "workload export for sensitive kind `{kind}` must be rejected"
        );
    }

    // 2. Flag-like kubeconfig context injection must be rejected on k8sWorkloadMigrate.
    let bad_ctx_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({
            "kind": "deployment",
            "sourceNamespace": "default",
            "name": "web",
            "targetContext": "--kubeconfig=/etc/passwd",
            "dryRun": true
        }),
    )]);
    let bad_ctx = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation BadCtx($input: JSON) { k8sWorkloadMigrate(input: $input) { ok data } }"#
                .to_owned(),
            variables: bad_ctx_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(!bad_ctx.errors.is_empty(), "flag-like targetContext must be rejected");

    // 3. k8sRoutes rejects invalid namespaces cleanly.
    let bad_ns_vars = serde_json::Map::from_iter([(
        "input".to_owned(),
        json!({ "namespace": "../invalid ns" }),
    )]);
    let bad_ns = gw
        .execute_local(GapExecuteRequest {
            query: r#"query BadRoutesNs($input: JSON) { k8sRoutes(input: $input) { ok data } }"#
                .to_owned(),
            variables: bad_ns_vars,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(!bad_ns.errors.is_empty(), "invalid namespace in k8sRoutes must be rejected");
}

#[tokio::test]
async fn declarative_extensions_and_interactive_labs_over_graphql() {
    let dir = TestDir::new("ext-labs-http");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;
    let app = build_router_with_gateway(Arc::clone(&gw)).await;

    // 1. Query extensionsList (3 curated built-in packs).
    let (st_list, body_list) = post_graphql_http(
        &app,
        "agent-tok",
        &json!({ "query": "{ extensionsList { ok data } }" }),
    )
    .await;
    assert_eq!(st_list, StatusCode::OK);
    let list = body_list["data"]["extensionsList"]["data"]
        .as_array()
        .expect("extensionsList array");
    assert_eq!(list.len(), 3, "expected 3 built-in packs: {body_list}");

    // 2. extensionValidate rejects privileged denylist & GraphQL injection manifests cleanly.
    let (st_val_bad, body_val_bad) = post_graphql_http(
        &app,
        "agent-tok",
        &json!({
            "query": "query ($input: JSON) { extensionValidate(input: $input) { ok data } }",
            "variables": {
                "input": {
                    "manifest": "id: evil-pack\nname: Evil\nactions:\n  - id: exec\n    label: Exec\n    kind: query\n    gapOp: sandboxExecute\n"
                }
            }
        }),
    )
    .await;
    assert_eq!(st_val_bad, StatusCode::OK);
    assert_eq!(body_val_bad["data"]["extensionValidate"]["data"]["valid"], false);

    let (st_val_inj, body_val_inj) = post_graphql_http(
        &app,
        "agent-tok",
        &json!({
            "query": "query ($input: JSON) { extensionValidate(input: $input) { ok data } }",
            "variables": {
                "input": {
                    "manifest": "id: inj-pack\nname: Inj\nactions:\n  - id: bad\n    label: Bad\n    kind: query\n    gapOp: \"containers { ok }\"\n"
                }
            }
        }),
    )
    .await;
    assert_eq!(st_val_inj, StatusCode::OK);
    assert_eq!(body_val_inj["data"]["extensionValidate"]["data"]["valid"], false);

    // 3. extensionRunAction executes safe query gap-audit-pack / gateway-status with receipt.
    let (st_run, body_run) = post_graphql_http(
        &app,
        "agent-tok",
        &json!({
            "query": "mutation ($input: JSON) { extensionRunAction(input: $input) { ok data } }",
            "variables": {
                "input": {
                    "id": "gap-audit-pack",
                    "actionId": "gateway-status"
                }
            }
        }),
    )
    .await;
    assert_eq!(st_run, StatusCode::OK);
    let run_res = &body_run["data"]["extensionRunAction"]["data"];
    assert_eq!(run_res["ok"], true, "extensionRunAction failed: {body_run}");
    assert_eq!(run_res["data"]["protocolVersion"], "2.2.0");
    assert_eq!(
        run_res["data"]["operationCount"]
            .as_u64()
            .or_else(|| run_res["data"]["operationCount"].as_f64().map(|f| f as u64)),
        Some(321)
    );
    assert!(
        run_res["receiptId"].as_str().is_some_and(|s| !s.is_empty()),
        "expected execution receipt id on extensionRunAction: {body_run}"
    );

    // 4. Interactive Labs: labsList (5 labs), verify lab-gap-pqc / check-gap-supergraph, then reset.
    let (st_labs, body_labs) = post_graphql_http(
        &app,
        "agent-tok",
        &json!({ "query": "{ labsList { ok data } }" }),
    )
    .await;
    assert_eq!(st_labs, StatusCode::OK);
    let labs = body_labs["data"]["labsList"]["data"]
        .as_array()
        .expect("labsList array");
    assert_eq!(labs.len(), 5, "expected 5 interactive labs: {body_labs}");

    let (st_ver, body_ver) = post_graphql_http(
        &app,
        "agent-tok",
        &json!({
            "query": "mutation ($input: JSON) { labVerifyStep(input: $input) { ok data } }",
            "variables": {
                "input": {
                    "labId": "lab-gap-pqc",
                    "stepId": "check-gap-supergraph"
                }
            }
        }),
    )
    .await;
    assert_eq!(st_ver, StatusCode::OK);
    assert_eq!(
        body_ver["data"]["labVerifyStep"]["data"]["passed"], true,
        "expected check-gap-supergraph to pass: {body_ver}"
    );

    let (st_rst, body_rst) = post_graphql_http(
        &app,
        "agent-tok",
        &json!({
            "query": "mutation ($input: JSON) { labReset(input: $input) { ok data } }",
            "variables": { "input": { "labId": "lab-gap-pqc" } }
        }),
    )
    .await;
    assert_eq!(st_rst, StatusCode::OK);
    assert_eq!(
        body_rst["data"]["labReset"]["data"]["completedSteps"]
            .as_u64()
            .or_else(|| {
                body_rst["data"]["labReset"]["data"]["completedSteps"]
                    .as_f64()
                    .map(|f| f as u64)
            }),
        Some(0),
        "expected labReset to clear completedSteps: {body_rst}"
    );
}

#[tokio::test]
async fn v15_cua_hot_mount_kill_switch_and_router_v2_validation() {
    let dir = TestDir::new("v15-cua-router");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    // 1. Default CUA state is fail-closed with cache exclusion enabled.
    let initial = gw.cua_status();
    assert!(!initial.browser.enabled);
    assert!(!initial.computer.enabled);
    assert!(initial.response_cache_excludes_cua);
    assert!(initial.execution_tier_priority);

    let q_cua = gw
        .execute_local(GapExecuteRequest {
            query: "query { gapCuaStatus { ok data } }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(q_cua.errors.is_empty(), "gapCuaStatus errors: {:?}", q_cua.errors);
    assert_eq!(q_cua.data.unwrap()["gapCuaStatus"]["data"]["browser"]["enabled"], false);

    // 2. Reject forbidden browser URL schemes (CUA-003).
    for bad in ["file:///etc/passwd", "javascript:alert(1)", "ws://user:pass@127.0.0.1:9222/dev"] {
        let err = gw
            .configure_browser_cua(colima_ui_lib::gap::ConfigureBrowserCuaInput {
                enabled: true,
                cdp_endpoint: Some(bad.to_owned()),
                ..Default::default()
            })
            .await
            .expect_err("forbidden or credentialed CDP endpoint must fail closed");
        assert!(!err.is_empty());
    }

    // 3. Hot-mount browser CUA branch at TrustTier T2, verify discoverability, then trip KillSwitch.
    let mounted_b = gw
        .configure_browser_cua(colima_ui_lib::gap::ConfigureBrowserCuaInput {
            enabled: true,
            cdp_endpoint: Some("ws://127.0.0.1:9222/devtools/browser/test".to_owned()),
            allowed_hosts: vec!["example.com".to_owned()],
            webmcp_enabled: true,
            ..Default::default()
        })
        .await
        .expect("hot-mount browser CUA");
    assert!(mounted_b.browser.enabled);
    assert_eq!(mounted_b.browser.trust_tier, "T2");
    assert!(!mounted_b.browser.kill_switch_tripped);

    let meta = gw
        .execute_local(GapExecuteRequest {
            query: "{ __metaGraph { branches { id trust } } }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(meta.errors.is_empty(), "meta errors: {:?}", meta.errors);
    let branches = meta.data.unwrap()["__metaGraph"]["branches"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        branches.iter().any(|b| b["id"] == "browser" && b["trust"] == "T2"),
        "expected browser T2 branch in __metaGraph: {branches:?}"
    );

    let killed_b = gw
        .trigger_cua_kill_switch("browser", true)
        .await
        .expect("trigger browser kill switch");
    assert!(!killed_b.browser.enabled);
    assert!(killed_b.browser.kill_switch_tripped);

    // 4. Reject empty or unconditionally denied computer apps (CUA-008), then hot-mount Sandboxed.
    assert!(gw
        .configure_computer_cua(colima_ui_lib::gap::ConfigureComputerCuaInput {
            enabled: true,
            allowed_apps: vec![],
            ..Default::default()
        })
        .await
        .is_err());
    for denied in ["1Password", "Terminal", "zsh"] {
        assert!(
            gw.configure_computer_cua(colima_ui_lib::gap::ConfigureComputerCuaInput {
                enabled: true,
                allowed_apps: vec![denied.to_owned()],
                ..Default::default()
            })
            .await
            .is_err(),
            "denied app `{denied}` must be rejected"
        );
    }

    let mounted_c = gw
        .configure_computer_cua(colima_ui_lib::gap::ConfigureComputerCuaInput {
            enabled: true,
            allowed_apps: vec!["Notes".to_owned()],
            isolation: Some("sandboxed".to_owned()),
            driver: Some("sandboxed".to_owned()),
            ..Default::default()
        })
        .await
        .expect("hot-mount computer CUA");
    assert!(mounted_c.computer.enabled);
    assert_eq!(mounted_c.computer.trust_tier, "T2");
    assert_eq!(mounted_c.computer.isolation, "sandboxed");

    let unreg_err = gw.unregister_dynamic_branch("system").await;
    assert!(unreg_err.is_err(), "core branches must never be unregistered");

    let killed_all = gw
        .trigger_cua_kill_switch("all", true)
        .await
        .expect("trigger kill switch all");
    assert!(!killed_all.computer.enabled);
    assert!(killed_all.computer.kill_switch_tripped);

    // 5. System-1 Router v2 enforces env var names only (INV-15).
    assert!(
        gw.set_router_config(colima_ui_lib::gap::GapRouterSettings {
            provider: "gemini_decisions".to_owned(),
            api_key_env: Some("sk-raw-secret-key".to_owned()),
            ..Default::default()
        })
        .await
        .is_err()
    );
    let saved_r = gw
        .set_router_config(colima_ui_lib::gap::GapRouterSettings {
            provider: "laya_serve".to_owned(),
            endpoint: Some("https://laya.example.com".to_owned()),
            model: Some("vega".to_owned()),
            api_key_env: Some("LAYA_API_KEY".to_owned()),
            pqc_tls_mode: "hybrid_strict".to_owned(),
            timeout_ms: 600,
            min_confidence: Some(0.75),
            max_len: Some(8192),
        })
        .await
        .expect("valid router config");
    assert_eq!(saved_r.provider, "laya_serve");
    assert_eq!(saved_r.api_key_env.as_deref(), Some("LAYA_API_KEY"));
    assert_eq!(saved_r.pqc_tls_mode, "hybrid_strict");

    let q_r = gw
        .execute_local(GapExecuteRequest {
            query: "query { gapRouterConfig { ok data } }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(q_r.errors.is_empty(), "gapRouterConfig errors: {:?}", q_r.errors);
    assert_eq!(q_r.data.unwrap()["gapRouterConfig"]["data"]["provider"], "laya_serve");

    // Verify checkReleaseUpdate operation is registered in the supergraph schema.
    let search_upd = gw
        .execute_local(GapExecuteRequest {
            query: r#"{ __search(query: "checkReleaseUpdate", first: 5) { hits { name } } }"#.to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(search_upd.errors.is_empty(), "__search checkReleaseUpdate errors: {:?}", search_upd.errors);
    let hits = search_upd.data.unwrap()["__search"]["hits"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        hits.iter().any(|h| h["name"].as_str().is_some_and(|n| n.contains("checkReleaseUpdate"))),
        "checkReleaseUpdate missing from __search hits: {hits:?}"
    );
}

#[tokio::test]
async fn system1_hot_swap_to_native_laya_candle_evaluates_zero_output_tokens() {
    let dir = TestDir::new("s1-hot-swap-laya");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    let swap_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation {
                gapSetRouterConfig(input: { provider: "laya_candle", timeoutMs: 2000 }) {
                    ok
                    data
                }
            }"#
            .to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(swap_res.errors.is_empty(), "gapSetRouterConfig errors: {:?}", swap_res.errors);
    let swap_data = &swap_res.data.expect("swap data")["gapSetRouterConfig"]["data"];
    assert_eq!(swap_data["restartRequired"], false);
    assert_eq!(swap_data["appliedLive"], true);
    assert_eq!(swap_data["router"]["provider"], "laya_candle");
    assert_eq!(swap_data["router"]["usingNativeS1"], true);

    let decide_res = gw
        .execute_local(GapExecuteRequest {
            query: r#"{
                gap {
                    decide(input: {
                        state: { exitCode: 137, oomKilled: true, healthy: false }
                        questions: [
                            {
                                key: "safe_to_heal"
                                kind: NOUL
                                instructions: "Is it safe to restart this container?"
                                criteria: [
                                    { key: "true", description: "Safe recoverable restart" }
                                    { key: "false", description: "Risky or data corruption" }
                                ]
                            }
                            {
                                key: "root_cause"
                                kind: CHOICE
                                instructions: "Classify failure cause"
                                criteria: [
                                    { key: "oom_killed", description: "Out of memory or exit 137" }
                                    { key: "port_conflict", description: "Port already in use" }
                                ]
                            }
                            {
                                key: "severity"
                                kind: SCORE
                                instructions: "Score severity"
                                criteria: [
                                    { key: "low", description: "Low impact" }
                                    { key: "high", description: "High impact" }
                                ]
                            }
                        ]
                    }) {
                        status
                        model
                        router
                        inputTokens
                        outputTokens
                        answers {
                            key
                            kind
                            choice
                            score
                            noul
                            yes
                            confidence
                            probabilities { key probability }
                        }
                    }
                }
            }"#
            .to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(decide_res.errors.is_empty(), "native laya_candle decide errors: {:?}", decide_res.errors);
    let d = &decide_res.data.expect("decide data")["gap"]["decide"];
    assert_eq!(d["status"], "COMPLETED");
    assert_eq!(d["outputTokens"], 0);
    assert_eq!(d["answers"].as_array().map(Vec::len), Some(3));
    for ans in d["answers"].as_array().unwrap() {
        assert!(!ans["probabilities"].as_array().unwrap().is_empty());
    }

    // Restore back to default ("auto", which falls back to local calibrated in tests) live without restart.
    let restore = gw
        .set_router_config(colima_ui_lib::gap::GapRouterSettings::default())
        .await
        .expect("restore default auto");
    assert_eq!(restore.provider, "auto");
    assert!(!restore.using_native_s1);
}

#[test]
fn cli_parses_v15_gap_cua_and_router_subcommands() {
    use clap::Parser;
    let parsed_cua = colima_ui_lib::cli_engine::args::Cli::try_parse_from([
        "cui",
        "gap",
        "cua",
        "browser",
        "--enabled",
        "--cdp-endpoint",
        "ws://127.0.0.1:9222/devtools/browser",
        "--allowed-host",
        "example.com",
    ]);
    assert!(parsed_cua.is_ok(), "failed to parse cui gap cua browser: {:?}", parsed_cua.err());

    let parsed_kill = colima_ui_lib::cli_engine::args::Cli::try_parse_from([
        "cui", "gap", "cua", "kill", "all",
    ]);
    assert!(parsed_kill.is_ok(), "failed to parse cui gap cua kill: {:?}", parsed_kill.err());

    let parsed_router = colima_ui_lib::cli_engine::args::Cli::try_parse_from([
        "cui",
        "gap",
        "router",
        "set",
        "--provider",
        "gemini_decisions",
        "--api-key-env",
        "GEMINI_API_KEY",
    ]);
    assert!(parsed_router.is_ok(), "failed to parse cui gap router set: {:?}", parsed_router.err());

    let parsed_decide = colima_ui_lib::cli_engine::args::Cli::try_parse_from([
        "cui",
        "gap",
        "decide",
        "--kind",
        "choice",
        "--instructions",
        "Classify exit",
        "--state",
        "{\"exitCode\":137}",
        "-c",
        "oom_killed=Out of memory",
        "-c",
        "port_conflict=Address in use",
    ]);
    assert!(parsed_decide.is_ok(), "failed to parse cui gap decide: {:?}", parsed_decide.err());

    let parsed_mode = colima_ui_lib::cli_engine::args::Cli::try_parse_from([
        "cui", "mode", "switch", "minimum", "--dry-run", "--init", "copy", "--restart-vm",
    ]);
    assert!(parsed_mode.is_ok(), "failed to parse cui mode switch: {:?}", parsed_mode.err());
}

#[tokio::test]
async fn black_box_describe_exposes_schemas_examples_and_scope_annotations() {
    use colima_ui_lib::gap::branches::system::SystemConnector;
    use colima_ui_lib::gap::branches::docker::DockerConnector;
    use gap_ngc_sdk::connector::{CallScope, Connector};
    use gap_proto::ngc::v1::DescribeRequest;

    let scope = CallScope::for_test(tokio::time::Instant::now() + std::time::Duration::from_secs(30));

    let sys_desc = SystemConnector::new()
        .describe(DescribeRequest::default(), scope.clone())
        .await
        .expect("system describe")
        .description
        .expect("system description");
    let ui_nav = sys_desc
        .operations
        .iter()
        .find(|o| o.name == "uiNavigate")
        .expect("uiNavigate descriptor");
    assert!(ui_nav.input_schema.is_some(), "uiNavigate must expose input_schema");
    assert!(!ui_nav.examples.is_empty(), "uiNavigate must expose examples");
    assert_eq!(ui_nav.annotations.get("principal_scope").map(String::as_str), Some("desktop_local"));
    assert_eq!(ui_nav.annotations.get("approval_gate").map(String::as_str), Some("none"));

    let ext_rm = sys_desc
        .operations
        .iter()
        .find(|o| o.name == "extensionRemove")
        .expect("extensionRemove descriptor");
    assert_eq!(
        ext_rm.annotations.get("approval_gate").map(String::as_str),
        Some("required_for_non_desktop")
    );

    let docker_desc = DockerConnector::new()
        .describe(DescribeRequest::default(), scope)
        .await
        .expect("docker describe")
        .description
        .expect("docker description");
    let sw = docker_desc
        .operations
        .iter()
        .find(|o| o.name == "switchContainerMode")
        .expect("switchContainerMode descriptor");
    assert!(sw.input_schema.is_some(), "switchContainerMode must expose input_schema");
    assert!(!sw.examples.is_empty(), "switchContainerMode must expose examples");
    assert_eq!(sw.annotations.get("dry_run_supported").map(String::as_str), Some("true"));
}

#[tokio::test]
async fn container_modes_gap_ops_roundtrip_and_dry_run() {
    let dir = TestDir::new("modes");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    let status = gw.status_summary();
    assert_eq!(status.operation_count, 321, "expected 321 supergraph ops, got {}", status.operation_count);

    let res = gw
        .execute_local(GapExecuteRequest {
            query: r#"query { containerModes(input: { profile: "default" }) { ok data } }"#.to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(res.errors.is_empty(), "containerModes errors: {:?}", res.errors);
    let data = res.data.expect("containerModes data");
    assert_eq!(data["containerModes"]["ok"], true);
    assert_eq!(data["containerModes"]["data"]["modes"].as_array().map(Vec::len), Some(3));

    let dry = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation { switchContainerMode(input: { profile: "default", targetMode: "minimum", dryRun: true, initStrategy: "empty" }) { ok data } }"#.to_owned(),
            dry_run: true,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(dry.errors.is_empty(), "switchContainerMode dry-run errors: {:?}", dry.errors);
    assert_eq!(dry.data.expect("dry data")["switchContainerMode"]["ok"], true);

    let sug = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation { suggestContainerModeProfiles(input: { profile: "default", useAi: false, apply: false }) { ok data } }"#.to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(sug.errors.is_empty(), "suggestContainerModeProfiles errors: {:?}", sug.errors);
    let sug_payload = &sug.data.expect("sug data")["suggestContainerModeProfiles"];
    assert_eq!(sug_payload["ok"], true);
    let sdata = &sug_payload["data"];
    assert_eq!(sdata["source"], "hardware-calibrated");
    assert_eq!(sdata["applied"], false);
    let num_u64 = |v: &Value| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64));
    let min_cpu = num_u64(&sdata["modes"]["minimum"]["cpu"]).expect("min cpu");
    let norm_cpu = num_u64(&sdata["modes"]["normal"]["cpu"]).expect("norm cpu");
    let max_cpu = num_u64(&sdata["modes"]["maximum"]["cpu"]).expect("max cpu");
    assert!(min_cpu >= 1 && min_cpu <= norm_cpu && norm_cpu <= max_cpu);
}

#[tokio::test]
async fn approvals_list_reports_pending_count() {
    let dir = TestDir::new("approvals");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;
    let val = gw.list_approvals().await;
    assert!(val.get("pending").and_then(Value::as_array).is_some());
    assert!(val.get("pendingCount").and_then(Value::as_u64).is_some());
}

#[tokio::test]
async fn v201_adaptive_engine_telemetry_and_m20_fragment_bomb_hardening() {
    let dir = TestDir::new("v201-adaptive-m20");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;
    let summary = gw.status_summary();
    assert_eq!(summary.protocol_version, "2.2.0");
    let eng = &summary.adaptive_engine;
    assert!(eng.logical_cores >= 1);
    assert!(eng.cache_line_bytes == 64 || eng.cache_line_bytes == 128);
    assert!(!eng.simd_tier.is_empty());
    assert!(eng.redactor_automaton);
    assert!(eng.cedar_bitset_eval);
    assert!(eng.idempotency_shield);
    assert!(eng.bloom_semi_join);
    assert!(eng.slot_pool_ring);

    // M20 r7-r12: cyclic GraphQL fragment must be rejected cleanly with a structured error.
    let res = gw
        .execute_local(GapExecuteRequest {
            query: "query { ...A } fragment A on Query { ...B } fragment B on Query { ...A }"
                .to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        !res.errors.is_empty(),
        "cyclic fragment bomb must return a structured GraphQL error: {res:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn master_supergraph_mounts_colima_over_unix_uds_peer_and_enforces_cedar() {
    use colima_ui_lib::gap::AttachLocalPeerInput;
    use futures_util::StreamExt as _;
    use gap_core::config::{GapConfig, PeerTransportKind};
    use gap_core::snapshot::TrustTier;
    use gap_ngc_peer::config::PeerConnectorConfig;
    use gap_ngc_peer::connector::PeerConnector;
    use gap_ngc_peer::{UdsPeerConfig, UdsPeerTransport};
    use gap_sec::vault::Redactor;
    use gap_server::EmbeddedGatewayBuilder;

    let dir = TestDir::new("master-uds");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;
    let sock_dir = std::env::temp_dir().join(format!(
        "cui-n-{}",
        &uuid::Uuid::now_v7().to_string()[..8]
    ));
    let sock_path = sock_dir.join("colima-ui.sock");
    let sub = gw
        .enable_ngc_peer_uds(true, Some(sock_path.clone()))
        .await
        .expect("bind colima-ui NGC UDS socket");
    assert!(sub.ngc_uds_bound);
    assert!(sub.peer_callable_ops > 200);

    // Mount ColimaUI into a separate Master Supergraph strictly via `UdsPeerTransport` (`FED-020`).
    let master_dir = TestDir::new("master-hub");
    let master_cfg = GapConfig::from_toml_str(
        r#"
profile = "dev"
[server]
listen = "127.0.0.1:0"
[auth]
allow_anonymous = true
"#,
    )
    .expect("valid master gap config");

    let endpoint = format!("unix://{}", sock_path.display());
    let mut pcfg = PeerConnectorConfig::new("colima_ui", "master-hub", &endpoint);
    pcfg.transport = PeerTransportKind::Unix;
    pcfg.trust_tier = TrustTier::T1;

    let uds_cfg = UdsPeerConfig::from_endpoint(&endpoint).expect("valid unix:// endpoint");
    let transport = UdsPeerTransport::new(uds_cfg);
    let peer_conn =
        PeerConnector::with_security(pcfg, transport, Arc::new(Redactor::new()), None)
            .expect("build PeerConnector over UdsPeerTransport");

    let master_gw = EmbeddedGatewayBuilder::from_config(master_cfg)
        .with_base_dir(&master_dir.0)
        .with_sqlite_path(master_dir.0.join("state/gap.db"))
        .with_branch("colima_ui", TrustTier::T1, peer_conn)
        .expect("attach colima_ui UDS peer branch")
        .build()
        .await
        .expect("build master supergraph with ColimaUI UDS peer");

    let ctx = gap_core::context::RequestContext::try_new(
        uuid::Uuid::now_v7(),
        gap_core::ids::TenantId::default_tenant(),
        gap_core::context::Principal::new(
            "master-agent",
            gap_core::context::PrincipalKind::Human,
            gap_core::ids::TenantId::default_tenant(),
        ),
        std::time::Instant::now() + std::time::Duration::from_secs(30),
        gap_core::context::Budget::new(50_000),
        gap_core::context::TraceCtx::generate_root(true),
        0,
        None,
        master_gw.assembled().snapshot_handle.pin(),
    )
    .expect("build master RequestContext");

    let resp = master_gw
        .execute(ctx, "{ hostSpecs(input: {}) { ok data } }", json!({}), None)
        .await;
    assert!(
        resp.errors.is_empty(),
        "Master query over unix:// colima-ui.sock failed: {:?}",
        resp.errors
    );
    assert_eq!(resp.data.expect("hostSpecs data")["hostSpecs"]["ok"], true);

    // Confirm desktop_local ops are absent from the mounted peer branch schema.
    let snap = master_gw.assembled().snapshot_handle.pin();
    let has_ui_nav = snap
        .branches
        .values()
        .flat_map(|b| b.operations.iter())
        .any(|o| o.id.as_str() == "uiNavigate" || o.id.as_str().ends_with(".uiNavigate"));
    assert!(!has_ui_nav, "uiNavigate must not be exposed to UDS peers");

    // Cleanly detach test socket and also verify attach_local_peer rejects core branch override.
    let err = gw
        .attach_local_peer(AttachLocalPeerInput {
            branch_id: "docker".to_owned(),
            transport: "unix".to_owned(),
            endpoint,
            args: Vec::new(),
            sha256: None,
            trust_tier: Some("T2".to_owned()),
            idle_ttl_ms: None,
        })
        .await;
    assert!(err.is_err(), "attaching over core branch must be rejected");
    let _ = gw.enable_ngc_peer_uds(false, Some(sock_path.clone())).await;
    let _ = std::fs::remove_file(&sock_path);
    let _ = std::fs::remove_dir_all(&sock_dir);
    let _ = futures_util::stream::empty::<()>().next().await;
}

#[tokio::test]
async fn colima_ngc_stdio_connector_serves_ndjson_rpc_roundtrip() {
    use colima_ui_lib::gap::peer_connector::ColimaPeerConnector;
    use futures_util::StreamExt as _;
    use gap_core::error::NgcErrorCode;
    use gap_core::transport_mode::TransportOrigin;
    use gap_ngc_sdk::core::{ServerConfig, ServerCore};
    use gap_ngc_sdk::testing::in_memory_stdio;
    use gap_proto::ngc::v1::{
        DescribeRequest, HealthRequest, MutateRequest, MutationOutcome, QueryRequest,
        ServingStatus,
    };

    let dir = TestDir::new("ngc-stdio-roundtrip");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;
    let connector =
        ColimaPeerConnector::new(gw, TransportOrigin::LocalStdio, "colima-stdio-test-peer");
    let core = Arc::new(ServerCore::new(connector, ServerConfig::default()));
    let (client, _handle) = in_memory_stdio(core);

    let health = client
        .health(HealthRequest::default())
        .await
        .expect("stdio health");
    assert_eq!(health.status, ServingStatus::Serving as i32);

    let desc = client
        .describe(DescribeRequest::default())
        .await
        .expect("stdio describe")
        .description
        .expect("description present");
    assert_eq!(desc.connector_id, "colima-ui");
    assert!(!desc.operations.iter().any(|o| o.name == "uiNavigate"));
    assert!(desc.operations.iter().any(|o| o.name == "hostSpecs"));

    let mut q_stream = client
        .query(QueryRequest {
            operation: "hostSpecs".to_owned(),
            ..QueryRequest::default()
        })
        .await
        .expect("stdio query hostSpecs");
    let first = q_stream.next().await.expect("first chunk").expect("ok chunk");
    assert!(first.chunk.is_some());

    let denied = client
        .mutate(MutateRequest {
            operation: "uiNavigate".to_owned(),
            ..MutateRequest::default()
        })
        .await
        .expect_err("uiNavigate must be denied over stdio peer");
    assert_eq!(denied.code, NgcErrorCode::PermissionDenied);

    let dry = client
        .mutate(MutateRequest {
            operation: "switchContainerMode".to_owned(),
            dry_run: true,
            arguments: Some(gap_ngc_sdk::error::json_map_to_prost_struct(
                json!({ "profile": "default", "targetMode": "minimum", "initStrategy": "empty" })
                    .as_object()
                    .unwrap(),
            )),
            ..MutateRequest::default()
        })
        .await
        .expect("stdio dry_run mutate");
    assert_eq!(dry.outcome, MutationOutcome::OutcomeDryRun as i32);
}

#[cfg(unix)]
#[tokio::test]
async fn gap_attach_and_detach_local_peer_uds_hot_mounts_external_subgraph() {
    use colima_ui_lib::gap::branches::{BranchOpSpec, build_describe_response, query_one};
    use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
    use gap_ngc_sdk::core::{ServerConfig, ServerCore};
    use gap_ngc_sdk::uds::{CancellationToken, UdsServeOptions, bind_secure_uds, serve_uds_with_listener, socket_owner_uid};
    use gap_proto::ngc::v1::{DescribeRequest, DescribeResponse, QueryRequest, QueryResponse};

    struct ExternalPingConnector;
    const PING_SDL: &str = "type ExtPingPayload { ok: Boolean! data: JSON }";
    const PING_OPS: &[BranchOpSpec] = &[BranchOpSpec::query(
        "extPing",
        "ExtPingPayload!",
        "Return ping response from an external local UDS NGC subgraph.",
    )];

    impl Connector for ExternalPingConnector {
        async fn describe(&self, req: DescribeRequest, _scope: CallScope) -> NgcResult<DescribeResponse> {
            Ok(build_describe_response(
                &req,
                "ext_ping",
                PING_SDL,
                PING_OPS,
                &["Ping"],
                &[],
                "External ping UDS test subgraph",
            ))
        }
        async fn query(&self, _req: QueryRequest, _scope: CallScope) -> NgcResult<BoxStream<QueryResponse>> {
            Ok(query_one(
                json!({ "ok": true, "data": { "pong": "from-uds" } })
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            ))
        }
    }

    let sock_dir = std::env::temp_dir().join(format!(
        "cui-p-{}",
        &uuid::Uuid::now_v7().to_string()[..8]
    ));
    let sock_path = sock_dir.join("ext.sock");
    let listener = bind_secure_uds(&sock_path).expect("bind ext_ping UDS socket");
    let owner_uid = socket_owner_uid(&sock_path).expect("ext_ping owner uid");
    let cancel = CancellationToken::new();
    let serve_cancel = cancel.clone();
    let core = Arc::new(ServerCore::new(ExternalPingConnector, ServerConfig::default()));
    let serve_task = tokio::spawn(async move {
        let _ = serve_uds_with_listener(
            listener,
            owner_uid,
            core,
            UdsServeOptions::default(),
            serve_cancel,
        )
        .await;
    });

    let dir = TestDir::new("attach-detach-uds");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;
    let endpoint = format!("unix://{}", sock_path.display());

    let attached = gw
        .execute_local(GapExecuteRequest {
            query: format!(
                r#"mutation {{ gapAttachLocalPeer(input: {{ branchId: "ext_ping", transport: "unix", endpoint: "{endpoint}", trustTier: "T1" }}) {{ ok data }} }}"#
            ),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(attached.errors.is_empty(), "attach errors: {:?}", attached.errors);
    assert_eq!(attached.data.expect("attach data")["gapAttachLocalPeer"]["ok"], true);

    let queried = gw
        .execute_local(GapExecuteRequest {
            query: "{ extPing(input: {}) { ok data } }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(queried.errors.is_empty(), "extPing query errors: {:?}", queried.errors);
    assert_eq!(
        queried.data.expect("extPing data")["extPing"]["data"]["pong"],
        "from-uds"
    );

    let detached = gw
        .execute_local(GapExecuteRequest {
            query: r#"mutation { gapDetachLocalPeer(input: { branchId: "ext_ping" }) { ok data } }"#
                .to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(detached.errors.is_empty(), "detach errors: {:?}", detached.errors);

    cancel.cancel();
    let _ = serve_task.await;
    let _ = std::fs::remove_file(&sock_path);
    let _ = std::fs::remove_dir_all(&sock_dir);
}

#[tokio::test]
async fn supervisor_health_query_returns_otp_actors_breakers_and_event_ring() {
    let dir = TestDir::new("supervisor-health");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    let res = gw
        .execute_local(GapExecuteRequest {
            query: "query { supervisorHealth { ok data } }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(
        res.errors.is_empty(),
        "supervisorHealth errors: {:?}",
        res.errors
    );
    let payload = &res.data.expect("supervisorHealth data")["supervisorHealth"];
    assert_eq!(payload["ok"], true);
    let data = &payload["data"];
    assert!(
        data["supervisor"].is_object(),
        "supervisor snapshot missing: {data}"
    );
    assert!(
        data["profileActors"]["mailboxCapacity"].as_u64().unwrap_or(0) >= 1,
        "profileActors mailboxCapacity missing: {data}"
    );
    let breakers = data["circuitBreakers"]["services"]
        .as_array()
        .expect("circuitBreakers.services array");
    for svc in ["docker", "colima", "kubectl", "trivy", "ollama", "kind"] {
        assert!(
            breakers.iter().any(|b| b["name"].as_str() == Some(svc)),
            "missing circuit breaker `{svc}` in {breakers:?}"
        );
    }
    assert_eq!(
        data["eventRing"]["ringEngine"],
        "gap-core::SpmcBroadcastRing"
    );
    assert_eq!(data["eventRing"]["capacity"].as_u64(), Some(256));
}

#[test]
fn event_ring_fanout_and_lag_detection_over_global_bus() {
    use colima_ui_lib::event_ring::{self, RecvError};

    let mut sub_fast = event_ring::subscribe();
    let mut sub_slow = event_ring::subscribe();

    let marker = format!("qa-fanout-{}", uuid::Uuid::now_v7());
    let seq = event_ring::publish("qa-test-event", json!({ "marker": marker }));

    let mut seen_fast = false;
    while let Ok(Some(ev)) = sub_fast.try_recv() {
        if ev.seq == seq && ev.topic == "qa-test-event" && ev.payload["marker"] == marker {
            seen_fast = true;
            break;
        }
    }
    assert!(seen_fast, "sub_fast must receive published marker event");

    let mut seen_slow = false;
    while let Ok(Some(ev)) = sub_slow.try_recv() {
        if ev.seq == seq && ev.topic == "qa-test-event" && ev.payload["marker"] == marker {
            seen_slow = true;
            break;
        }
    }
    assert!(seen_slow, "sub_slow must also receive published marker event");

    // Overrun the 256-slot SPMC ring without reading `sub_slow` to trigger exact lag detection.
    for i in 0..300u64 {
        event_ring::publish("qa-lag-burst", json!({ "idx": i }));
    }
    match sub_slow.try_recv() {
        Err(RecvError::Lagged { missed }) => {
            assert!(missed > 0, "expected positive missed count on lag");
        }
        other => panic!("expected RecvError::Lagged on slow subscriber, got {other:?}"),
    }

    let stats = event_ring::stats_json();
    assert_eq!(stats["ringEngine"], "gap-core::SpmcBroadcastRing");
    assert!(stats["published"].as_u64().unwrap_or(0) >= 301);
    assert!(stats["laggedTotal"].as_u64().unwrap_or(0) >= 1);
}

#[tokio::test]
async fn profile_actor_serializes_same_profile_and_parallelizes_distinct_profiles() {
    use colima_ui_lib::profile_actor;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::sync::Barrier;

    let same_profile = format!("qa-ser-{}", &uuid::Uuid::now_v7().to_string()[..8]);
    let in_flight = Arc::new(AtomicUsize::new(0));
    let peak_in_flight = Arc::new(AtomicUsize::new(0));

    let p1 = same_profile.clone();
    let if1 = Arc::clone(&in_flight);
    let pk1 = Arc::clone(&peak_in_flight);
    let t1 = tokio::spawn(async move {
        profile_actor::run_serialized(&p1, "op_one", move || async move {
            let cur = if1.fetch_add(1, Ordering::SeqCst) + 1;
            pk1.fetch_max(cur, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(25)).await;
            if1.fetch_sub(1, Ordering::SeqCst);
            Ok::<usize, colima_ui_lib::error::ColimaError>(1)
        })
        .await
    });

    let p2 = same_profile.clone();
    let if2 = Arc::clone(&in_flight);
    let pk2 = Arc::clone(&peak_in_flight);
    let t2 = tokio::spawn(async move {
        profile_actor::run_serialized(&p2, "op_two", move || async move {
            let cur = if2.fetch_add(1, Ordering::SeqCst) + 1;
            pk2.fetch_max(cur, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(25)).await;
            if2.fetch_sub(1, Ordering::SeqCst);
            Ok::<usize, colima_ui_lib::error::ColimaError>(2)
        })
        .await
    });

    let (r1, r2) = tokio::join!(t1, t2);
    assert_eq!(r1.expect("join t1").expect("op_one"), 1);
    assert_eq!(r2.expect("join t2").expect("op_two"), 2);
    assert_eq!(
        peak_in_flight.load(Ordering::SeqCst),
        1,
        "same-profile ops must strictly serialize"
    );

    // Distinct profiles must proceed concurrently across a 2-party barrier.
    let barrier = Arc::new(Barrier::new(2));
    let prof_a = format!("qa-par-a-{}", &uuid::Uuid::now_v7().to_string()[..8]);
    let prof_b = format!("qa-par-b-{}", &uuid::Uuid::now_v7().to_string()[..8]);
    let ba = Arc::clone(&barrier);
    let bb = Arc::clone(&barrier);
    let (ra, rb) = tokio::time::timeout(
        Duration::from_secs(3),
        async move {
            tokio::join!(
                profile_actor::run_serialized(&prof_a, "par_a", move || async move {
                    ba.wait().await;
                    Ok::<&'static str, colima_ui_lib::error::ColimaError>("a")
                }),
                profile_actor::run_serialized(&prof_b, "par_b", move || async move {
                    bb.wait().await;
                    Ok::<&'static str, colima_ui_lib::error::ColimaError>("b")
                })
            )
        },
    )
    .await
    .expect("distinct profiles must not serialize each other");
    assert_eq!(ra.expect("par_a"), "a");
    assert_eq!(rb.expect("par_b"), "b");

    let states = profile_actor::active_profile_states();
    let profiles = states["profiles"].as_array().expect("profiles array");
    let ser_state = profiles
        .iter()
        .find(|p| p["profile"].as_str() == Some(same_profile.as_str()))
        .expect("serialized profile recorded in active_profile_states");
    assert_eq!(ser_state["completedOps"].as_u64(), Some(2));
}

#[tokio::test]
async fn http_ai_agui_slash_fast_path_streams_zero_token_events() {
    let dir = TestDir::new("ai-agui-slash");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;
    let app = build_router_with_gateway(gw).await;

    // 1. Unauthenticated /api/ai/agui must return 401.
    let (unauth_st, _, _) = send_http(
        &app,
        Method::POST,
        "/api/ai/agui",
        None,
        &[],
        Some(&json!({ "threadId": "t-agui-1", "prompt": "/status", "mode": "ask" })),
    )
    .await;
    assert_eq!(unauth_st, StatusCode::UNAUTHORIZED);

    // 2. Authenticated /api/ai/agui slash command `/status` executes via 0-token fast-path SSE.
    let api_tok = colima_ui_lib::auth::get_api_token();
    let (st, ct, raw) = send_http(
        &app,
        Method::POST,
        "/api/ai/agui",
        Some(api_tok.as_str()),
        &[("accept", "text/event-stream")],
        Some(&json!({
            "threadId": "t-agui-1",
            "runId": "run-agui-slash-1",
            "prompt": "/status",
            "mode": "ask"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "POST /api/ai/agui failed: {}",
        String::from_utf8_lossy(&raw)
    );
    assert!(
        ct.contains("text/event-stream"),
        "expected text/event-stream on /api/ai/agui, got `{ct}`"
    );

    let sse_text = String::from_utf8(raw).expect("utf8 agui sse");
    let events: Vec<Value> = sse_text
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|s| serde_json::from_str::<Value>(s).ok())
        .collect();
    let types: Vec<&str> = events
        .iter()
        .filter_map(|e| e["type"].as_str())
        .collect();
    assert!(types.contains(&"RUN_STARTED"), "missing RUN_STARTED: {types:?}");
    assert!(types.contains(&"STEP_STARTED"), "missing STEP_STARTED: {types:?}");
    assert!(types.contains(&"TOOL_CALL_START"), "missing TOOL_CALL_START: {types:?}");
    assert!(types.contains(&"TOOL_CALL_RESULT"), "missing TOOL_CALL_RESULT: {types:?}");
    assert!(types.contains(&"TEXT_MESSAGE_CONTENT"), "missing TEXT_MESSAGE_CONTENT: {types:?}");
    assert!(types.contains(&"STEP_FINISHED"), "missing STEP_FINISHED: {types:?}");

    let finished = events
        .iter()
        .find(|e| e["type"].as_str() == Some("RUN_FINISHED"))
        .expect("RUN_FINISHED frame");
    assert_eq!(finished["outcome"]["type"], "success");
    assert_eq!(finished["result"]["source"], "slash");
    assert_eq!(finished["result"]["outputTokens"], 0);

    let reply_text: String = events
        .iter()
        .filter(|e| e["type"].as_str() == Some("TEXT_MESSAGE_CONTENT"))
        .filter_map(|e| e["delta"].as_str())
        .collect();
    assert!(
        reply_text.contains("6 registered"),
        "expected /status to report all 6 circuit breakers, got: {reply_text}"
    );
}

#[tokio::test]
async fn v220_a2a_runtime_profile_lite_default_and_enterprise_fleet_provider() {
    use gap_core::context::{Budget, Principal, PrincipalKind, RequestContext, TraceCtx};
    use gap_core::ids::TenantId;
    use gap_core::snapshot::TrustTier;
    use gap_server::FleetRuntimeProvider;
    use std::collections::BTreeSet;
    use std::time::{Duration, Instant};

    const RUNTIME_PROFILE_EXT: &str = "https://gap-protocol.org/ext/runtime-profile/v1";
    const FLEET_EXT: &str = "https://gap-protocol.org/ext/fleet-introspection/v1";
    const FLEET_PATH: &str = "/a2a/v1/fleet/runtime";

    // 1. Default `lite` gateway (`PROF-001`, `PROF-003`, `PROF-005`).
    let dir_lite = TestDir::new("v220-a2a-lite");
    let gw_lite = init_test_gateway(&dir_lite, &[("agent", "agent-tok")], false).await;
    let st_lite = gw_lite.status_summary();
    assert_eq!(st_lite.protocol_version, "2.2.0");
    assert_eq!(st_lite.a2a_profile, "lite");
    assert!(!st_lite.a2a_fleet_introspection);

    let app_lite = build_router_with_gateway(Arc::clone(&gw_lite)).await;
    let (card_st, _ct, card_raw) = send_http(
        &app_lite,
        Method::GET,
        "/.well-known/agent-card.json",
        Some("agent-tok"),
        &[],
        None,
    )
    .await;
    assert_eq!(card_st, StatusCode::OK);
    let card_text = String::from_utf8(card_raw).expect("utf8 agent card");
    let card_json: Value = serde_json::from_str(&card_text).expect("parse agent card JSON");
    assert!(
        card_text.contains(RUNTIME_PROFILE_EXT),
        "lite AgentCard must advertise runtime-profile extension: {card_text}"
    );
    assert!(
        !card_text.contains(FLEET_EXT),
        "lite AgentCard must omit fleet-introspection extension: {card_text}"
    );
    let runtime_ext = card_json["capabilities"]["extensions"]
        .as_array()
        .and_then(|arr| arr.iter().find(|e| e["uri"] == RUNTIME_PROFILE_EXT))
        .expect("runtime-profile extension entry");
    assert_eq!(runtime_ext["params"]["profile"], "lite");
    let params_str = runtime_ext["params"].to_string().to_ascii_lowercase();
    for forbidden in ["hostname", "host_name", "gpu_model", "cpu_model", "secret"] {
        assert!(
            !params_str.contains(forbidden),
            "AgentCard RuntimeProfile leaked forbidden key `{forbidden}`: {params_str}"
        );
    }

    let (fleet_st, _ct, fleet_raw) = send_http(
        &app_lite,
        Method::GET,
        FLEET_PATH,
        Some("agent-tok"),
        &[("a2a-version", "1.0")],
        None,
    )
    .await;
    assert_eq!(
        fleet_st,
        StatusCode::NOT_FOUND,
        "lite gateway must keep /a2a/v1/fleet/runtime disabled: {}",
        String::from_utf8_lossy(&fleet_raw)
    );

    // 2. Opt-in `enterprise` gateway (`PROF-005`..`PROF-007`) + ColimaFleetRuntimeProvider.
    let dir_ent = TestDir::new("v220-a2a-ent");
    let gw_ent = colima_ui_lib::gap::build_gateway_for_test_with_enterprise_fleet(
        &dir_ent.0,
        &[("agent", "agent-tok")],
    )
    .await
    .expect("build enterprise A2A gateway");
    let st_ent = gw_ent.status_summary();
    assert_eq!(st_ent.protocol_version, "2.2.0");
    assert_eq!(st_ent.a2a_profile, "enterprise");
    assert!(st_ent.a2a_fleet_introspection);

    let app_ent = build_router_with_gateway(Arc::clone(&gw_ent)).await;
    let (ent_card_st, _ct, ent_card_raw) = send_http(
        &app_ent,
        Method::GET,
        "/.well-known/agent-card.json",
        Some("agent-tok"),
        &[],
        None,
    )
    .await;
    assert_eq!(ent_card_st, StatusCode::OK);
    let ent_card_text = String::from_utf8(ent_card_raw).expect("utf8 enterprise card");
    assert!(
        ent_card_text.contains(FLEET_EXT),
        "enterprise AgentCard must advertise fleet-introspection extension: {ent_card_text}"
    );

    // Plain HTTP without mTLS/IPC must fail closed (`403 FORBIDDEN`, PROF-006).
    let (ent_fleet_st, _ct, ent_fleet_raw) = send_http(
        &app_ent,
        Method::GET,
        FLEET_PATH,
        Some("agent-tok"),
        &[("a2a-version", "1.0")],
        None,
    )
    .await;
    assert_eq!(
        ent_fleet_st,
        StatusCode::FORBIDDEN,
        "enterprise fleet endpoint over plain HTTP must fail closed: {}",
        String::from_utf8_lossy(&ent_fleet_raw)
    );

    // Direct provider verification returns 1 sanitized T0 descriptor with live coarse capacity.
    let tenant = TenantId::default_tenant();
    let mut principal = Principal::new("fleet-admin", PrincipalKind::Human, tenant.clone());
    principal.scopes = BTreeSet::from(["read:all".to_owned(), "admin:schema".to_owned()]);
    let snap = gw_ent.gateway().assembled().snapshot_handle.pin();
    let ctx = RequestContext::try_new(
        uuid::Uuid::now_v7(),
        tenant.clone(),
        principal,
        Instant::now() + Duration::from_secs(30),
        Budget::new(1000),
        TraceCtx::generate_root(true),
        0,
        None,
        snap,
    )
    .expect("build fleet RequestContext");

    let entries = gw_ent
        .fleet_runtime_provider()
        .collect_fleet_runtimes(&ctx)
        .await
        .expect("collect fleet runtimes");
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry.node_id, "colima-ui");
    assert_eq!(entry.tenant_id, tenant);
    assert_eq!(entry.trust_tier, TrustTier::T0);
    assert!(
        entry.hardware_load.vram_free_mb > 0,
        "expected coarse positive host memory capacity, got {entry:?}"
    );
    assert!(
        entry
            .description
            .as_deref()
            .is_some_and(|d| d.contains("GAP v2.2.0")),
        "expected GAP v2.2.0 summary in descriptor description: {entry:?}"
    );
}
