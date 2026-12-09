//! ColimaUI Native GraphProtocol (`GAP v1.2.6` / `M15`) Supergraph Gateway.
//!
//! Powered directly by `gap_server::EmbeddedGatewayBuilder` with 7 in-process NGC branches
//! (`system`, `colima`, `docker`, `k8s`, `security`, `net`, `kb`), Dual-Mode A2A text agent
//! handling, non-generative System-1 decision evaluation (`Query.gap.decide`), Cedar four-eyes
//! authorization, and hybrid Ed25519 + ML-DSA-65 W3C VC v2.0 execution receipts.

pub mod a2a_agent;
pub mod branches;
pub mod decision;
pub mod receipts;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use gap_core::config::GapConfig;
use gap_core::context::{
    Budget, Principal, PrincipalKind, RequestContext, TraceCtx,
};
use gap_core::decision::{DecideBatchRequest, DecisionBatchView};
use gap_core::ids::{IdempotencyKey, TenantId};
use gap_core::snapshot::{OpKind, TrustTier};
use gap_core::traits::{GraphqlEngine, GraphqlRequest, GraphqlResponse};
use gap_sec::audit::{ReceiptDecision, TaintSummary};
use gap_sec::authn::crypto::hash::{blake3_hash, hex_encode};
use gap_sec::authz::DEFAULT_CEDAR_SCHEMA;
use gap_server::{EmbeddedGateway, EmbeddedGatewayBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::OnceCell;

use self::a2a_agent::ColimaAiA2aTextHandler;
use self::branches::colima::ColimaConnector;
use self::branches::docker::DockerConnector;
use self::branches::k8s::K8sConnector;
use self::branches::kb::KbConnector;
use self::branches::net::NetConnector;
use self::branches::security::SecurityConnector;
use self::branches::system::SystemConnector;
use self::decision::ColimaDecisionService;
use self::receipts::{GapReceiptStore, ReceiptSignInput};

const GATEWAY_DEADLINE_SECS: u64 = 300;
const GATEWAY_BUDGET_UNITS: u32 = 50_000;
const DESKTOP_HUMAN_ID: &str = "colima-desktop-human";

/// Canonical v1.2.6 HTTP/SSE/protocol endpoints advertised by [`GapStatusSummary`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapEndpointsSummary {
    pub graphql: String,
    pub graphql_stream: String,
    pub mcp: String,
    pub a2a: String,
    pub agent_card: String,
    pub ag_ui: String,
    pub ag_ui_capabilities: String,
    pub jwks: String,
}

impl Default for GapEndpointsSummary {
    fn default() -> Self {
        Self {
            graphql: "/graphql".to_owned(),
            graphql_stream: "/graphql/stream".to_owned(),
            mcp: "/mcp".to_owned(),
            a2a: "/a2a".to_owned(),
            agent_card: "/.well-known/agent-card.json".to_owned(),
            ag_ui: "/ag-ui".to_owned(),
            ag_ui_capabilities: "/ag-ui/capabilities".to_owned(),
            jwks: "/.well-known/gap-jwks.json".to_owned(),
        }
    }
}

/// Live GraphProtocol gateway status DTO (`camelCase`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapStatusSummary {
    pub protocol_version: String,
    pub issuer: String,
    pub snapshot_generation: u64,
    pub branch_set_hash: String,
    pub branch_count: usize,
    pub operation_count: usize,
    pub read_only_count: usize,
    pub mutating_count: usize,
    pub policy_version_hex: String,
    pub policy_version_u64: u64,
    pub ed25519_key_id: String,
    pub mldsa65_key_id: String,
    pub receipt_count: u64,
    pub peer_inbound: bool,
    pub warnings: Vec<String>,
    pub endpoints: GapEndpointsSummary,
}

/// GraphQL execution request passed into [`ColimaGapGateway::execute_local`] or `gap_execute` IPC.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapExecuteRequest {
    pub query: String,
    #[serde(default)]
    pub variables: Map<String, Value>,
    #[serde(default)]
    pub operation_name: Option<String>,
    #[serde(default)]
    pub include_receipt: bool,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub approved_by: Option<String>,
    #[serde(default)]
    pub approval_id: Option<String>,
    #[serde(default)]
    pub extensions: Option<Value>,
}

