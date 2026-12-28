//! Native GraphProtocol (`GAP v2.0.1`) CLI handlers (`cui gap ...`).
//!
//! All operations execute exclusively through GraphQL (`/graphql`) when ColimaUI Desktop is
//! running, or fall back to the embedded in-process `ColimaGapGateway`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::client::{DesktopClient, gap_call, gap_raw};
use super::output::{print_human_value, print_json_ok, truncate};

const MAX_CLI_INPUT_BYTES: u64 = 512 * 1024;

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
    std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read `{}`: {e}", path.display()))
}

fn resolve_document_input(raw: String) -> Result<String, String> {
    let trimmed = raw.trim();
    if let Some(path_str) = trimmed.strip_prefix('@') {
        return read_bounded_utf8_file(Path::new(path_str.trim()));
    }
    if trimmed.is_empty() {
        return Err("GAP-QL document must not be empty".to_owned());
    }
    Ok(trimmed.to_owned())
}

fn check_gql_errors(envelope: &Value) -> Result<(), String> {
    if let Some(errs) = envelope.get("errors").and_then(Value::as_array) {
        if !errs.is_empty() {
            let msgs: Vec<String> = errs
                .iter()
                .map(|e| {
                    e.get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("GraphQL error")
                        .to_owned()
                })
                .collect();
            return Err(msgs.join("; "));
        }
    }
    Ok(())
}

