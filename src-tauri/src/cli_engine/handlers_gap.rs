//! Dual-transport (`HttpOrDirect`) CLI handlers for `cui gap ...` subcommands.
//!
//! Uses local Desktop HTTP API (`/api/gap/*`) when ColimaUI Desktop is running and falls back
//! transparently to direct in-process `crate::commands::gap` calls when offline.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use crate::commands::gap as gap_cmds;

use super::client::{DesktopClient, HttpOutcome};
use super::output::{print_human_value, print_json_ok, truncate};

const MAX_CLI_INPUT_BYTES: u64 = 4 * 1024 * 1024;

async fn http_get_or<F, Fut, T>(
    client: Option<&DesktopClient>,
    path: &str,
    query: &[(&str, &str)],
    timeout: Duration,
    direct: F,
) -> Result<Value, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
    T: serde::Serialize,
{
    if let Some(c) = client {
        match c.get(path, query, timeout).await {
            HttpOutcome::Ok(v) => return Ok(v),
            HttpOutcome::ApiErr(e) => return Err(e),
            HttpOutcome::Unavailable(_) => {}
        }
    }
    let val = direct().await?;
    serde_json::to_value(val).map_err(|e| e.to_string())
}

async fn http_post_or<F, Fut, T>(
    client: Option<&DesktopClient>,
    path: &str,
    body: &Value,
    timeout: Duration,
    direct: F,
) -> Result<Value, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
    T: serde::Serialize,
{
    if let Some(c) = client {
        match c.post_json(path, &[], body, timeout).await {
            HttpOutcome::Ok(v) => return Ok(v),
            HttpOutcome::ApiErr(e) => return Err(e),
            HttpOutcome::Unavailable(_) => {}
        }
    }
    let val = direct().await?;
    serde_json::to_value(val).map_err(|e| e.to_string())
}

fn read_bounded_utf8_file(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("Failed to inspect `{}`: {e}", path.display()))?;
    if meta.len() > MAX_CLI_INPUT_BYTES {
        return Err(format!(
            "File `{}` exceeds {} byte CLI limit",
            path.display(),
            MAX_CLI_INPUT_BYTES
        ));
    }
    std::fs::read_to_string(path).map_err(|e| format!("Failed to read `{}`: {e}", path.display()))
}

fn resolve_document_input(document: String) -> Result<String, String> {
    if let Some(path_str) = document.strip_prefix('@') {
        let trimmed = path_str.trim();
        if trimmed.is_empty() {
            return Err("Document path after `@` must not be empty".to_owned());
        }
        return read_bounded_utf8_file(Path::new(trimmed));
    }
    Ok(document)
}

fn extract_receipt_json_string(raw: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(raw) {
        for ptr in [
            "/extensions/gap/receipt",
            "/data/extensions/gap/receipt",
            "/receiptJson",
            "/data/receiptJson",
        ] {
            if let Some(found) = val.pointer(ptr).filter(|v| v.is_object()) {
                if let Ok(s) = serde_json::to_string(found) {
                    return s;
                }
            }
        }
    }
    raw.to_owned()
}

/// Handle `cui gap status`.
pub async fn handle_gap_status(
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = http_get_or(
        client,
        "/api/gap/status",
        &[],
        Duration::from_secs(10),
        gap_cmds::gap_status,
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let proto = val
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let issuer = val.get("issuer").and_then(Value::as_str).unwrap_or("-");
        let gen = val
            .get("snapshotGeneration")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let branches = val.get("branchCount").and_then(Value::as_u64).unwrap_or(0);
        let ops = val
            .get("operationCount")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let ro = val
            .get("readOnlyCount")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let mut_cnt = val
            .get("mutatingCount")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let policy = val
            .get("policyVersionHex")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let ed_kid = val
            .get("ed25519KeyId")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let pqc_kid = val
            .get("mldsa65KeyId")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let approvals = val
            .get("pendingApprovals")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let receipts = val.get("receiptCount").and_then(Value::as_u64).unwrap_or(0);

        println!("GraphProtocol (GAP v{proto}) — Issuer: {issuer}");
        println!("  Snapshot Gen : {gen}");
        println!(
            "  Branches/Ops : {branches} branches, {ops} ops ({ro} read-only, {mut_cnt} mutating)"
        );
        println!("  Cedar Policy : {policy}");
        println!("  Signing Keys : Ed25519={ed_kid} | ML-DSA-65={pqc_kid}");
        println!("  Queue/Audit  : {approvals} pending approvals, {receipts} execution receipts");
    }
    Ok(())
}

