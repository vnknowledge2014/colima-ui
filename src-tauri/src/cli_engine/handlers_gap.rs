//! Native GraphProtocol (`GAP v1.4.0`) CLI handlers (`cui gap ...`).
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
            .unwrap_or("1.4.0");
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
        println!(
            "  Branches/Ops : {branches} branches, {ops} ops ({ro} read-only, {mut_cnt} mutating)"
        );
        println!(
            "  Transports   : local_ipc={} | offline_lan={} | paired_peers={peers}",
            if ipc_on { "on" } else { "off" },
            if lan_on { "on" } else { "off" }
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
                let aid = item
                    .pointer("/pendingApproval/id")
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let state = item.get("state").and_then(Value::as_str).unwrap_or("-");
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
                    let pa_id = item.pointer("/pendingApproval/id").and_then(Value::as_str);
                    let tid = item.get("id").and_then(Value::as_str);
                    if pa_id == Some(approval_id.as_str()) || tid == Some(approval_id.as_str()) {
                        Some((tid?.to_owned(), pa_id.unwrap_or(&approval_id).to_owned()))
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

/// Handle `cui gap modes [--ipc on|off] [--lan on|off] [--lan-listen ADDR] [--lan-cidr CIDR]`.
pub async fn handle_gap_modes(
    ipc: Option<String>,
    lan: Option<String>,
    lan_listen: Option<String>,
    lan_cidrs: Vec<String>,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let ipc_bool = parse_toggle_flag(ipc.as_deref(), "--ipc")?;
    let lan_bool = parse_toggle_flag(lan.as_deref(), "--lan")?;

    let val = if ipc_bool.is_some()
        || lan_bool.is_some()
        || lan_listen.is_some()
        || !lan_cidrs.is_empty()
    {
        let mut input = serde_json::Map::new();
        if let Some(b) = ipc_bool {
            input.insert("localIpcEnabled".to_owned(), Value::Bool(b));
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
        println!("GAP v1.4.0 Transport Modes ({active} controller doors active)");
        println!("  local_ipc   : {ipc_ep}");
        println!("  offline_lan : {lan_ep}");
        println!("  http_server : {http_ep}");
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
