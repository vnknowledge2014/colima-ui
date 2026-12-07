//! Tauri IPC commands (`#[tauri::command]`) for GraphProtocol (`GAP v1.2.4`).
//!
//! Exposes all 11 GAP commands with camelCase Tauri argument bindings matching
//! `src/lib/api/gap.ts` and `src/lib/api/invoke-args.test.ts`:
//! `gap_status`, `gap_metagraph`, `gap_search`, `gap_execute`, `gap_explain`,
//! `gap_list_receipts`, `gap_verify_receipt`, `gap_list_approvals`,
//! `gap_decide_approval`, `gap_export_pubkey`, `gap_export_provo`.

use serde_json::{Map, Value};

use crate::gap::receipts::{GatewayPubkeyExport, ReceiptVerifyReport, StoredReceiptSummary};
use crate::gap::{gateway, GapExecuteRequest};

pub(crate) fn parse_variables_object(
    variables: Option<Value>,
) -> Result<Map<String, Value>, String> {
    match variables {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(map)) => Ok(map),
        Some(_) => Err("GraphQL `variables` must be a JSON object".to_owned()),
    }
}

/// Return a high-level status summary of the ColimaUI GAP v1.2.4 gateway.
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn gap_status() -> Result<Value, String> {
    let gw = gateway()?;
    serde_json::to_value(gw.status()).map_err(|e| e.to_string())
}

/// Return the L0 MetaGraph overview of all 8 ColimaUI branches.
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn gap_metagraph() -> Result<Value, String> {
    let gw = gateway()?;
    Ok(gw.metagraph_json())
}

/// Search GAP operations, GraphQL types, fields, and branches by intent.
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn gap_search(query: String, limit: Option<usize>) -> Result<Value, String> {
    let gw = gateway()?;
    let bounded_limit = limit.unwrap_or(8).clamp(1, 50);
    Ok(gw.search(&query, None, bounded_limit))
}

/// Execute a GAP-QL query or mutation with optional receipt generation, dry-run, and approval metadata.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn gap_execute(
    query: String,
    variables: Option<Value>,
    operation_name: Option<String>,
    include_receipt: Option<bool>,
    dry_run: Option<bool>,
    idempotency_key: Option<String>,
    approved_by: Option<String>,
    approval_id: Option<String>,
) -> Result<Value, String> {
    if query.trim().is_empty() {
        return Err("GraphQL query must not be empty".to_owned());
    }
    let vars = parse_variables_object(variables)?;
    let gw = gateway()?;
    let req = GapExecuteRequest {
        query,
        variables: vars,
        operation_name,
        include_receipt: include_receipt.unwrap_or(false),
        dry_run: dry_run.unwrap_or(false),
        idempotency_key,
        approved_by,
        approval_id,
        extensions: None,
    };
    Ok(gw.execute(req).await)
}

/// Dry-run static validation, complexity/cost analysis, and Cedar policy preview for a GAP-QL document.
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn gap_explain(query: String, variables: Option<Value>) -> Result<Value, String> {
    let vars = parse_variables_object(variables)?;
    let gw = gateway()?;
    let report = gw.explain(&query, &vars)?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

/// List recent W3C VC v2.0 + ML-DSA-65 execution receipts from the BLAKE3 audit log.
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn gap_list_receipts(limit: Option<usize>) -> Result<Vec<StoredReceiptSummary>, String> {
    let gw = gateway()?;
    gw.receipts.list_receipts(limit.unwrap_or(20).clamp(1, 200))
}

/// Verify an execution receipt JSON offline against classical Ed25519, optional ML-DSA-65, and Merkle anchor.
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn gap_verify_receipt(
    receipt_json: String,
    require_pqc: Option<bool>,
    expected_policy_version: Option<String>,
) -> Result<ReceiptVerifyReport, String> {
    if receipt_json.trim().is_empty() {
        return Err("Receipt JSON must not be empty".to_owned());
    }
    let gw = gateway()?;
    Ok(gw.receipts.verify_receipt_json(
        &receipt_json,
        require_pqc.unwrap_or(false),
        expected_policy_version.as_deref(),
    ))
}

/// List pending and recently decided human-in-the-loop mutation approvals.
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn gap_list_approvals() -> Result<Value, String> {
    let gw = gateway()?;
    serde_json::to_value(gw.list_approvals()).map_err(|e| e.to_string())
}

/// Approve or deny a pending irreversible GAP mutation approval request.
#[tauri::command]
pub async fn gap_decide_approval(
    approval_id: String,
    decision: String,
    note: Option<String>,
) -> Result<Value, String> {
    let gw = gateway()?;
    gw.decide_approval(&approval_id, &decision, note.as_deref())
        .await
}

/// Export the gateway's Ed25519 and ML-DSA-65 public keys and JWK Set.
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn gap_export_pubkey() -> Result<GatewayPubkeyExport, String> {
    let gw = gateway()?;
    Ok(gw.receipts.export_pubkeys())
}

/// Export recent GAP audit entries as W3C PROV-O JSON-LD provenance graph.
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn gap_export_provo(limit: Option<usize>) -> Result<Value, String> {
    let gw = gateway()?;
    gw.receipts
        .export_provo_jsonld(limit.unwrap_or(20).clamp(1, 200))
}