/// GraphQL error item returned inside [`GapExecuteResponse`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapErrorView {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Value>,
}

/// Typed GraphQL execution response envelope (`camelCase`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapExecuteResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<GapErrorView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Value>,
}

/// ColimaUI's embedded `GraphProtocol v1.2.6` supergraph runtime.
pub struct ColimaGapGateway {
    gateway: EmbeddedGateway,
    pub receipts: Arc<GapReceiptStore>,
    peer_inbound: bool,
    tenant: TenantId,
    policy_version_hex: String,
}

impl std::fmt::Debug for ColimaGapGateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ColimaGapGateway")
            .field("peer_inbound", &self.peer_inbound)
            .field("tenant", &self.tenant.as_str())
            .field("policy_version_hex", &self.policy_version_hex)
            .finish_non_exhaustive()
    }
}

static GLOBAL_GATEWAY: OnceCell<Arc<ColimaGapGateway>> = OnceCell::const_new();
static ACTIVE_TEST_OVERRIDE: OnceLock<RwLock<Option<Weak<ColimaGapGateway>>>> = OnceLock::new();

fn test_override_lock() -> &'static RwLock<Option<Weak<ColimaGapGateway>>> {
    ACTIVE_TEST_OVERRIDE.get_or_init(|| RwLock::new(None))
}

/// Installs an active gateway override for the current test process so internal branch lookups
/// (`system.gapStatus`, `system.gapApprovals`, etc.) hit the test's isolated TempDir gateway.
pub fn set_active_gateway_for_test(gw: &Arc<ColimaGapGateway>) {
    if let Ok(mut guard) = test_override_lock().write() {
        *guard = Some(Arc::downgrade(gw));
    }
}

fn default_gateway_dir() -> PathBuf {
    if crate::path_util::is_test_environment() {
        std::env::temp_dir().join(format!("cui-test-gap-gw-{}", std::process::id()))
    } else {
        crate::path_util::app_data_dir().join("gap")
    }
}

fn default_a2a_base_url() -> String {
    let port = crate::cli_engine::client::parse_recorded_port(
        &fs::read_to_string(crate::path_util::app_data_dir().join("api_port")).unwrap_or_default(),
    )
    .unwrap_or(11420);
    format!("http://127.0.0.1:{port}")
}

fn colima_cedar_policies() -> &'static str {
    r#"
@id("colima-permit-tenant-actions")
permit (
    principal,
    action in [
        Action::"Discover",
        Action::"Execute",
        Action::"Traverse",
        Action::"Mutate",
        Action::"SubmitTask",
        Action::"DecideApproval",
        Action::"CancelTask",
        Action::"ProposeSource",
        Action::"DecideProposal",
        Action::"AdminSchema"
    ],
    resource
) when {
    principal.tenant == resource.tenant
};

@id("forbid-mutate-irreversible-or-unknown-unapproved")
forbid (
    principal,
    action == Action::"Mutate",
    resource
) when {
    (resource.sideEffect == "IRREVERSIBLE" || resource.sideEffect == "UNKNOWN")
        && !(principal.kind == "human" && principal.id == "colima-desktop-human")
        && !(context.approved && context.approverIsDifferent)
        && !context.isCompensation
};

@id("forbid-mutate-untrusted-t2")
forbid (
    principal,
    action == Action::"Mutate",
    resource
) when {
    resource.trust == "T2"
        && !context.isCompensation
};

@id("forbid-mutate-rule-of-two-high-risk")
forbid (
    principal,
    action == Action::"Mutate",
    resource
) when {
    context.riskScore >= 100
        && !(context.approved && context.approverIsDifferent)
        && !context.isCompensation
};
"#
}

fn colima_auto_approve_policy() -> &'static str {
    r#"
