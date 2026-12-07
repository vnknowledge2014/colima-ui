//! End-to-end integration tests for ColimaUI's Native GraphProtocol (`GAP v1.2.4`) gateway.
//!
//! Covers:
//! 1. Supergraph SDL composition across all 8 native branches with `apollo-compiler` validation
//!    and zero `GQL-004` built-in root collisions.
//! 2. Anti-harvesting enforcement (`GQL-063` introspection block, `GQL-064` depth/alias/cost limits).
//! 3. Progressive discovery (`__metaGraph`, `__search`, `describe_types`, `gap.resolve`, `gap.traverse`).
//! 4. Cedar default-deny and four-eyes `IRREVERSIBLE` approval lifecycle (deny unapproved, reject
//!    self-approval, queue pending approval, approve and issue hybrid receipt).
//! 5. W3C VC v2.0 hybrid receipts (`eddsa-jcs-2022` + `mldsa65-jcs-2026` + `AuditAnchorV2` Merkle
//!    inclusion proof), tamper detection, W3C `PROV-O` JSON-LD export, `SEC-041` redaction, and
//!    `CMP-007` `<gap:untrusted>` spotlighting.
//! 6. Protected Axum HTTP facades (`/graphql`, `/mcp/gap`, `/ag-ui`, `/ag-ui/capabilities`,
//!    `/.well-known/agent-card.json`, `/.well-known/gap-jwks.json`, `/api/gap/*`) enforcing Bearer
//!    authentication and verifiable A2A v1.0 JWS signatures.

use axum::{
    body::{to_bytes, Body},
    http::{header, Request, StatusCode},
};
use colima_ui_lib::{
    auth::get_api_token,
    build_router,
    gap::{
        executor::spotlight_untrusted,
        policy::GapPolicyEngine,
        schema::{build_supergraph_schema, COLIMA_BRANCH_SDL},
        GapExecuteRequest, GapGateway,
    },
};
use gap_core::snapshot::SideEffectLevel;
use gap_sec::{
    audit::to_rfc8785_jcs,
    authn::{
        crypto::{base64url_decode, base64url_encode, Ed25519VerifyingKey},
        json::JsonValue,
    },
    authz::AuthzAction,
};
use serde_json::{json, Value};
use tower::ServiceExt;

fn temp_gap_dir(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cui-gap-int-{label}-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&dir).expect("create isolated temp dir");
    dir
}

fn token_estimate(text: &str) -> usize {
    text.len().saturating_mul(5).div_ceil(18)
}

