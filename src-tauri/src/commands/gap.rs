//! Single Tauri IPC bridge to ColimaUI's embedded `GraphProtocol v1.2.6` supergraph gateway.
//!
//! All control-plane queries, mutations, schema discovery, PQC receipts, and four-eyes approvals
//! execute through [`gap_execute`] and [`gap_decide`].

use gap_core::decision::{DecideBatchRequest, DecisionBatchView};

use crate::gap::{GapExecuteRequest, GapExecuteResponse, active_gateway};

#[tauri::command]
pub async fn gap_execute(request: GapExecuteRequest) -> Result<GapExecuteResponse, String> {
    let gw = active_gateway().await?;
    Ok(gw.execute_local(request).await)
}

#[tauri::command]
pub async fn gap_decide(request: DecideBatchRequest) -> Result<DecisionBatchView, String> {
    let gw = active_gateway().await?;
    gw.decide_local(request).await
}