@id("permit-auto-approve-desktop-human")
permit (
    principal,
    action == Action::"Mutate",
    resource
) when {
    principal.tenant == resource.tenant
        && principal.kind == "human"
        && principal.id == "colima-desktop-human"
};
"#
}

fn build_gap_toml(api_tokens: &[(&str, &str)]) -> String {
    let mut toml = String::from(
        r#"
profile = "dev"

[auth]
allow_anonymous = false

[gateway]
graphql_field_suggestions = false

[security]
policy_dir = "policies"
four_eyes_approval = true

[limits]
request_deadline_ms = 300000
max_response_body_bytes = 16777216

[audit]
issuer = "urn:colima-ui:gap"
"#,
    );

    for (id, raw_secret) in api_tokens {
        let trimmed = raw_secret.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key_hash = hex_encode(&blake3_hash(trimmed.as_bytes()));
        toml.push_str(&format!(
            r#"
[[api_keys]]
id = "{id}"
key_hash = "{key_hash}"
tenant = "default"
scopes = ["read:all", "mutate:run", "tasks:decide", "admin:schema"]
"#
        ));
    }

    toml
}

fn write_policy_files(base_dir: &Path) -> Result<(), String> {
    let policies_dir = base_dir.join("policies");
    let state_dir = base_dir.join("state");
    fs::create_dir_all(&policies_dir)
        .map_err(|e| format!("failed to create {}: {e}", policies_dir.display()))?;
    fs::create_dir_all(&state_dir)
        .map_err(|e| format!("failed to create {}: {e}", state_dir.display()))?;

    fs::write(policies_dir.join("schema.cedarschema"), DEFAULT_CEDAR_SCHEMA)
        .map_err(|e| format!("failed to write schema.cedarschema: {e}"))?;
    fs::write(
        policies_dir.join("auto-approve.cedar"),
        colima_auto_approve_policy(),
    )
    .map_err(|e| format!("failed to write auto-approve.cedar: {e}"))?;

    Ok(())
}

impl ColimaGapGateway {
    /// Builds a full native `EmbeddedGateway` in `base_dir` with explicit API keys and peer toggle.
    pub async fn build_with_options(
        base_dir: &Path,
        api_tokens: &[(&str, &str)],
        peer_inbound: bool,
        a2a_base_url: Option<&str>,
    ) -> Result<Self, String> {
        fs::create_dir_all(base_dir)
            .map_err(|e| format!("failed to prepare GAP base dir {}: {e}", base_dir.display()))?;
        write_policy_files(base_dir)?;

        let receipts = Arc::new(GapReceiptStore::new_in_dir(base_dir)?);
        let toml = build_gap_toml(api_tokens);
        let cfg = GapConfig::from_toml_str(&toml)
            .map_err(|e| format!("invalid GAP configuration: {e}"))?;

        let policies_src = colima_cedar_policies();
        let policy_version_hex = hex_encode(&blake3_hash(policies_src.as_bytes()));
        let base_url = a2a_base_url.map_or_else(default_a2a_base_url, str::to_owned);

        let builder = EmbeddedGatewayBuilder::from_config(cfg)
            .with_base_dir(base_dir)
            .with_sqlite_path(base_dir.join("state/gap.db"))
            .with_branch("system", TrustTier::T0, SystemConnector::new())
            .map_err(|e| format!("failed to attach `system` branch: {e}"))?
            .with_branch("colima", TrustTier::T0, ColimaConnector::new())
            .map_err(|e| format!("failed to attach `colima` branch: {e}"))?
            .with_branch("docker", TrustTier::T0, DockerConnector::new())
            .map_err(|e| format!("failed to attach `docker` branch: {e}"))?
            .with_branch("k8s", TrustTier::T1, K8sConnector::new())
            .map_err(|e| format!("failed to attach `k8s` branch: {e}"))?
            .with_branch("security", TrustTier::T1, SecurityConnector::new())
            .map_err(|e| format!("failed to attach `security` branch: {e}"))?
            .with_branch("net", TrustTier::T0, NetConnector::new())
            .map_err(|e| format!("failed to attach `net` branch: {e}"))?
            .with_branch("kb", TrustTier::T0, KbConnector::new())
            .map_err(|e| format!("failed to attach `kb` branch: {e}"))?
            .with_a2a_text_agent(Arc::new(ColimaAiA2aTextHandler::new()))
            .with_decision_service(Arc::new(ColimaDecisionService::new()))
            .with_a2a_base_url(base_url)
            .with_peer_inbound(peer_inbound)
            .with_peer_inbound_require_mtls(false)
            .with_cedar_policy(policies_src)
            .map_err(|e| format!("failed to compile Cedar policy set: {e}"))?;

        let gateway = builder
            .build()
            .await
            .map_err(|e| format!("EmbeddedGateway build failed: {e}"))?;

        Ok(Self {
            gateway,
            receipts,
            peer_inbound,
            tenant: TenantId::default_tenant(),
            policy_version_hex,
        })
    }