/// Handle `cui gap metagraph`.
pub async fn handle_gap_metagraph(
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = http_get_or(
        client,
        "/api/gap/metagraph",
        &[],
        Duration::from_secs(10),
        gap_cmds::gap_metagraph,
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let gen = val.get("generation").and_then(Value::as_u64).unwrap_or(0);
        let groups = val.get("groupCount").and_then(Value::as_u64).unwrap_or(0);
        let tokens = val
            .get("tokensEstimate")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let hash = val
            .get("branchSetHash")
            .and_then(Value::as_str)
            .unwrap_or("-");
        println!("GAP MetaGraph (gen {gen}, {groups} groups, ~{tokens} tokens, hash {hash})");
        if let Some(branches) = val.get("branches").and_then(Value::as_array) {
            if branches.is_empty() {
                println!("No branches registered.");
            } else {
                println!(
                    "{:<16} {:<6} {:<8} {:<5} SYNOPSIS",
                    "BRANCH", "TRUST", "STATUS", "OPS"
                );
                for b in branches {
                    let id = b.get("id").and_then(Value::as_str).unwrap_or("-");
                    let trust = b.get("trust").and_then(Value::as_str).unwrap_or("-");
                    let status = b.get("status").and_then(Value::as_str).unwrap_or("-");
                    let ops = b.get("operationCount").and_then(Value::as_u64).unwrap_or(0);
                    let syn = b.get("synopsis").and_then(Value::as_str).unwrap_or("-");
                    println!(
                        "{:<16} {:<6} {:<8} {:<5} {}",
                        truncate(id, 15),
                        truncate(trust, 5),
                        truncate(status, 7),
                        ops,
                        truncate(syn, 56)
                    );
                }
            }
        }
    }
    Ok(())
}

/// Handle `cui gap search <query> [--limit N]`.
pub async fn handle_gap_search(
    query: String,
    limit: usize,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let q = query.clone();
    let body = json!({ "query": query, "limit": limit });
    let val = http_post_or(
        client,
        "/api/gap/search",
        &body,
        Duration::from_secs(10),
        move || gap_cmds::gap_search(q, Some(limit)),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let total = val.get("totalHits").and_then(Value::as_u64).unwrap_or(0);
        let tokens = val
            .get("tokensEstimate")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        println!("GAP Search ({total} hits, ~{tokens} tokens):");
        if let Some(hits) = val.get("hits").and_then(Value::as_array) {
            if hits.is_empty() {
                println!("  No matching operations or types.");
            } else {
                println!(
                    "{:<6} {:<10} {:<14} {:<13} ID",
                    "SCORE", "KIND", "BRANCH", "SIDE_EFFECT"
                );
                for h in hits {
                    let score = h.get("score").and_then(Value::as_f64).unwrap_or(0.0);
                    let kind = h.get("kind").and_then(Value::as_str).unwrap_or("-");
                    let branch = h.get("branch").and_then(Value::as_str).unwrap_or("-");
                    let se = h.get("sideEffect").and_then(Value::as_str).unwrap_or("-");
                    let id = h.get("id").and_then(Value::as_str).unwrap_or("-");
                    println!(
                        "{:<6.2} {:<10} {:<14} {:<13} {}",
                        score,
                        truncate(kind, 9),
                        truncate(branch, 13),
                        truncate(se, 12),
                        id
                    );
                }
            }
        } else {
            print_human_value(&val);
        }
    }
    Ok(())
}

/// Handle `cui gap query <document> [--receipt] [--dry-run]`.
pub async fn handle_gap_query(
    document: String,
    receipt: bool,
    dry_run: bool,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let query = resolve_document_input(document)?;
    let q = query.clone();
    let body = json!({
        "query": query,
        "includeReceipt": receipt,
        "dryRun": dry_run,
    });
    let val = http_post_or(
        client,
        "/api/gap/query",
        &body,
        Duration::from_secs(30),
        move || {
            gap_cmds::gap_execute(
                q,
                None,
                None,
                Some(receipt),
                Some(dry_run),
                None,
                None,
                None,
            )
        },
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        if let Some(gap_ext) = val.pointer("/extensions/gap") {
            let decision = gap_ext
                .get("decision")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let cost = gap_ext
                .get("estimatedCost")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let receipt_id = gap_ext
                .pointer("/receipt/id")
                .and_then(Value::as_str)
                .unwrap_or("none");
            eprintln!("GAP decision={decision} cost={cost} receipt={receipt_id}");
        }
        print_human_value(&val);
    }
    Ok(())
}