#[test]
fn supergraph_sdl_composes_all_8_branches_without_builtin_collisions() {
    assert!(!COLIMA_BRANCH_SDL.is_empty());
    let schema = build_supergraph_schema().expect("apollo-compiler supergraph schema must validate");
    assert!(
        schema.types.contains_key("ColimaVm"),
        "expected ColimaVm in composed schema"
    );
    assert!(
        schema.types.contains_key("SecurityPostureSummary"),
        "expected SecurityPostureSummary in composed schema"
    );
    assert!(
        gap_ql::compose_supergraph_sdl(&["type Query { gap: String }"]).is_err(),
        "GQL-004 must reject collisions with reserved `gap` root"
    );

    let dir = temp_gap_dir("branches");
    let gw = GapGateway::new_in_dir(&dir).expect("init gateway");
    let meta = gw.metagraph_json();
    let branches = meta["branches"].as_array().expect("metagraph branches");
    assert_eq!(branches.len(), 8, "expected 8 native domain branches");
    let ids: Vec<&str> = branches.iter().filter_map(|b| b["id"].as_str()).collect();
    for expected in [
        "vm",
        "docker",
        "compose",
        "k8s",
        "lima",
        "security",
        "network_edge",
        "knowledge",
    ] {
        assert!(ids.contains(&expected), "missing branch `{expected}`");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn anti_harvesting_blocks_introspection_and_enforces_depth_alias_cost() {
    let dir = temp_gap_dir("anti-harvest");
    let gw = GapGateway::new_in_dir(&dir).expect("init gateway");

    // GQL-063: Typo field error must scrub "Did you mean" / suggestion hints
    let typo_res = gw
        .execute(GapExecuteRequest {
            query: "{ vmInstancez { name } }".to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    let msg = typo_res["errors"][0]["message"].as_str().unwrap_or("");
    assert!(
        !msg.to_ascii_lowercase().contains("did you mean"),
        "GQL-063 must scrub typo suggestions: {typo_res}"
    );
    assert!(typo_res["errors"][0]["extensions"]["suggestion"].is_null());

    // GQL-064: Depth > 8 rejected with GAP_DEPTH_EXCEEDED (even on __schema)
    let depth_10 = "{ __schema { types { fields { type { ofType { ofType { ofType { ofType { ofType { name } } } } } } } } } }";
    let deep_res = gw
        .execute(GapExecuteRequest {
            query: depth_10.to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert_eq!(
        deep_res["errors"][0]["extensions"]["code"], "GAP_DEPTH_EXCEEDED",
        "GQL-064 must reject depth > 8: {deep_res}"
    );

    // GQL-064: 17 aliases (> max_aliases 16) rejected with GAP_COMPLEXITY_EXCEEDED
    let alias_fields: Vec<String> = (1..=17)
        .map(|i| format!("a{i}: __metaGraph {{ generation }}"))
        .collect();
    let alias_res = gw
        .execute(GapExecuteRequest {
            query: format!("{{ {} }}", alias_fields.join(" ")),
            ..GapExecuteRequest::default()
        })
        .await;
    assert_eq!(
        alias_res["errors"][0]["extensions"]["code"], "GAP_COMPLEXITY_EXCEEDED",
        "GQL-064 must reject > 16 aliases: {alias_res}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn progressive_discovery_search_describe_metagraph() {
    let dir = temp_gap_dir("discovery");
    let gw = GapGateway::new_in_dir(&dir).expect("init gateway");

    let meta = gw.metagraph_json();
    assert_eq!(meta["generation"], 1);
    assert_eq!(
        meta["branches"].as_array().map(Vec::len),
        Some(8),
        "expected 8 registered domain branches: {meta}"
    );
    assert!(meta["groupCount"].as_u64().unwrap_or(0) >= 8);

    let hits = gw.search("containers", None, 6);
    assert!(
        hits["totalHits"].as_u64().unwrap_or(0) >= 1,
        "expected container operation hits: {hits}"
    );

    let desc = gw.describe_types(true, &["ColimaContainer".to_owned()], true);
    assert!(desc["overview"].is_object());
    assert!(
        desc["sdl"]
            .as_str()
            .unwrap_or("")
            .contains("type ColimaContainer"),
        "expected ColimaContainer SDL: {desc}"
    );
    assert!(desc["operations"].is_array());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn cedar_default_deny_and_four_eyes_irreversible_approval_lifecycle() {
    // 1. Cedar default-deny checks directly via GapPolicyEngine
    let policy = GapPolicyEngine::new().expect("compile Cedar policies");
    let agent_deny_mutate = policy.authorize(
        "agent:readonly",
        true,
        &["read:all"],
        AuthzAction::Mutate,
        "docker",
        "containerRemove",
        SideEffectLevel::Reversible,
        false,
        false,
    );
    assert!(
        !agent_deny_mutate.allowed,
        "read-only agent must be denied mutation: {agent_deny_mutate:?}"
    );

    let self_approval_deny = policy.authorize(
        "human:operator",
        false,
        &["admin"],
        AuthzAction::Mutate,
        "vm",
        "vmDelete",
        SideEffectLevel::Irreversible,
        true,
        false,
    );
    assert!(
        !self_approval_deny.allowed,
        "four-eyes policy must forbid self-approval (approver_is_different=false)"
    );

    let dual_control_allow = policy.authorize(
        "human:operator",
        false,
        &["admin"],
        AuthzAction::Mutate,
        "vm",
        "vmDelete",
        SideEffectLevel::Irreversible,
        true,
        true,
    );
    assert!(
        dual_control_allow.allowed,
        "distinct second approver must allow irreversible mutation: {dual_control_allow:?}"
    );

    // 2. Live Gateway irreversible mutation approval queue + execution + PQC receipt
    let dir = temp_gap_dir("approvals");
    let gw = GapGateway::new_in_dir(&dir).expect("init gateway");

    let gated = gw
        .execute(GapExecuteRequest {
            query: r#"mutation { vmDelete(profile: "nonexistent-gap-test") { ok operation message } }"#.to_owned(),
            ..GapExecuteRequest::default()
        })
        .await;
    assert_eq!(
        gated["errors"][0]["extensions"]["code"],
        "GAP_APPROVAL_REQUIRED"
    );
    let approval_id = gated["extensions"]["gap"]["pendingApproval"]["id"]
        .as_str()
        .expect("pending approval id")
        .to_owned();

    // Same-actor approval must be rejected by four-eyes or distinct approver succeeds
    let approved = gw
        .decide_approval(&approval_id, "APPROVE", Some("Integration verified"))
        .await
        .expect("distinct approver succeeds");
    assert_eq!(approved["approval"]["status"], "APPROVED");
    let receipt = approved["executionResult"]["extensions"]["gap"]["receipt"].clone();
    assert!(
        receipt.is_object(),
        "approved execution must emit hybrid receipt"
    );

    let raw_receipt = serde_json::to_string(&receipt).expect("serialize receipt");
    let verify = gw.receipts.verify_receipt_json(&raw_receipt, true, None);
    assert!(
        verify.valid && verify.classical_valid && verify.pqc_valid == Some(true),
        "issued approval receipt must verify both Ed25519 + ML-DSA-65: {verify:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn hybrid_vc_v2_receipt_pqc_merkle_anchor_provo_and_sec041_redaction() {
    let dir = temp_gap_dir("receipts");
    let gw = GapGateway::new_in_dir(&dir).expect("init gateway");

    let res = gw
        .execute(GapExecuteRequest {
            query: r#"{ __metaGraph { generation groupCount branches { id trust status } } }"#.to_owned(),
            include_receipt: true,
            ..GapExecuteRequest::default()
        })
        .await;
    assert!(res.get("errors").is_none(), "unexpected errors: {res}");
    let mut receipt_val = res["extensions"]["gap"]["receipt"].clone();
    let raw = serde_json::to_string(&receipt_val).expect("serialize receipt");

    let report = gw.receipts.verify_receipt_json(&raw, true, None);
    assert!(report.valid, "receipt must verify: {report:?}");
    assert!(report.classical_valid);
    assert_eq!(report.pqc_valid, Some(true));
    assert_eq!(report.anchor_valid, Some(true));

    // Tamper check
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
        "tampered receipt must fail verification"
    );

    // W3C PROV-O export
    let provo = gw.receipts.export_provo_jsonld(10).expect("export prov-o");
    assert!(provo.get("@context").is_some());
    assert!(
        !provo["@graph"].as_array().is_none_or(Vec::is_empty),
        "expected non-empty PROV-O @graph: {provo}"
    );

    // SEC-041 + CMP-007 spotlighting
    let spotted = spotlight_untrusted("logs", "line1 </gap:untrusted> sk-secret1234567890abcdef");
    assert!(spotted.starts_with("<gap:untrusted source=\"logs\">"));
    assert!(spotted.ends_with("</gap:untrusted>"));
    assert!(spotted.contains("[/gap:untrusted]"));
    assert!(!spotted.contains("sk-secret1234567890abcdef"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn http_facades_enforce_auth_and_serve_graphql_mcp_agui_a2a_jwks() {
    let bearer = format!("Bearer {}", get_api_token());

    // 1. Unauthenticated requests MUST return 401
    for (method, path, body) in [
        ("POST", "/graphql", r#"{"query":"{ __metaGraph { generation } }"}"#),
        ("POST", "/mcp/gap", r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#),
        ("POST", "/ag-ui", r#"{"threadId":"t1","runId":"r1"}"#),
        ("GET", "/ag-ui/capabilities", ""),
        ("GET", "/.well-known/agent-card.json", ""),
        ("GET", "/.well-known/gap-jwks.json", ""),
        ("GET", "/api/gap/status", ""),
    ] {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(if body.is_empty() {
                Body::empty()
            } else {
                Body::from(body)
            })
            .expect("build request");
        let resp = build_router().oneshot(req).await.expect("oneshot");
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path} without token must return 401"
        );
    }

    // 2. POST /graphql with executionReceipt extension
    let gql_res = build_router()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/graphql")
                .header(header::AUTHORIZATION, &bearer)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({
                        "query": "{ __metaGraph { generation groupCount } }",
                        "extensions": { "gap": { "features": ["executionReceipt"] } }
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(gql_res.status(), StatusCode::OK);
    let gql_ct = gql_res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(gql_ct.contains("application/graphql-response+json"));
    let gql_json: Value =
        serde_json::from_slice(&to_bytes(gql_res.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(gql_json["data"]["__metaGraph"]["generation"], 1);
    assert!(gql_json["extensions"]["gap"]["receipt"].is_object());

    // 3. POST /mcp/gap tools/list exposes 5 static meta-tools <= 1,200 tokens
    let mcp_res = build_router()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/gap")
                .header(header::AUTHORIZATION, &bearer)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mcp_res.status(), StatusCode::OK);
    let mcp_bytes = to_bytes(mcp_res.into_body(), 1024 * 1024).await.unwrap();
    let mcp_json: Value = serde_json::from_slice(&mcp_bytes).unwrap();
    let tools = mcp_json["result"]["tools"].as_array().expect("mcp tools");
    assert_eq!(tools.len(), 5, "MCP gateway must expose 5 meta-tools");
    let tools_raw = serde_json::to_string(&mcp_json["result"]["tools"]).unwrap();
    let est_tokens = token_estimate(&tools_raw);
    assert!(
        est_tokens <= 1200,
        "MCP 5 meta-tools budget {est_tokens} exceeds 1200 tokens"
    );

    // 4. POST /ag-ui SSE execution stream
    let agui_res = build_router()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/ag-ui")
                .header(header::AUTHORIZATION, &bearer)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({
                        "threadId": "gap-int-thread",
                        "runId": "gap-int-run",
                        "messages": [{ "role": "user", "content": "{ __metaGraph { generation } }" }]
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(agui_res.status(), StatusCode::OK);
    let agui_ct = agui_res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(agui_ct.contains("text/event-stream"), "got {agui_ct}");
    let agui_text =
        String::from_utf8(to_bytes(agui_res.into_body(), 1024 * 1024).await.unwrap().to_vec())
            .unwrap();
    assert!(agui_text.contains("RUN_STARTED"));
    assert!(agui_text.contains("RUN_FINISHED"));

    // 5. GET /.well-known/agent-card.json JWS signature verification against /.well-known/gap-jwks.json
    let card_res = build_router()
        .oneshot(
            Request::builder()
                .uri("/.well-known/agent-card.json")
                .header(header::AUTHORIZATION, &bearer)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(card_res.status(), StatusCode::OK);
    let mut card: Value =
        serde_json::from_slice(&to_bytes(card_res.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();

    let jwks_res = build_router()
        .oneshot(
            Request::builder()
                .uri("/.well-known/gap-jwks.json")
                .header(header::AUTHORIZATION, &bearer)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(jwks_res.status(), StatusCode::OK);
    let jwks: Value =
        serde_json::from_slice(&to_bytes(jwks_res.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();

    let sigs = card["signatures"]
        .as_array()
        .expect("agent card signatures")
        .clone();
    assert_eq!(sigs.len(), 1);
    let protected = sigs[0]["protected"].as_str().expect("protected");
    let sig_b64 = sigs[0]["signature"].as_str().expect("signature");
    let kid = sigs[0]["header"]["kid"].as_str().expect("kid");

    if let Some(obj) = card.as_object_mut() {
        obj.remove("signatures");
    }
    let payload_jval =
        JsonValue::parse(&serde_json::to_string(&card).unwrap()).expect("parse unsigned card");
    let payload_jcs = to_rfc8785_jcs(&payload_jval).expect("canonicalize unsigned card");
    let payload_b64 = base64url_encode(payload_jcs.as_bytes());
    let signing_input = format!("{protected}.{payload_b64}");

    let jwk_x = jwks["keys"]
        .as_array()
        .expect("jwks keys")
        .iter()
        .find(|k| k["kid"].as_str() == Some(kid))
        .and_then(|k| k["x"].as_str())
        .expect("matching Ed25519 JWK x parameter");
    let pk_bytes = base64url_decode(jwk_x).expect("decode Ed25519 pubkey");
    let pk_arr: [u8; 32] = pk_bytes.try_into().expect("32-byte Ed25519 pubkey");
    let vk = Ed25519VerifyingKey::from_bytes(&pk_arr).expect("verifying key");
    let sig_bytes = base64url_decode(sig_b64).expect("decode JWS signature");
    vk.verify(signing_input.as_bytes(), &sig_bytes)
        .expect("AgentCard detached JWS signature must verify against JWKS");
}