    pub fn gateway(&self) -> &EmbeddedGateway {
        &self.gateway
    }

    /// Computes live [`GapStatusSummary`] directly from the pinned supergraph snapshot.
    pub fn status_summary(&self) -> GapStatusSummary {
        let snap = self.gateway.assembled().snapshot_handle.pin();
        let mut operation_count = 0usize;
        let mut read_only_count = 0usize;
        let mut mutating_count = 0usize;

        for branch in snap.branches.values() {
            for op in &branch.operations {
                operation_count += 1;
                match op.kind {
                    OpKind::Mutation | OpKind::Task => mutating_count += 1,
                    OpKind::Query | OpKind::Subscription => read_only_count += 1,
                }
            }
        }

        let warnings = self
            .gateway
            .warnings()
            .iter()
            .map(|w| format!("{w:?}"))
            .collect();

        GapStatusSummary {
            protocol_version: "1.2.6".to_owned(),
            issuer: self.receipts.issuer().to_owned(),
            snapshot_generation: snap.generation,
            branch_set_hash: hex_encode(&snap.branch_set_hash),
            branch_count: snap.branches.len(),
            operation_count,
            read_only_count,
            mutating_count,
            policy_version_hex: self.policy_version_hex.clone(),
            policy_version_u64: snap.policy_version,
            ed25519_key_id: self.receipts.ed25519_key_id().to_owned(),
            mldsa65_key_id: self.receipts.mldsa65_key_id().to_owned(),
            receipt_count: self.receipts.receipt_count(),
            peer_inbound: self.peer_inbound,
            warnings,
            endpoints: GapEndpointsSummary::default(),
        }
    }

    fn build_desktop_context(
        &self,
        idempotency_key: Option<&str>,
    ) -> Result<RequestContext, String> {
        let mut principal = Principal::new(
            DESKTOP_HUMAN_ID,
            PrincipalKind::Human,
            self.tenant.clone(),
        );
        principal.scopes = BTreeSet::from([
            "read:all".to_owned(),
            "mutate:run".to_owned(),
            "tasks:decide".to_owned(),
            "admin:schema".to_owned(),
        ]);

        let idem = match idempotency_key.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => Some(
                IdempotencyKey::new(raw)
                    .map_err(|e| format!("invalid idempotency key: {e}"))?,
            ),
            None => None,
        };