/// Handle `cui gap explain <document>`.
pub async fn handle_gap_explain(
    document: String,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let query = resolve_document_input(document)?;
    let q = query.clone();
    let body = json!({ "query": query });
    let val = http_post_or(
        client,
        "/api/gap/explain",
        &body,
        Duration::from_secs(10),
        move || gap_cmds::gap_explain(q, None),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let valid =
            val.get("valid")
                .and_then(Value::as_bool)
                .map_or("no", |b| if b { "yes" } else { "no" });
        let op_kind = val
            .get("operationKind")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let cost = val
            .get("estimatedCost")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let depth = val.get("maxDepth").and_then(Value::as_u64).unwrap_or(0);
        let aliases = val.get("aliasCount").and_then(Value::as_u64).unwrap_or(0);
        let decision = val.get("decision").and_then(Value::as_str).unwrap_or("-");
        let req_app = val
            .get("requiresApproval")
            .and_then(Value::as_bool)
            .map_or("no", |b| if b { "yes" } else { "no" });

        println!("Valid            : {valid}");
        println!("Operation Kind   : {op_kind}");
        println!("Cost / Depth     : cost={cost}, depth={depth}, aliases={aliases}");
        println!("Policy Decision  : {decision} (requiresApproval: {req_app})");
        if let Some(branches) = val.get("branchesTouched").and_then(Value::as_array) {
            let list: Vec<&str> = branches.iter().filter_map(Value::as_str).collect();
            println!("Branches Touched : {}", list.join(", "));
        }
        if let Some(ops) = val.get("operations").and_then(Value::as_array) {
            let list: Vec<&str> = ops.iter().filter_map(Value::as_str).collect();
            println!("Operations       : {}", list.join(", "));
        }
        if let Some(warnings) = val.get("warnings").and_then(Value::as_array) {
            for w in warnings {
                if let Some(msg) = w.as_str() {
                    println!("Warning          : {msg}");
                }
            }
        }
    }
    Ok(())
}

