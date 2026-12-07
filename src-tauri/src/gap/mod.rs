//! ColimaUI Native GraphProtocol (`GAP v1.2.4`) Supergraph Core Engine.

pub mod a2a_v1;
pub mod agui_facade;
pub mod catalog;
pub mod executor;
pub mod mcp_facade;
pub mod policy;
pub mod receipts;
pub mod schema;

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use gap_ql::{Schema, Valid};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::gap::catalog::GapCatalog;
use crate::gap::executor::{
    ApprovalRecord, GapExplainReport, IdempotencyEntry, PendingApprovalItem, TaskRecord,
};
use crate::gap::policy::GapPolicyEngine;
use crate::gap::receipts::GapReceiptStore;

/// Endpoint inventory advertised by [`GapStatusSummary`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapEndpointsSummary {
    pub graphql: String,
    pub mcp_gap: String,
    pub ag_ui: String,
    pub ag_ui_capabilities: String,
    pub agent_card: String,
    pub jwks: String,
}

impl Default for GapEndpointsSummary {
    fn default() -> Self {
        Self {
            graphql: "/graphql".to_string(),
            mcp_gap: "/mcp/gap".to_string(),
            ag_ui: "/ag-ui".to_string(),
            ag_ui_capabilities: "/ag-ui/capabilities".to_string(),
            agent_card: "/.well-known/agent-card.json".to_string(),
            jwks: "/.well-known/gap-jwks.json".to_string(),
        }
    }
}

/// Gateway health, snapshot, policy, and key summary DTO (`camelCase`).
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
    pub pending_approvals: usize,
    pub receipt_count: u64,
    pub endpoints: GapEndpointsSummary,
}

/// GraphQL execution request passed into [`GapGateway::execute`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapExecuteRequest {
    pub query: String,
    #[serde(default)]
    pub variables: serde_json::Map<String, serde_json::Value>,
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
    pub extensions: Option<serde_json::Value>,
}

/// Typed GraphQL execution response envelope (`camelCase`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapExecuteResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<serde_json::Value>,
    #[serde(default)]
    pub extensions: serde_json::Value,
}

/// Core GraphProtocol v1.2.4 supergraph gateway singleton state.
pub struct GapGateway {
    pub catalog: Arc<GapCatalog>,
    pub schema: Valid<Schema>,
    pub schema_sdl_text: String,
    pub policy: Arc<GapPolicyEngine>,
    pub receipts: Arc<GapReceiptStore>,
    pub(crate) approvals: Mutex<VecDeque<ApprovalRecord>>,
    pub(crate) tasks: Mutex<VecDeque<TaskRecord>>,
    pub(crate) idempotency_cache: Mutex<BTreeMap<String, IdempotencyEntry>>,
}

static GATEWAY_SINGLETON: OnceLock<Result<Arc<GapGateway>, String>> = OnceLock::new();

/// Returns the process-wide pinned [`GapGateway`] instance.
pub fn gateway() -> Result<Arc<GapGateway>, String> {
    GATEWAY_SINGLETON
        .get_or_init(|| GapGateway::new_default().map(Arc::new))
        .clone()
}

impl GapGateway {
    /// Initializes a gateway backed by ColimaUI's default receipt/key store (test-isolated automatically).
    pub fn new_default() -> Result<Self, String> {
        let receipts = Arc::new(GapReceiptStore::new_default()?);
        Self::with_receipts(receipts)
    }

    /// Initializes a gateway storing receipts and keys under `dir` (primarily for isolated tests).
    pub fn new_in_dir(dir: &Path) -> Result<Self, String> {
        let receipts = Arc::new(GapReceiptStore::new_in_dir(dir)?);
        Self::with_receipts(receipts)
    }

    fn with_receipts(receipts: Arc<GapReceiptStore>) -> Result<Self, String> {
        let catalog = Arc::new(GapCatalog::new());
        let schema = schema::build_supergraph_schema()?;
        let schema_sdl_text = schema::schema_sdl(&schema);
        let policy = Arc::new(GapPolicyEngine::new()?);

        Ok(Self {
            catalog,
            schema,
            schema_sdl_text,
            policy,
            receipts,
            approvals: Mutex::new(VecDeque::new()),
            tasks: Mutex::new(VecDeque::new()),
            idempotency_cache: Mutex::new(BTreeMap::new()),
        })
    }

    /// Returns the full composed supergraph SDL.
    pub fn schema_sdl(&self) -> &str {
        &self.schema_sdl_text
    }

    /// Returns current gateway health, snapshot generation, Cedar policy hash, and key metadata.
    pub fn status(&self) -> GapStatusSummary {
        let pending_approvals = self.approvals.lock().map_or(0, |q| {
            q.iter().filter(|r| r.item.status == "PENDING").count()
        });

        GapStatusSummary {
            protocol_version: "1.2.4".to_string(),
            issuer: self.receipts.issuer().to_string(),
            snapshot_generation: self.catalog.snapshot.generation,
            branch_set_hash: self.catalog.snapshot.branch_set_hash.clone(),
            branch_count: self.catalog.branches.len(),
            operation_count: self.catalog.operations.len(),
            read_only_count: self.catalog.read_only_count(),
            mutating_count: self.catalog.mutating_count(),
            policy_version_hex: self.policy.policy_version_hex().to_string(),
            policy_version_u64: self.policy.policy_version_u64(),
            ed25519_key_id: self.receipts.ed25519_key_id().to_string(),
            mldsa65_key_id: self.receipts.mldsa65_key_id().to_string(),
            pending_approvals,
            receipt_count: self.receipts.receipt_count(),
            endpoints: GapEndpointsSummary::default(),
        }
    }