        let snap = self.gateway.assembled().snapshot_handle.pin();
        let deadline = Instant::now() + Duration::from_secs(GATEWAY_DEADLINE_SECS);
        RequestContext::try_new(
            uuid::Uuid::now_v7(),
            self.tenant.clone(),
            principal,
            deadline,
            Budget::new(GATEWAY_BUDGET_UNITS),
            TraceCtx::generate_root(true),
            0,
            idem,
            snap,
        )
        .map_err(|e| format!("failed to build GAP RequestContext: {}", e.message()))
    }

    /// Executes a GAP-QL document in-process as `colima-desktop-human` (`INV-03`).
    pub async fn execute_local(&self, req: GapExecuteRequest) -> GapExecuteResponse {
        let ctx = match self.build_desktop_context(req.idempotency_key.as_deref()) {
            Ok(c) => c,
            Err(msg) => {
                return GapExecuteResponse {
                    data: None,
                    errors: vec![GapErrorView {
                        message: msg,
                        code: Some("GAP_VALIDATION_ERROR".to_owned()),
                        extensions: None,
                    }],
                    extensions: None,
                };
            }
        };

        let mut ext_map = req
            .extensions
            .as_ref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        let mut gap_ext = ext_map
            .get("gap")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        if req.dry_run {
            gap_ext.insert("dryRun".to_owned(), Value::Bool(true));
        }
        if let Some(ref key) = req.idempotency_key {
            if !key.trim().is_empty() {
                gap_ext.insert("idempotencyKey".to_owned(), Value::String(key.clone()));
            }
        }
        if req.include_receipt {
            let mut reqs = gap_ext
                .get("requires")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if !reqs
                .iter()
                .any(|v| v.as_str() == Some("executionReceipt"))
            {
                reqs.push(Value::String("executionReceipt".to_owned()));
            }
            gap_ext.insert("requires".to_owned(), Value::Array(reqs));
        }
        if req.approved_by.is_some() || req.approval_id.is_some() {
            let mut approval_obj = gap_ext
                .get("approval")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if let Some(ref by) = req.approved_by {
                approval_obj.insert("approvedBy".to_owned(), Value::String(by.clone()));
            }
            if let Some(ref aid) = req.approval_id {
                approval_obj.insert("approvalId".to_owned(), Value::String(aid.clone()));
            }
            gap_ext.insert("approval".to_owned(), Value::Object(approval_obj));
        }

        if !gap_ext.is_empty() {
            ext_map.insert("gap".to_owned(), Value::Object(gap_ext));
        }

        let gql_req = GraphqlRequest {
            query: Some(req.query.clone()),
            operation_name: req.operation_name.clone(),
            variables: req.variables.clone(),
            extensions: ext_map,
        };

        let request_id = ctx.request_id.to_string();
        let snap_gen = ctx.snapshot.generation;
        let branch_hash = hex_encode(&ctx.snapshot.branch_set_hash);
        let policy_u64 = ctx.snapshot.policy_version;
        let resp: GraphqlResponse = self.gateway.assembled().engine.execute(&ctx, gql_req).await;

        let mut ext_value = if resp.extensions.is_empty() {
            Map::new()
        } else {
            resp.extensions
        };

        if req.include_receipt {
            let has_receipt = ext_value
                .get("executionReceipt")
                .or_else(|| ext_value.get("receipt"))
                .is_some();
            if !has_receipt {
                let op_label = req
                    .operation_name
                    .clone()
                    .unwrap_or_else(|| "gap.execute".to_owned());
                let decision = if resp.errors.is_empty() {
                    ReceiptDecision::Allow
                } else {
                    ReceiptDecision::Deny
                };
                if let Ok(summary) = self.receipts.issue_hybrid_receipt(ReceiptSignInput {
                    request_id,
                    snapshot_generation: snap_gen,
                    branch_set_hash: branch_hash,
                    plan_hash: hex_encode(&blake3_hash(req.query.as_bytes())),
                    policy_version_hex: self.policy_version_hex.clone(),
                    policy_version_u64: policy_u64,
                    decision,
                    actor_chain: vec![DESKTOP_HUMAN_ID.to_owned()],
                    approval_proof_ref: None,
                    branches: Vec::new(),
                    operation_name: op_label,
                    args_json: Value::Object(req.variables),
                    result_json: resp.data.clone().unwrap_or(Value::Null),
                    taint_summary: TaintSummary::default(),
                }) {
                    ext_value.insert("executionReceipt".to_owned(), summary.receipt_json);
                }
            }
        }

        let errors = resp
            .errors
            .into_iter()
            .map(|e| {
                let code = e.extensions.code.to_string();
                let ext = serde_json::to_value(&e.extensions).ok();
                GapErrorView {
                    message: e.message().to_owned(),
                    code: Some(code),
                    extensions: ext,
                }
            })
            .collect();

        GapExecuteResponse {
            data: resp.data,
            errors,
            extensions: if ext_value.is_empty() {
                None
            } else {
                Some(Value::Object(ext_value))
            },
        }
    }

    /// Evaluates a System-1 decision batch directly (`output_tokens == 0`, `GQL-025`).
    pub async fn decide_local(
        &self,
        req: DecideBatchRequest,
    ) -> Result<DecisionBatchView, String> {
        let ctx = self.build_desktop_context(None)?;
        self.gateway
            .decide(&ctx, req)
            .await
            .map_err(|e| format!("System-1 decision error: {}", e.message()))
    }

    /// Queries built-in GAP tasks and pending four-eyes approvals cleanly via `gap.tasks`.
    pub async fn list_approvals(&self) -> Value {
        let res = self
            .execute_local(GapExecuteRequest {
                query: r#"{
                    gap {
                        tasks(first: 50) {
                            nodes {
                                id
                                contextId
                                state
                                pendingApproval {
                                    id
                                    action
                                    summary
                                    sideEffect
                                    expiresAt
                                }
                                createdAt
                                updatedAt
                            }
                        }
                    }
                }"#
                .to_owned(),
                ..GapExecuteRequest::default()
            })
            .await;

        let nodes = res
            .data
            .as_ref()
            .and_then(|d| d.get("gap"))
            .and_then(|g| g.get("tasks"))
            .and_then(|t| t.get("nodes"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let pending: Vec<Value> = nodes
            .iter()
            .filter(|n| {
                n.get("pendingApproval").is_some_and(|p| !p.is_null())
                    || n.get("state").and_then(Value::as_str) == Some("INPUT_REQUIRED")
            })
            .cloned()
            .collect();

        json!({
            "pending": pending,
            "tasks": nodes,
            "errors": res.errors,
        })
    }

    /// Hot-reloads the `k8s` branch using `EmbeddedGateway::register_branch` (`FED-014`, `INV-01`).
    pub async fn hot_reload_k8s_branch(&self) -> Result<u64, String> {
        self.gateway
            .register_branch("k8s", K8sConnector::new(), TrustTier::T1)
            .await
            .map_err(|e| format!("failed to hot-reload `k8s` branch: {e}"))
    }
}