/// Handle `cui gap receipts list [--limit N]`.
pub async fn handle_gap_receipts_list(
    limit: usize,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let limit_str = limit.to_string();
    let val = http_get_or(
        client,
        "/api/gap/receipts",
        &[("limit", limit_str.as_str())],
        Duration::from_secs(10),
        move || gap_cmds::gap_list_receipts(Some(limit)),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else if let Some(arr) = val.as_array() {
        if arr.is_empty() {
            println!("No GAP execution receipts recorded yet.");
        } else {
            println!(
                "{:<5} {:<24} {:<18} {:<8} {:<7} SUITES",
                "SEQ", "ID", "OPERATION", "DECISION", "ANCHOR"
            );
            for r in arr {
                let seq = r.get("auditSeq").and_then(Value::as_u64).unwrap_or(0);
                let id = r.get("id").and_then(Value::as_str).unwrap_or("-");
                let op = r.get("operation").and_then(Value::as_str).unwrap_or("-");
                let dec = r.get("decision").and_then(Value::as_str).unwrap_or("-");
                let anchor = r
                    .get("hasAnchor")
                    .and_then(Value::as_bool)
                    .map_or("no", |b| if b { "yes" } else { "no" });
                let suites: Vec<&str> = r
                    .get("cryptosuites")
                    .and_then(Value::as_array)
                    .map_or_default(|a| a.iter().filter_map(Value::as_str).collect());
                println!(
                    "{:<5} {:<24} {:<18} {:<8} {:<7} {}",
                    seq,
                    truncate(id, 23),
                    truncate(op, 17),
                    truncate(dec, 7),
                    anchor,
                    suites.join(",")
                );
            }
        }
    } else {
        print_human_value(&val);
    }
    Ok(())
}

/// Handle `cui gap receipts verify <file> [--require-pqc]`.
pub async fn handle_gap_receipts_verify(
    file: PathBuf,
    require_pqc: bool,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let raw = read_bounded_utf8_file(&file)?;
    let receipt_json = extract_receipt_json_string(&raw);
    let rj = receipt_json.clone();
    let body = json!({
        "receiptJson": receipt_json,
        "requirePqc": require_pqc,
    });
    let val = http_post_or(
        client,
        "/api/gap/receipts/verify",
        &body,
        Duration::from_secs(10),
        move || gap_cmds::gap_verify_receipt(rj, Some(require_pqc), None),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let valid = val
            .get("valid")
            .and_then(Value::as_bool)
            .map_or("FAIL", |b| if b { "PASS" } else { "FAIL" });
        let classical = val
            .get("classicalValid")
            .and_then(Value::as_bool)
            .map_or("FAIL", |b| if b { "PASS" } else { "FAIL" });
        let pqc = match val.get("pqcValid").and_then(Value::as_bool) {
            Some(true) => "PASS",
            Some(false) => "FAIL",
            None => "N/A",
        };
        let anchor = match val.get("anchorValid").and_then(Value::as_bool) {
            Some(true) => "PASS",
            Some(false) => "FAIL",
            None => "N/A",
        };
        let rid = val.get("receiptId").and_then(Value::as_str).unwrap_or("-");
        let policy = val
            .get("policyVersionHex")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let seq = val
            .get("auditSeq")
            .and_then(Value::as_u64)
            .map_or_else(|| "-".to_owned(), |n| n.to_string());

        println!("Receipt Verification : {valid}");
        println!("  Classical Ed25519  : {classical}");
        println!("  PQC ML-DSA-65      : {pqc}");
        println!("  Merkle Anchor V2   : {anchor}");
        println!("  Receipt / Policy   : {rid} (policy {policy}, seq {seq})");
        if let Some(err_msg) = val.get("error").and_then(Value::as_str) {
            println!("  Error              : {err_msg}");
        }
    }
    Ok(())
}

/// Handle `cui gap approvals list`.
pub async fn handle_gap_approvals_list(
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = http_get_or(
        client,
        "/api/gap/approvals",
        &[],
        Duration::from_secs(10),
        gap_cmds::gap_list_approvals,
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else if let Some(arr) = val.as_array() {
        if arr.is_empty() {
            println!("No GAP approval requests in queue.");
        } else {
            println!(
                "{:<20} {:<10} {:<13} {:<16} {:<13} SUMMARY",
                "ID", "STATUS", "BRANCH", "OPERATION", "SIDE_EFFECT"
            );
            for a in arr {
                let id = a.get("id").and_then(Value::as_str).unwrap_or("-");
                let status = a.get("status").and_then(Value::as_str).unwrap_or("-");
                let branch = a.get("branch").and_then(Value::as_str).unwrap_or("-");
                let op = a.get("operation").and_then(Value::as_str).unwrap_or("-");
                let se = a.get("sideEffect").and_then(Value::as_str).unwrap_or("-");
                let sum = a.get("summary").and_then(Value::as_str).unwrap_or("-");
                println!(
                    "{:<20} {:<10} {:<13} {:<16} {:<13} {}",
                    truncate(id, 19),
                    truncate(status, 9),
                    truncate(branch, 12),
                    truncate(op, 15),
                    truncate(se, 12),
                    truncate(sum, 40)
                );
            }
        }
    } else {
        print_human_value(&val);
    }
    Ok(())
}

/// Handle `cui gap approvals decide <approval_id> <decision> [--note ...]`.
pub async fn handle_gap_approvals_decide(
    approval_id: String,
    decision: String,
    note: Option<String>,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let aid = approval_id.clone();
    let dec = decision.clone();
    let n = note.clone();
    let body = json!({
        "approvalId": approval_id,
        "decision": decision,
        "note": note,
    });
    let val = http_post_or(
        client,
        "/api/gap/approvals/decide",
        &body,
        Duration::from_secs(30),
        move || gap_cmds::gap_decide_approval(aid, dec, n),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let status = val
            .pointer("/approval/status")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let id = val
            .pointer("/approval/id")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let sig = val
            .pointer("/approval/approvalSignatureHash")
            .and_then(Value::as_str)
            .unwrap_or("-");
        println!("Approval {id}: status={status}, signatureHash={sig}");
        if let Some(exec_res) = val.get("executionResult").filter(|v| !v.is_null()) {
            print_human_value(exec_res);
        }
    }
    Ok(())
}

/// Handle `cui gap pubkey`.
pub async fn handle_gap_pubkey(
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = http_get_or(
        client,
        "/api/gap/pubkey",
        &[],
        Duration::from_secs(10),
        gap_cmds::gap_export_pubkey,
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let issuer = val.get("issuer").and_then(Value::as_str).unwrap_or("-");
        let ed = val
            .get("ed25519KeyId")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let pqc = val
            .get("mldsa65KeyId")
            .and_then(Value::as_str)
            .unwrap_or("-");
        println!("Issuer: {issuer}");
        println!("Ed25519 Key ID  : {ed}");
        println!("ML-DSA-65 Key ID: {pqc}");
        print_human_value(&val);
    }
    Ok(())
}

/// Handle `cui gap provo [--limit N]`.
pub async fn handle_gap_provo(
    limit: usize,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let limit_str = limit.to_string();
    let val = http_get_or(
        client,
        "/api/gap/provo",
        &[("limit", limit_str.as_str())],
        Duration::from_secs(10),
        move || gap_cmds::gap_export_provo(Some(limit)),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        print_human_value(&val);
    }
    Ok(())
}
