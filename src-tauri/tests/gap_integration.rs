//! Integration tests for native `GraphProtocol v1.3.0` (`gap_server::EmbeddedGateway` v2)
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
async fn supergraph_composes_all_7_branches_with_zero_warnings() {
    let dir = TestDir::new("supergraph");
    let gw = init_test_gateway(&dir, &[("agent", "agent-tok")], false).await;

    assert!(
        gw.gateway().warnings().is_empty(),
        "supergraph warnings must be empty: {:?}",
        gw.gateway().warnings()
    );

    let summary = gw.status_summary();
    assert_eq!(summary.protocol_version, "1.3.0");
    assert_eq!(summary.branch_count, 7, "expected 7 NGC branches: {summary:?}");
    assert!(
        summary.operation_count >= 260,
        "expected >= 260 supergraph operations, got {}",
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
    assert_eq!(branches.len(), 7);
    for expected in ["system", "colima", "docker", "k8s", "security", "net", "kb"] {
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
    assert_eq!(health_json["protocol"], "gap-v1.3.0");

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
    assert_eq!(gw.status_summary().branch_count, 7);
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
async fn metagraph_reports_all_7_branches_and_265_operations() {
    let dir = TestDir::new("metagraph-265");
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
    assert_eq!(branches.len(), 7, "expected 7 branches in __metaGraph");

    let total_ops: u64 = branches
        .iter()
        .map(|b| b["operationCount"].as_u64().expect("operationCount"))
        .sum();
    assert_eq!(
        total_ops, 265,
        "sum of branch operationCounts must equal 265 (status={:?})",
        gw.status_summary()
    );
    assert_eq!(gw.status_summary().operation_count as u64, total_ops);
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
        data["gapStatus"]["data"]["protocolVersion"], "1.3.0",
        "unexpected UDS gapStatus: {data}"
    );

    drop(client);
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
    assert_eq!(summary3.branch_count, 7);
    assert_eq!(summary3.operation_count, 265);
}

#[tokio::test]
async fn response_cache_http_hit_and_mutation_invalidation() {
    let dir = TestDir::new("respcache");
    let gw = build_gateway_for_test_with_cache(&dir.0, &[("agent", "agent-tok")], false, true)
        .await
        .expect("build gateway with ResponseCache enabled");
    assert!(gw.status_summary().response_cache_enabled);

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

    let gw_a = ColimaGapGateway::build_with_options_and_cache(
        &dir_a.0,
        &[("agent", "agent-a")],
        false,
        false,
        Some("http://127.0.0.1:11420"),
    )
    .await
    .expect("build gw_a");
    let gw_b = ColimaGapGateway::build_with_options_and_cache(
        &dir_b.0,
        &[("agent", "agent-b")],
        false,
        false,
        Some("http://127.0.0.1:11421"),
    )
    .await
    .expect("build gw_b");
    let gw_b = Arc::new(gw_b);
    colima_ui_lib::gap::set_active_gateway_for_test(&gw_b);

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

    // Verify GraphQL `system` branch v1.3.0 ops work end-to-end.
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