/// Initializes or returns the process-wide default [`ColimaGapGateway`].
pub async fn global_gateway() -> Result<Arc<ColimaGapGateway>, String> {
    GLOBAL_GATEWAY
        .get_or_try_init(|| async {
            crate::commands::knowledge_bank::init_knowledge_bank();
            let base_dir = default_gateway_dir();
            let token = crate::api_server::get_api_token();
            let peer_inbound = crate::commands::knowledge_bank::get_setting("gap_peer_inbound".to_owned())
                .await
                .ok()
                .flatten()
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
            let gw = ColimaGapGateway::build_with_options(
                &base_dir,
                &[("colima-api-client", token.as_str())],
                peer_inbound,
                None,
            )
            .await?;
            Ok(Arc::new(gw))
        })
        .await
        .cloned()
}

/// Returns the active test override if installed, otherwise [`global_gateway`].
pub async fn active_gateway() -> Result<Arc<ColimaGapGateway>, String> {
    if let Ok(guard) = test_override_lock().read() {
        if let Some(ref weak) = *guard {
            if let Some(arc) = weak.upgrade() {
                return Ok(arc);
            }
        }
    }
    global_gateway().await
}

/// Builds an isolated [`ColimaGapGateway`] rooted at `dir` and sets it as the active override.
pub async fn build_gateway_for_test(
    dir: &Path,
    api_tokens: &[(&str, &str)],
    peer_inbound: bool,
) -> Result<Arc<ColimaGapGateway>, String> {
    let gw = Arc::new(
        ColimaGapGateway::build_with_options(
            dir,
            api_tokens,
            peer_inbound,
            Some("http://127.0.0.1:11420"),
        )
        .await?,
    );
    set_active_gateway_for_test(&gw);
    Ok(gw)
}