/// Handle `cui gap status`.
pub async fn handle_gap_status(client: Option<&DesktopClient>, use_json: bool) -> Result<(), String> {
    let val = gap_call(
        client,
        "query",
        "gapStatus",
        json!({}),
        Duration::from_secs(10),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let proto = val
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or("2.0.1");
        let issuer = val
            .get("issuer")
            .and_then(Value::as_str)
            .unwrap_or("urn:colima-ui:gap");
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
        let receipts = val.get("receiptCount").and_then(Value::as_u64).unwrap_or(0);
        let cache_state = if val.get("snapshotCacheHit").and_then(Value::as_bool) == Some(true) {
            "warm"
        } else {
            "cold"
        };
        let resp_cache = if val.get("responseCacheEnabled").and_then(Value::as_bool) == Some(true)
        {
            "enabled"
        } else {
            "off"
        };
        let ipc_on = val
            .pointer("/transportModes/local_ipc/enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let lan_on = val
            .pointer("/transportModes/offline_lan/enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let peers = val
            .pointer("/transportModes/paired_peers")
            .and_then(Value::as_u64)
            .unwrap_or(0);

        let op_cache = if val.get("operationCacheEnabled").and_then(Value::as_bool) == Some(true) {
            "on"
        } else {
            "off"
        };
        let pre_parse = if val.get("preParseResponseCache").and_then(Value::as_bool) == Some(true) {
            "on"
        } else {
            "off"
        };
        let ipc_framing = val
            .get("ipcFraming")
            .and_then(Value::as_str)
            .unwrap_or("gapb-v1+ndjson");

        println!("GraphProtocol (GAP v{proto}) — Issuer: {issuer}");
        println!("  Snapshot Gen : {gen} (SnapshotCache: {cache_state} | ResponseCache: {resp_cache})");
        println!(
            "  Fast-Path    : OperationCache={op_cache} | PreParseCache={pre_parse} | IPC={ipc_framing}"
        );
        if let Some(eng) = val.get("adaptiveEngine") {
            let simd = eng.get("simdTier").and_then(Value::as_str).unwrap_or("scalar");
            let cores = eng.get("logicalCores").and_then(Value::as_u64).unwrap_or(1);
            let line = eng.get("cacheLineBytes").and_then(Value::as_u64).unwrap_or(64);
            let red = if eng.get("redactorAutomaton").and_then(Value::as_bool) == Some(true) {
                "on"
            } else {
                "off"
            };
            let cedar = if eng.get("cedarBitsetEval").and_then(Value::as_bool) == Some(true) {
                "on"
            } else {
                "off"
            };
            let shield = if eng.get("idempotencyShield").and_then(Value::as_bool) == Some(true) {
                "on"
            } else {
                "off"
            };
            let bloom = if eng.get("bloomSemiJoin").and_then(Value::as_bool) == Some(true) {
                "on"
            } else {
                "off"
            };
            println!(
                "  Adaptive Eng : simd={simd} | cores={cores} | line={line}B | ac={red} | cedar={cedar} | shield={shield} | bloom={bloom}"
            );
        }
        println!(
            "  Branches/Ops : {branches} branches, {ops} ops ({ro} read-only, {mut_cnt} mutating)"
        );
        println!(
            "  Transports   : local_ipc={} | offline_lan={} | paired_peers={peers}",
            if ipc_on { "on" } else { "off" },
            if lan_on { "on" } else { "off" }
        );
        if let Some(sub) = val.get("subgraph") {
            let uds_bound = sub.get("ngcUdsBound").and_then(Value::as_bool).unwrap_or(false);
            let uds_sock = sub.get("ngcUdsSocket").and_then(Value::as_str).unwrap_or("-");
            let pure = sub.get("pureChildMode").and_then(Value::as_bool).unwrap_or(false);
            let http_run = sub.get("httpServerRunning").and_then(Value::as_bool).unwrap_or(false);
            let peer_ops = sub.get("peerCallableOps").and_then(Value::as_u64).unwrap_or(0);
            println!(
                "  NGC Subgraph : uds={} ({uds_sock}) | peer_ops={peer_ops} | mode={}",
                if uds_bound { "bound" } else { "off" },
                if pure {
                    "pure-child (0 TCP)"
                } else if http_run {
                    "dual (IPC+HTTP)"
                } else {
                    "ipc-ready"
                }
            );
        }
        let b_on = val.pointer("/cua/browser/enabled").and_then(Value::as_bool).unwrap_or(false);
        let c_on = val.pointer("/cua/computer/enabled").and_then(Value::as_bool).unwrap_or(false);
        let r_prov = val.pointer("/router/provider").and_then(Value::as_str).unwrap_or("local");
        println!(
            "  CUA / Router : browser={} | computer={} | router={r_prov}",
            if b_on { "on" } else { "off" },
            if c_on { "on" } else { "off" }
        );
        println!("  Cedar Policy : {policy}");
        println!("  Signing Keys : Ed25519={ed_kid} | ML-DSA-65={pqc_kid}");
        println!("  Audit Log    : {receipts} execution receipts");
    }
    Ok(())
}

/// Handle `cui gap metagraph`.
pub async fn handle_gap_metagraph(
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let query = r#"{
        __metaGraph {
            generation
            groupCount
            tokensEstimate
            branches {
                id
                protocol
                trust
                status
                synopsis
                operationCount
                readOnlyCount
                mutatingCount
            }
        }
    }"#;
    let envelope = gap_raw(client, query, None, false, false, Duration::from_secs(10)).await?;
    check_gql_errors(&envelope)?;
    let val = envelope
        .pointer("/data/__metaGraph")
        .cloned()
        .unwrap_or(Value::Null);

    if use_json {
        print_json_ok(&val);
    } else {
        let gen = val.get("generation").and_then(Value::as_u64).unwrap_or(0);
        let groups = val.get("groupCount").and_then(Value::as_u64).unwrap_or(0);
        let tokens = val
            .get("tokensEstimate")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        println!("GAP MetaGraph (gen {gen}, {groups} groups, ~{tokens} tokens)");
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
    let gql = r#"query($q: String!, $first: Int) {
        __search(query: $q, first: $first) {
            abstained
            hits {
                name
                score
                sdl
            }
        }
    }"#;
    let envelope = gap_raw(
        client,
        gql,
        Some(json!({ "q": query, "first": limit.clamp(1, 50) })),
        false,
        false,
        Duration::from_secs(10),
    )
    .await?;
    check_gql_errors(&envelope)?;
    let val = envelope
        .pointer("/data/__search")
        .cloned()
        .unwrap_or(Value::Null);

    if use_json {
        print_json_ok(&val);
    } else {
        let hits = val
            .get("hits")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        println!("GAP Search ({} hits):", hits.len());
        if hits.is_empty() {
            println!("  No matching operations or types.");
        } else {
            println!("{:<8} {:<32} SDL", "SCORE", "NAME");
            for h in hits {
                let score = h.get("score").and_then(Value::as_f64).unwrap_or(0.0);
                let name = h.get("name").and_then(Value::as_str).unwrap_or("-");
                let sdl = h.get("sdl").and_then(Value::as_str).unwrap_or("");
                println!(
                    "{:<8.2} {:<32} {}",
                    score,
                    truncate(name, 31),
                    truncate(sdl.lines().next().unwrap_or(""), 56)
                );
            }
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
    let val = gap_raw(
        client,
        &query,
        None,
        receipt,
        dry_run,
        Duration::from_secs(30),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        if let Some(gap_ext) = val.pointer("/extensions/gap") {
            let cost = gap_ext
                .get("estimatedCost")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let receipt_id = val
                .pointer("/extensions/executionReceipt/id")
                .or_else(|| gap_ext.pointer("/receipt/id"))
                .and_then(Value::as_str)
                .unwrap_or("none");
            eprintln!("GAP cost={cost} receipt={receipt_id}");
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
    let doc = resolve_document_input(document)?;
    let gql = r#"query($doc: String!) {
        gap {
            explain(document: $doc) {
                plan
                branchesTouched
                estimatedCost
                pushdowns
                warnings
            }
        }
    }"#;
    let envelope = gap_raw(
        client,
        gql,
        Some(json!({ "doc": doc })),
        false,
        false,
        Duration::from_secs(10),
    )
    .await?;
    check_gql_errors(&envelope)?;
    let val = envelope
        .pointer("/data/gap/explain")
        .cloned()
        .unwrap_or(Value::Null);

    if use_json {
        print_json_ok(&val);
    } else {
        let cost = val
            .get("estimatedCost")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        println!("Estimated Cost   : {cost}");
        if let Some(branches) = val.get("branchesTouched").and_then(Value::as_array) {
            let list: Vec<&str> = branches.iter().filter_map(Value::as_str).collect();
            println!("Branches Touched : {}", list.join(", "));
        }
        if let Some(warns) = val.get("warnings").and_then(Value::as_array) {
            for w in warns {
                if let Some(s) = w.as_str() {
                    println!("  Warning: {s}");
                }
            }
        }
        if let Some(plan) = val.get("plan") {
            print_human_value(plan);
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
    let val = gap_call(
        client,
        "query",
        "gapReceipts",
        json!({ "limit": limit.clamp(1, 200) }),
        Duration::from_secs(10),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else if let Some(arr) = val.as_array() {
        if arr.is_empty() {
            println!("No GAP execution receipts recorded yet.");
        } else {
            println!(
                "{:<5} {:<26} {:<8} {:<6} RECORD HASH",
                "SEQ", "OPERATION", "DECISION", "ANCHOR"
            );
            for r in arr {
                let seq = r.get("auditSeq").and_then(Value::as_u64).unwrap_or(0);
                let op = r.get("operation").and_then(Value::as_str).unwrap_or("-");
                let dec = r.get("decision").and_then(Value::as_str).unwrap_or("-");
                let anc = if r.get("hasAnchor").and_then(Value::as_bool) == Some(true) {
                    "yes"
                } else {
                    "no"
                };
                let hash = r
                    .get("auditRecordHash")
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                println!(
                    "{:<5} {:<26} {:<8} {:<6} {}",
                    seq,
                    truncate(op, 25),
                    dec,
                    anc,
                    truncate(hash, 32)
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
    let receipt_json = read_bounded_utf8_file(&file)?;
    let val = gap_call(
        client,
        "query",
        "gapVerifyReceipt",
        json!({
            "receiptJson": receipt_json,
            "requirePqc": require_pqc,
        }),
        Duration::from_secs(10),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let valid = val.get("valid").and_then(Value::as_bool).unwrap_or(false);
        let classical = val
            .get("classicalValid")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let pqc = val
            .get("pqcValid")
            .and_then(Value::as_bool)
            .map_or("n/a", |b| if b { "true" } else { "false" });
        let anchor = val
            .get("anchorValid")
            .and_then(Value::as_bool)
            .map_or("n/a", |b| if b { "true" } else { "false" });
        println!("Valid            : {valid}");
        println!("Ed25519 Classical: {classical}");
        println!("ML-DSA-65 PQC    : {pqc}");
        println!("AuditAnchorV2    : {anchor}");
        if let Some(err) = val.get("error").and_then(Value::as_str) {
            println!("Error            : {err}");
        }
    }
    Ok(())
}

/// Handle `cui gap approvals list`.
pub async fn handle_gap_approvals_list(
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = gap_call(
        client,
        "query",
        "gapApprovals",
        json!({}),
        Duration::from_secs(10),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let pending = val
            .get("pending")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if pending.is_empty() {
            println!("No pending four-eyes approvals.");
        } else {
            println!("{:<22} {:<24} {:<14} ACTION", "TASK ID", "APPROVAL ID", "STATE");
            for item in &pending {
                let tid = item.get("id").and_then(Value::as_str).unwrap_or("-");
                let state = item.get("state").and_then(Value::as_str).unwrap_or("-");
                if let Some(arr) = item.get("pendingApprovals").and_then(Value::as_array) {
                    if !arr.is_empty() {
                        for pa in arr {
                            let aid = pa.get("id").and_then(Value::as_str).unwrap_or("-");
                            let action = pa.get("action").and_then(Value::as_str).unwrap_or("-");
                            println!(
                                "{:<22} {:<24} {:<14} {}",
                                truncate(tid, 21),
                                truncate(aid, 23),
                                state,
                                action
                            );
                        }
                        continue;
                    }
                }
                let aid = item
                    .pointer("/pendingApproval/id")
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let action = item
                    .pointer("/pendingApproval/action")
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                println!(
                    "{:<22} {:<24} {:<14} {}",
                    truncate(tid, 21),
                    truncate(aid, 23),
                    state,
                    action
                );
            }
        }
    }
    Ok(())
}

/// Handle `cui gap approvals decide <approval_id_or_task:approval> <approve|deny> [--note TEXT]`.
pub async fn handle_gap_approvals_decide(
    approval_id: String,
    decision: String,
    note: Option<String>,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let enum_decision = match decision.trim().to_ascii_lowercase().as_str() {
        "approve" | "approved" => "APPROVE",
        "deny" | "denied" | "reject" | "rejected" => "DENY",
        other => {
            return Err(format!(
                "Invalid approval decision `{other}` — expected `approve` or `deny`"
            ));
        }
    };

    let (task_id, aid) = if let Some((t, a)) = approval_id.split_once(':') {
        (t.to_owned(), a.to_owned())
    } else {
        let state = gap_call(
            client,
            "query",
            "gapApprovals",
            json!({}),
            Duration::from_secs(10),
        )
        .await?;
        let found_tid = state
            .get("pending")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter().find_map(|item| {
                    let tid = item.get("id").and_then(Value::as_str)?;
                    if let Some(pas) = item.get("pendingApprovals").and_then(Value::as_array) {
                        for pa in pas {
                            if pa.get("id").and_then(Value::as_str) == Some(approval_id.as_str()) {
                                return Some((tid.to_owned(), approval_id.clone()));
                            }
                        }
                    }
                    let pa_id = item.pointer("/pendingApproval/id").and_then(Value::as_str);
                    if pa_id == Some(approval_id.as_str()) || tid == approval_id.as_str() {
                        Some((tid.to_owned(), pa_id.unwrap_or(&approval_id).to_owned()))
                    } else {
                        None
                    }
                })
            });
        match found_tid {
            Some(pair) => pair,
            None => (approval_id.clone(), approval_id.clone()),
        }
    };

    let gql = format!(
        r#"mutation($taskId: ID!, $approvalId: ID!, $note: String) {{
            gap {{
                decideApproval(taskId: $taskId, approvalId: $approvalId, decision: {enum_decision}, note: $note) {{
                    id
                    state
                    error {{ code message }}
                }}
            }}
        }}"#
    );
    let envelope = gap_raw(
        client,
        &gql,
        Some(json!({ "taskId": task_id, "approvalId": aid, "note": note })),
        false,
        false,
        Duration::from_secs(15),
    )
    .await?;
    check_gql_errors(&envelope)?;
    let val = envelope
        .pointer("/data/gap/decideApproval")
        .cloned()
        .unwrap_or(Value::Null);

    if use_json {
        print_json_ok(&val);
    } else {
        let id = val.get("id").and_then(Value::as_str).unwrap_or("-");
        let st = val.get("state").and_then(Value::as_str).unwrap_or("-");
        println!("Approval task {id} -> {st}");
    }
    Ok(())
}

/// Handle `cui gap pubkey`.
pub async fn handle_gap_pubkey(client: Option<&DesktopClient>, use_json: bool) -> Result<(), String> {
    let val = gap_call(
        client,
        "query",
        "gapPubkey",
        json!({}),
        Duration::from_secs(10),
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
        println!("Issuer DID  : {issuer}");
        println!("Ed25519 Key : {ed}");
        println!("ML-DSA-65   : {pqc}");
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
    let val = gap_call(
        client,
        "query",
        "gapProvo",
        json!({ "limit": limit.clamp(1, 200) }),
        Duration::from_secs(10),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        print_human_value(&val);
    }
    Ok(())
}

fn parse_toggle_flag(raw: Option<&str>, flag: &str) -> Result<Option<bool>, String> {
    let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    match val.to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(Some(true)),
        "off" | "false" | "0" | "no" => Ok(Some(false)),
        other => Err(format!(
            "Invalid value `{other}` for {flag}: expected `on` or `off`"
        )),
    }
}

/// Handle `cui gap modes [--ipc on|off] [--ngc-uds on|off] [--http-server on|off] [--lan on|off] [--lan-listen ADDR] [--lan-cidr CIDR]`.
#[allow(clippy::too_many_arguments)]
pub async fn handle_gap_modes(
    ipc: Option<String>,
    ngc_uds: Option<String>,
    http_server: Option<String>,
    lan: Option<String>,
    lan_listen: Option<String>,
    lan_cidrs: Vec<String>,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let ipc_bool = parse_toggle_flag(ipc.as_deref(), "--ipc")?;
    let ngc_uds_bool = parse_toggle_flag(ngc_uds.as_deref(), "--ngc-uds")?;
    let http_bool = parse_toggle_flag(http_server.as_deref(), "--http-server")?;
    let lan_bool = parse_toggle_flag(lan.as_deref(), "--lan")?;

    let val = if ipc_bool.is_some()
        || ngc_uds_bool.is_some()
        || http_bool.is_some()
        || lan_bool.is_some()
        || lan_listen.is_some()
        || !lan_cidrs.is_empty()
    {
        let mut input = serde_json::Map::new();
        if let Some(b) = ipc_bool {
            input.insert("localIpcEnabled".to_owned(), Value::Bool(b));
        }
        if let Some(b) = ngc_uds_bool {
            input.insert("ngcUdsEnabled".to_owned(), Value::Bool(b));
        }
        if let Some(b) = http_bool {
            input.insert("httpServerEnabled".to_owned(), Value::Bool(b));
        }
        if let Some(b) = lan_bool {
            input.insert("offlineLanEnabled".to_owned(), Value::Bool(b));
        }
        if let Some(addr) = lan_listen.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
            input.insert("offlineLanListen".to_owned(), Value::String(addr));
        }
        if !lan_cidrs.is_empty() {
            input.insert(
                "offlineLanCidrs".to_owned(),
                Value::Array(lan_cidrs.into_iter().map(Value::String).collect()),
            );
        }
        gap_call(
            client,
            "mutation",
            "gapSetTransportModes",
            Value::Object(input),
            Duration::from_secs(15),
        )
        .await?
    } else {
        gap_call(
            client,
            "query",
            "gapTransportStatus",
            json!({}),
            Duration::from_secs(10),
        )
        .await?
    };

    if use_json {
        print_json_ok(&val);
    } else {
        let active = val
            .get("active_mode_count")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let ipc_ep = val
            .pointer("/local_ipc/bound_endpoint")
            .and_then(Value::as_str)
            .unwrap_or("disabled");
        let lan_ep = val
            .pointer("/offline_lan/bound_endpoint")
            .and_then(Value::as_str)
            .unwrap_or("disabled");
        let http_ep = val
            .pointer("/http_server/bound_endpoint")
            .and_then(Value::as_str)
            .unwrap_or("desktop-managed");
        println!("GAP v2.0.1 Transport Modes ({active} controller doors active)");
        println!("  local_ipc   : {ipc_ep}");
        println!("  offline_lan : {lan_ep}");
        println!("  http_server : {http_ep}");
        if let Some(sub) = val.get("ngcPeerUds") {
            let bound = sub.get("ngcUdsBound").and_then(Value::as_bool).unwrap_or(false);
            let sock = sub.get("ngcUdsSocket").and_then(Value::as_str).unwrap_or("-");
            println!("  ngc_uds     : {} ({sock})", if bound { "bound" } else { "disabled" });
        }
        if val.get("restartRequired").and_then(Value::as_bool) == Some(true) {
            println!("  note        : restart ColimaUI to apply http_server change");
        }
    }
    Ok(())
}

/// Handle `cui gap subgraph-config [--mode unix|stdio|both]`.
pub async fn handle_gap_subgraph_config(
    mode: String,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let uds_path = crate::gap::peer_connector::default_ngc_uds_socket_path();
    let cui_path = crate::gap::peer_connector::resolve_cui_binary_path();
    let cui_sha = cui_path
        .as_deref()
        .and_then(crate::gap::peer_connector::compute_file_sha256_hex);
    let (local_unix, local_stdio) = crate::gap::peer_connector::build_master_gap_toml_snippets(
        &uds_path,
        cui_path.as_deref(),
        cui_sha.as_deref(),
    );

    let (unix_toml, stdio_toml, sock_str) = if let Ok(st) =
        gap_call(client, "query", "gapStatus", json!({}), Duration::from_secs(5)).await
    {
        let u = st
            .pointer("/subgraph/unixGapToml")
            .and_then(Value::as_str)
            .map_or_else(|| local_unix.clone(), str::to_owned);
        let s = st
            .pointer("/subgraph/stdioGapToml")
            .and_then(Value::as_str)
            .map_or_else(|| local_stdio.clone(), str::to_owned);
        let p = st
            .pointer("/subgraph/ngcUdsSocket")
            .and_then(Value::as_str)
            .map_or_else(|| uds_path.to_string_lossy().into_owned(), str::to_owned);
        (u, s, p)
    } else {
        (
            local_unix,
            local_stdio,
            uds_path.to_string_lossy().into_owned(),
        )
    };

    if use_json {
        print_json_ok(&json!({
            "ngcUdsSocket": sock_str,
            "cuiBinaryPath": cui_path.map(|p| p.to_string_lossy().into_owned()),
            "cuiSha256": cui_sha,
            "unixGapToml": unix_toml,
            "stdioGapToml": stdio_toml,
        }));
    } else {
        match mode.trim().to_ascii_lowercase().as_str() {
            "unix" | "uds" => println!("{unix_toml}"),
            "stdio" | "exec" => println!("{stdio_toml}"),
            _ => {
                println!("# Model C — Local IPC Socket (ColimaUI running)");
                println!("{unix_toml}");
                println!("# Model B — Serverless Stdio Subgraph (0 RAM when idle)");
                println!("{stdio_toml}");
            }
        }
    }
    Ok(())
}

/// Handle `cui gap attach-peer`.
#[allow(clippy::too_many_arguments)]
pub async fn handle_gap_attach_peer(
    branch_id: String,
    transport: String,
    endpoint: String,
    args: Vec<String>,
    sha256: Option<String>,
    trust: String,
    idle_ttl_ms: Option<u64>,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let mut input = json!({
        "branchId": branch_id,
        "transport": transport,
        "endpoint": endpoint,
        "trustTier": trust,
    });
    if !args.is_empty() {
        input["args"] = json!(args);
    }
    if let Some(s) = sha256 {
        input["sha256"] = json!(s);
    }
    if let Some(ttl) = idle_ttl_ms {
        input["idleTtlMs"] = json!(ttl);
    }
    let val = gap_call(
        client,
        "mutation",
        "gapAttachLocalPeer",
        input,
        Duration::from_secs(20),
    )
    .await?;
    if use_json {
        print_json_ok(&val);
    } else {
        print_human_value(&val);
    }
    Ok(())
}

/// Handle `cui gap detach-peer`.
pub async fn handle_gap_detach_peer(
    branch_id: String,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = gap_call(
        client,
        "mutation",
        "gapDetachLocalPeer",
        json!({ "branchId": branch_id }),
        Duration::from_secs(15),
    )
    .await?;
    if use_json {
        print_json_ok(&val);
    } else {
        print_human_value(&val);
    }
    Ok(())
}

/// Handle `cui gap lan-id`.
pub async fn handle_gap_lan_id(client: Option<&DesktopClient>, use_json: bool) -> Result<(), String> {
    let val = gap_call(
        client,
        "query",
        "gapLanIdentity",
        json!({}),
        Duration::from_secs(10),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        println!(
            "LAN Node ID : {}",
            val.get("nodeId").and_then(Value::as_str).unwrap_or("-")
        );
        println!(
            "Fingerprint : {}",
            val.get("fingerprint").and_then(Value::as_str).unwrap_or("-")
        );
        println!(
            "Public Key  : {}",
            val.get("publicKey").and_then(Value::as_str).unwrap_or("-")
        );
    }
    Ok(())
}

/// Handle `cui gap peers`.
pub async fn handle_gap_peers(client: Option<&DesktopClient>, use_json: bool) -> Result<(), String> {
    let val = gap_call(
        client,
        "query",
        "gapLanPeers",
        json!({}),
        Duration::from_secs(10),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else if let Some(arr) = val.as_array() {
        if arr.is_empty() {
            println!("No TOFU-paired offline LAN peers.");
        } else {
            println!("{:<20} {:<6} {:<12} ENDPOINT", "PEER ID", "TRUST", "STATUS");
            for p in arr {
                println!(
                    "{:<20} {:<6} {:<12} {}",
                    truncate(p.get("peerId").and_then(Value::as_str).unwrap_or("-"), 19),
                    p.get("trustTier").and_then(Value::as_str).unwrap_or("-"),
                    p.get("status").and_then(Value::as_str).unwrap_or("-"),
                    p.get("endpoint").and_then(Value::as_str).unwrap_or("-"),
                );
            }
        }
    } else {
        print_human_value(&val);
    }
    Ok(())
}

/// Handle `cui gap unpair <peer-id>`.
pub async fn handle_gap_unpair(
    peer_id: String,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = gap_call(
        client,
        "mutation",
        "gapLanRevokePeer",
        json!({ "peerId": peer_id }),
        Duration::from_secs(10),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let id = val.get("peerId").and_then(Value::as_str).unwrap_or("-");
        println!("Revoked offline LAN peer `{id}`.");
    }
    Ok(())
}

/// Handle `cui gap cua status`.
pub async fn handle_gap_cua_status(
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = gap_call(
        client,
        "query",
        "gapCuaStatus",
        json!({}),
        Duration::from_secs(10),
    )
    .await?;
    if use_json {
        print_json_ok(&val);
    } else {
        let b_on = val.pointer("/browser/enabled").and_then(Value::as_bool).unwrap_or(false);
        let b_kill = val.pointer("/browser/killSwitchTripped").and_then(Value::as_bool).unwrap_or(false);
        let c_on = val.pointer("/computer/enabled").and_then(Value::as_bool).unwrap_or(false);
        let c_kill = val.pointer("/computer/killSwitchTripped").and_then(Value::as_bool).unwrap_or(false);
        println!("GAP v2.0.1 Computer-Use (M19 · TrustTier T2 · ResponseCache excluded)");
        println!("  browser  : enabled={b_on} killSwitchTripped={b_kill}");
        println!("  computer : enabled={c_on} killSwitchTripped={c_kill}");
    }
    Ok(())
}

/// Handle `cui gap cua browser`.
#[allow(clippy::too_many_arguments)]
pub async fn handle_gap_cua_browser(
    enabled: bool,
    cdp_endpoint: Option<String>,
    allowed_hosts: Vec<String>,
    webmcp: bool,
    screenshots: bool,
    max_actions: Option<u32>,
    timeout_ms: Option<u32>,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = gap_call(
        client,
        "mutation",
        "gapConfigureBrowserCua",
        json!({
            "enabled": enabled,
            "cdpEndpoint": cdp_endpoint,
            "allowedHosts": allowed_hosts,
            "webmcpEnabled": webmcp,
            "allowScreenshots": screenshots,
            "maxActionsPerSession": max_actions,
            "sessionTimeoutMs": timeout_ms,
        }),
        Duration::from_secs(15),
    )
    .await?;
    if use_json {
        print_json_ok(&val);
    } else {
        println!(
            "Browser CUA branch updated: enabled={}",
            val.pointer("/browser/enabled").and_then(Value::as_bool).unwrap_or(false)
        );
    }
    Ok(())
}

/// Handle `cui gap cua computer`.
#[allow(clippy::too_many_arguments)]
pub async fn handle_gap_cua_computer(
    enabled: bool,
    allowed_apps: Vec<String>,
    isolation: String,
    driver: String,
    screenshots: bool,
    max_actions: Option<u32>,
    timeout_ms: Option<u32>,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let allow_local_desktop = isolation.trim() == "local_desktop";
    let val = gap_call(
        client,
        "mutation",
        "gapConfigureComputerCua",
        json!({
            "enabled": enabled,
            "allowedApps": allowed_apps,
            "isolation": isolation,
            "driver": driver,
            "allowLocalDesktop": allow_local_desktop,
            "allowScreenshots": screenshots,
            "maxActionsPerSession": max_actions,
            "sessionTimeoutMs": timeout_ms,
        }),
        Duration::from_secs(15),
    )
    .await?;
    if use_json {
        print_json_ok(&val);
    } else {
        println!(
            "Computer CUA branch updated: enabled={}",
            val.pointer("/computer/enabled").and_then(Value::as_bool).unwrap_or(false)
        );
    }
    Ok(())
}

/// Handle `cui gap cua kill`.
pub async fn handle_gap_cua_kill(
    target: String,
    unregister: bool,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = gap_call(
        client,
        "mutation",
        "gapTriggerCuaKillSwitch",
        json!({ "target": target, "unregister": unregister }),
        Duration::from_secs(10),
    )
    .await?;
    if use_json {
        print_json_ok(&val);
    } else {
        println!("CUA kill switch triggered for target `{target}` (unregister={unregister}).");
    }
    Ok(())
}

/// Handle `cui gap router status`.
pub async fn handle_gap_router_status(
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = gap_call(
        client,
        "query",
        "gapRouterConfig",
        json!({}),
        Duration::from_secs(10),
    )
    .await?;
    if use_json {
        print_json_ok(&val);
    } else {
        let ollama_count = val
            .get("ollamaDecisionModels")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        println!(
            "System-1 Router v2: provider={} active={} native_s1={} ollama_models={} tls={}",
            val.get("provider").and_then(Value::as_str).unwrap_or("auto"),
            val.get("activeBackend").and_then(Value::as_str).unwrap_or("local"),
            val.get("usingNativeS1").and_then(Value::as_bool).unwrap_or(false),
            ollama_count,
            val.get("pqcTlsMode").and_then(Value::as_str).unwrap_or("hybrid_preferred")
        );
        if let Some(warn) = val.get("degradedWarning").and_then(Value::as_str) {
            println!("  Warning: {warn}");
        }
    }
    Ok(())
}

/// Handle `cui gap router set`.
#[allow(clippy::too_many_arguments)]
pub async fn handle_gap_router_set(
    provider: String,
    endpoint: Option<String>,
    model: Option<String>,
    api_key_env: Option<String>,
    pqc_tls_mode: String,
    timeout_ms: u64,
    min_confidence: Option<f64>,
    max_len: Option<usize>,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = gap_call(
        client,
        "mutation",
        "gapSetRouterConfig",
        json!({
            "provider": provider,
            "endpoint": endpoint,
            "model": model,
            "apiKeyEnv": api_key_env,
            "pqcTlsMode": pqc_tls_mode,
            "timeoutMs": timeout_ms,
            "minConfidence": min_confidence,
            "maxLen": max_len,
        }),
        Duration::from_secs(10),
    )
    .await?;
    if use_json {
        print_json_ok(&val);
    } else {
        let applied_live = val
            .get("appliedLive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let active = val
            .pointer("/router/activeBackend")
            .and_then(Value::as_str)
            .unwrap_or(&provider);
        if applied_live {
            println!("Applied System-1 Router v2 provider `{provider}` live (active={active}, no restart required).");
        } else {
            println!("Saved System-1 Router v2 provider `{provider}` (restart ColimaUI to apply).");
        }
        if let Some(warn) = val.pointer("/router/degradedWarning").and_then(Value::as_str) {
            println!("  Warning: {warn}");
        }
    }
    Ok(())
}

/// Parse repeatable `KEY=DESC` criteria flags for `cui gap decide`.
pub fn parse_decide_criteria(raw: &[String]) -> Result<Vec<Value>, String> {
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        let (k, d) = item.split_once('=').ok_or_else(|| {
            format!("invalid --criteria entry `{item}` (expected KEY=DESCRIPTION)")
        })?;
        let key = k.trim();
        let desc = d.trim();
        if key.is_empty() || desc.is_empty() {
            return Err(format!(
                "invalid --criteria entry `{item}` (key and description must be non-empty)"
            ));
        }
        out.push(json!({ "key": key, "description": desc }));
    }
    Ok(out)
}

/// Handle `cui gap decide --kind <noul|choice|score> --instructions ... --state ... --criteria KEY=DESC`.
pub async fn handle_gap_decide(
    kind: String,
    instructions: String,
    state: String,
    criteria: Vec<String>,
    key: String,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let kind_enum = match kind.trim().to_ascii_uppercase().as_str() {
        "NOUL" => "NOUL",
        "CHOICE" => "CHOICE",
        "SCORE" => "SCORE",
        other => {
            return Err(format!(
                "unsupported --kind `{other}` (expected noul, choice, or score)"
            ));
        }
    };
    let state_val: Value =
        serde_json::from_str(&state).map_err(|e| format!("invalid --state JSON: {e}"))?;
    let criteria_vals = parse_decide_criteria(&criteria)?;
    let gql = r#"query System1DecideCli($input: DecideInput!) {
        gap {
            decide(input: $input) {
                status
                model
                router
                inputTokens
                outputTokens
                warning
                answers {
                    key
                    kind
                    choice
                    score
                    noul
                    yes
                    confidence
                    probabilities {
                        key
                        probability
                    }
                }
            }
        }
    }"#;
    let envelope = gap_raw(
        client,
        gql,
        Some(json!({
            "input": {
                "state": state_val,
                "questions": [{
                    "key": key,
                    "kind": kind_enum,
                    "instructions": instructions,
                    "criteria": criteria_vals,
                }],
            }
        })),
        false,
        false,
        Duration::from_secs(15),
    )
    .await?;
    check_gql_errors(&envelope)?;
    let val = envelope
        .pointer("/data/gap/decide")
        .cloned()
        .unwrap_or(Value::Null);

    if use_json {
        print_json_ok(&val);
    } else {
        let status = val.get("status").and_then(Value::as_str).unwrap_or("UNKNOWN");
        let model = val.get("model").and_then(Value::as_str).unwrap_or("-");
        let router = val.get("router").and_then(Value::as_str).unwrap_or("-");
        let in_tok = val.get("inputTokens").and_then(Value::as_u64).unwrap_or(0);
        let out_tok = val.get("outputTokens").and_then(Value::as_u64).unwrap_or(0);
        println!("Status : {status}");
        println!("Model  : {model}");
        println!("Router : {router}");
        println!("Tokens : {in_tok} in / {out_tok} out");
        if let Some(warn) = val.get("warning").and_then(Value::as_str) {
            println!("Warn   : {warn}");
        }
        if let Some(answers) = val.get("answers").and_then(Value::as_array) {
            for ans in answers {
                let ak = ans.get("key").and_then(Value::as_str).unwrap_or("?");
                let conf = ans.get("confidence").and_then(Value::as_f64).unwrap_or(0.0);
                let verdict = if let Some(choice) = ans.get("choice").and_then(Value::as_str) {
                    choice.to_owned()
                } else if let Some(yes) = ans.get("yes").and_then(Value::as_bool) {
                    let p = ans.get("noul").and_then(Value::as_f64).unwrap_or(0.0);
                    format!("{} (noul={p:.3})", if yes { "YES" } else { "NO" })
                } else if let Some(score) = ans.get("score").and_then(Value::as_f64) {
                    format!("{score:.3}")
                } else {
                    "-".to_owned()
                };
                println!("Answer [{ak}]: {verdict} (confidence={:.1}%)", conf * 100.0);
                if let Some(probs) = ans.get("probabilities").and_then(Value::as_array) {
                    for p in probs {
                        let pk = p.get("key").and_then(Value::as_str).unwrap_or("?");
                        let pv = p.get("probability").and_then(Value::as_f64).unwrap_or(0.0);
                        println!("  - {pk}: {:.1}%", pv * 100.0);
                    }
                }
            }
        }
    }
    Ok(())
}