    /// Returns the L0 MetaGraph payload (`generation`, `branchSetHash`, `groupCount`, `tokensEstimate`, `branches`).
    pub fn metagraph_json(&self) -> serde_json::Value {
        self.catalog.metagraph_json()
    }

    /// Returns all registered branch operations as a JSON array (`gap://operations`).
    pub fn operations_catalog_json(&self) -> serde_json::Value {
        self.catalog.operations_json()
    }

    /// Searches catalog operations by lexical overlap (`gap_search` / `__search`).
    pub fn search(&self, query: &str, kinds: Option<&[String]>, limit: usize) -> serde_json::Value {
        serde_json::to_value(self.catalog.search_catalog(query, kinds, limit)).unwrap_or_else(
            |_| json!({ "query": query, "totalHits": 0, "tokensEstimate": 16, "hits": [] }),
        )
    }

    /// Computes static cost, depth, alias, and Cedar policy explanation for a document.
    pub fn explain(
        &self,
        query: &str,
        variables: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<GapExplainReport, String> {
        executor::explain_query(self, query, variables)
    }

    /// Executes a GraphQL query or mutation with limits, Cedar policy checks, and optional receipt.
    pub async fn execute(&self, req: GapExecuteRequest) -> serde_json::Value {
        executor::execute_request(self, req).await
    }

    /// Returns schema overview, type SDLs, and/or operation catalog for `gap_describe` and resources.
    pub fn describe_types(
        &self,
        overview: bool,
        types: &[String],
        operations: bool,
    ) -> serde_json::Value {
        let mut out = serde_json::Map::new();
        if overview {
            out.insert("overview".to_string(), self.metagraph_json());
        }
        if !types.is_empty() {
            let described = schema::describe_types(&self.schema, types, 2);
            let combined_sdl = described
                .iter()
                .filter_map(|v| v.get("sdl").and_then(|s| s.as_str()))
                .collect::<Vec<_>>()
                .join("\n\n");
            out.insert("types".to_string(), serde_json::Value::Array(described));
            out.insert("sdl".to_string(), json!(combined_sdl));
        }
        if operations {
            out.insert("operations".to_string(), self.operations_catalog_json());
        }
        serde_json::Value::Object(out)
    }

    /// Lists all pending and recently decided approval items (newest first).
    pub fn list_approvals(&self) -> Vec<PendingApprovalItem> {
        self.approvals
            .lock()
            .map_or_default(|q| q.iter().rev().map(|r| r.item.clone()).collect())
    }

    /// Lists recent tasks as a JSON array.
    pub fn list_tasks_json(&self) -> serde_json::Value {
        let items = self.list_tasks_slice(50);
        serde_json::Value::Array(items)
    }

    pub(crate) fn list_tasks_slice(&self, limit: usize) -> Vec<serde_json::Value> {
        let cap = limit.clamp(1, 100);
        let guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .rev()
            .take(cap)
            .map(task_record_to_graphql)
            .collect()
    }

    /// Looks up a single task or approval record by ID or taskId.
    pub fn get_task_json(&self, id: &str) -> Option<serde_json::Value> {
        if let Ok(guard) = self.tasks.lock() {
            if let Some(t) = guard
                .iter()
                .find(|t| t.id == id || t.approval_id.as_deref() == Some(id))
            {
                return Some(task_record_to_graphql(t));
            }
        }
        if let Ok(guard) = self.approvals.lock() {
            if let Some(a) = guard
                .iter()
                .find(|r| r.item.id == id || r.item.task_id == id)
            {
                return serde_json::to_value(&a.item).ok();
            }
        }
        None
    }

    /// Approves or denies a pending irreversible operation (`APPROVE` | `DENY`).
    pub async fn decide_approval(
        &self,
        approval_id: &str,
        decision: &str,
        note: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        executor::decide_approval_inner(self, approval_id, decision, note).await
    }
}

fn task_record_to_graphql(t: &TaskRecord) -> serde_json::Value {
    json!({
        "id": t.id,
        "contextId": serde_json::Value::Null,
        "state": t.state,
        "strategy": t.strategy,
        "steps": [],
        "artifacts": [],
        "pendingApproval": serde_json::Value::Null,
        "createdAt": t.created_at,
        "updatedAt": t.updated_at,
        "deadlineAt": serde_json::Value::Null,
        "lastSeq": 1,
        "error": t.error.as_ref().map(|m| json!({
            "code": "GAP_TASK_ERROR",
            "message": m,
            "retryable": false,
        })),
        "operation": t.operation,
        "branch": t.branch,
        "approvalId": t.approval_id,
        "result": t.result,
    })
}
