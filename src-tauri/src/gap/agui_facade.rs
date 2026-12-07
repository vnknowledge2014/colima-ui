//! Inbound AG-UI v1.0 (`ag-ui-protocol/ag-ui`) SSE facade and interrupt handler for GraphProtocol (`GAP v1.2.4`).
//!
//! Uses `gap-agui` (`AG_UI_PROTOCOL_VERSION`, `AgUiEvent`, `AgUiInterrupt`, `EventType`,
//! `RunAgentInput`, `RunOutcome`, `compact_events`, `encode_sse_stream`, `extract_gapql`,
//! `extract_user_intent`) to expose:
//! - `GET /ag-ui/capabilities` (`capabilities_json`)
//! - `POST /ag-ui` (`handle_agui_run`) with human-in-the-loop `RunOutcome::Interrupt` + `resume[]`.

use std::sync::atomic::{AtomicU64, Ordering};

use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use gap_agui::{
    compact_events, encode_sse_stream, extract_gapql, extract_user_intent, AgUiEvent,
    AgUiInterrupt, EventType, RunAgentInput, RunOutcome, AG_UI_PROTOCOL_VERSION,
};
use serde_json::{json, Map, Value};

use crate::gap::{gateway, GapExecuteRequest};

static AGUI_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_id(prefix: &str) -> String {
    let seq = AGUI_SEQ.fetch_add(1, Ordering::Relaxed);
    let ts = chrono::Utc::now().timestamp_millis();
    format!("{prefix}_{ts}_{seq}")
}

fn now_epoch_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0)
}

fn sse_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    headers
}

fn json_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers
}

/// Returns the capability document served by `GET /ag-ui/capabilities`.
pub fn capabilities_json() -> Value {
    json!({
        "protocol": "ag-ui",
        "version": AG_UI_PROTOCOL_VERSION,
        "mountPath": "/ag-ui",
        "transport": "sse",
        "interrupts": true,
        "streamCompaction": true,
        "spotlighting": true,
        "supportedEvents": [
            EventType::RunStarted,
            EventType::StepStarted,
            EventType::ToolCallStart,
            EventType::ToolCallArgs,
            EventType::ToolCallEnd,
            EventType::ToolCallResult,
            EventType::StateSnapshot,
            EventType::StateDelta,
            EventType::TextMessageStart,
            EventType::TextMessageContent,
            EventType::TextMessageEnd,
            EventType::StepFinished,
            EventType::RunFinished,
            EventType::RunError,
            EventType::Custom,
        ],
        "protocolAxes": ["MCP 2026-07-28", "A2A 1.0", "AG-UI 1.0"]
    })
}

/// Compacts `events` via `gap_agui::compact_events` and encodes them as SSE `data: ...\n\n` bytes.
pub fn encode_compacted_sse(events: &[AgUiEvent]) -> Vec<u8> {
    let compacted = compact_events(events);
    encode_sse_stream(&compacted)
}

/// Extracts an `AgUiInterrupt` when a gateway execution pauses for human approval (`INPUT_REQUIRED`).
pub fn detect_approval_interrupt(exec_val: &Value, run_id: &str) -> Option<AgUiInterrupt> {
    if let Some(pending) = exec_val
        .pointer("/extensions/gap/pendingApproval")
        .filter(|v| !v.is_null())
    {
        let id = pending
            .get("id")
            .or_else(|| pending.get("taskId"))
            .and_then(Value::as_str)
            .map_or_else(|| format!("int_{run_id}"), str::to_owned);
        return Some(AgUiInterrupt {
            id,
            reason: "approval_required".to_owned(),
            payload: pending.clone(),
        });
    }

    if exec_val
        .pointer("/extensions/gap/decision")
        .and_then(Value::as_str)
        .is_some_and(|d| d.eq_ignore_ascii_case("INPUT_REQUIRED"))
    {
        return Some(AgUiInterrupt {
            id: format!("int_{run_id}"),
            reason: "approval_required".to_owned(),
            payload: exec_val
                .pointer("/extensions/gap")
                .cloned()
                .unwrap_or(Value::Null),
        });
    }

    if let Some(errors) = exec_val.get("errors").and_then(Value::as_array) {
        for err in errors {
            let code = err.pointer("/extensions/code").and_then(Value::as_str);
            if matches!(
                code,
                Some("GAP_APPROVAL_REQUIRED" | "INPUT_REQUIRED" | "GAP_AUTH_REQUIRED")
            ) {
                let id = err
                    .pointer("/extensions/approvalId")
                    .and_then(Value::as_str)
                    .map_or_else(|| format!("int_{run_id}"), str::to_owned);
                return Some(AgUiInterrupt {
                    id,
                    reason: if code == Some("GAP_AUTH_REQUIRED") {
                        "auth_required".to_owned()
                    } else {
                        "approval_required".to_owned()
                    },
                    payload: err.clone(),
                });
            }
        }
    }

    None
}

fn push_text_message(
    events: &mut Vec<AgUiEvent>,
    message_id: &str,
    content: &str,
    timestamp: Option<u64>,
) {
    events.push(AgUiEvent::text_message_start(
        message_id,
        "assistant",
        timestamp,
    ));
    events.push(AgUiEvent::text_message_content(
        message_id, content, timestamp,
    ));
    events.push(AgUiEvent::text_message_end(message_id, timestamp));
}

fn format_compact_result_text(val: &Value) -> String {
    let mut cloned = val.clone();
    if let Some(gap_ext) = cloned
        .get_mut("extensions")
        .and_then(Value::as_object_mut)
        .and_then(|ext| ext.get_mut("gap"))
        .and_then(Value::as_object_mut)
    {
        gap_ext.remove("receipt");
    }
    let raw = serde_json::to_string(&cloned).unwrap_or_else(|_| "{}".to_owned());
    crate::redact::redact(&raw)
}

fn extract_gap_execute_request(
    gql_req: &gap_core::traits::GraphqlRequest,
    resume_approval: Option<&gap_agui::InterruptResume>,
) -> GapExecuteRequest {
    let gap_ext = gql_req.extensions.get("gap").and_then(Value::as_object);
    let features_receipt = gap_ext
        .and_then(|g| g.get("features"))
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("executionReceipt")));
    let include_receipt = features_receipt
        || gap_ext
            .and_then(|g| g.get("includeReceipt"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let dry_run = gap_ext
        .and_then(|g| g.get("dryRun"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let idempotency_key = gap_ext
        .and_then(|g| g.get("idempotencyKey"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut approved_by = gap_ext
        .and_then(|g| g.get("approvedBy"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut approval_id = gap_ext
        .and_then(|g| g.get("approvalId"))
        .and_then(Value::as_str)
        .map(str::to_owned);

    if let Some(resume) = resume_approval {
        if approval_id.is_none() {
            approval_id = resume
                .payload
                .get("approvalId")
                .or_else(|| resume.payload.get("approval_id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| Some(resume.interrupt_id.clone()));
        }
        if approved_by.is_none() {
            approved_by = resume
                .payload
                .get("approvedBy")
                .or_else(|| resume.payload.get("decidedBy"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| Some("agui-operator".to_owned()));
        }
    }

    GapExecuteRequest {
        query: gql_req.query.clone().unwrap_or_default(),
        variables: gql_req.variables.clone(),
        operation_name: gql_req.operation_name.clone(),
        include_receipt,
        dry_run,
        idempotency_key,
        approved_by,
        approval_id,
        extensions: if gql_req.extensions.is_empty() {
            None
        } else {
            Some(Value::Object(gql_req.extensions.clone()))
        },
    }
}

fn is_mutation_query(query: &str) -> bool {
    if let Ok(doc) = gap_ql::parse_executable_ast(query, "agui") {
        for def in &doc.definitions {
            let rendered = def.to_string();
            let trimmed = rendered.trim_start();
            if trimmed.strip_prefix("mutation").is_some_and(|rest| {
                rest.chars()
                    .next()
                    .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
            }) {
                return true;
            }
        }
    }
    false
}

/// Handles `POST /ag-ui` (`RunAgentInput`) and returns a compacted SSE stream (`text/event-stream`).
pub async fn handle_agui_run(body: Value) -> (StatusCode, HeaderMap, Vec<u8>) {
    let input: RunAgentInput = match serde_json::from_value(body) {
        Ok(parsed) => parsed,
        Err(e) => {
            let msg = crate::redact::redact(&format!("Invalid AG-UI RunAgentInput JSON: {e}"));
            let err_bytes = serde_json::to_vec(&json!({
                "error": {
                    "code": "GAP_PARSE_ERROR",
                    "message": msg,
                }
            }))
            .unwrap_or_default();
            return (StatusCode::BAD_REQUEST, json_headers(), err_bytes);
        }
    };

    let thread_id = if input.thread_id.trim().is_empty() {
        next_id("thr")
    } else {
        input.thread_id.clone()
    };
    let run_id = if input.run_id.trim().is_empty() {
        next_id("run")
    } else {
        input.run_id.clone()
    };
    let now_ms = Some(now_epoch_ms());
    let message_id = format!("msg_{run_id}");

    let mut events: Vec<AgUiEvent> = Vec::with_capacity(12);
    let mut start_ev =
        AgUiEvent::run_started(&thread_id, &run_id, input.parent_run_id.clone(), now_ms);
    let mut base_meta = Map::new();
    base_meta.insert("protocol".to_owned(), json!("ag-ui"));
    base_meta.insert("version".to_owned(), json!(AG_UI_PROTOCOL_VERSION));

    let gw = match gateway() {
        Ok(g) => g,
        Err(e) => {
            start_ev.metadata = Some(base_meta);
            events.push(start_ev);
            events.push(AgUiEvent::run_error(
                crate::redact::redact(&e),
                "GAP_INTERNAL",
                now_ms,
            ));
            return (StatusCode::OK, sse_headers(), encode_compacted_sse(&events));
        }
    };

    let status = gw.status();
    let generation = status.snapshot_generation;
    base_meta.insert("generation".to_owned(), json!(generation));
    start_ev.metadata = Some(base_meta.clone());
    events.push(start_ev);

    // 1. Process `resume[]` first when resuming an interrupt.
    if let Some(resume_item) = input.resume.first() {
        let is_approve = resume_item.status.eq_ignore_ascii_case("approve")
            || resume_item.status.eq_ignore_ascii_case("approved");
        let is_deny = resume_item.status.eq_ignore_ascii_case("deny")
            || resume_item.status.eq_ignore_ascii_case("denied");

        if is_deny || (is_approve && extract_gapql(&input).is_none()) {
            let decision = if is_approve { "approve" } else { "deny" };
            let note = resume_item
                .payload
                .get("note")
                .or_else(|| resume_item.payload.get("reason"))
                .and_then(Value::as_str);

            events.push(AgUiEvent::step_started("gap.interrupt_resume", now_ms));
            let tool_call_id = format!("tc_{run_id}");
            events.push(AgUiEvent::tool_call_start(
                &tool_call_id,
                "gap_task",
                Some(message_id.clone()),
                now_ms,
            ));
            events.push(AgUiEvent::tool_call_args(
                &tool_call_id,
                json!({
                    "action": "decide",
                    "id": resume_item.interrupt_id,
                    "decision": decision,
                    "note": note,
                })
                .to_string(),
                now_ms,
            ));
            events.push(AgUiEvent::tool_call_end(&tool_call_id, now_ms));

            match gw
                .decide_approval(&resume_item.interrupt_id, decision, note)
                .await
            {
                Ok(res) => {
                    let result_text = format_compact_result_text(&res);
                    let receipt_opt = res
                        .pointer("/executionResult/extensions/gap/receipt")
                        .cloned();

                    let mut tcr = AgUiEvent::tool_call_result(
                        format!("tmsg_{run_id}"),
                        &tool_call_id,
                        &result_text,
                        now_ms,
                    );
                    if let Some(ref r) = receipt_opt {
                        let mut tcr_meta = Map::new();
                        tcr_meta.insert("executionReceipt".to_owned(), r.clone());
                        tcr.metadata = Some(tcr_meta);
                    }
                    events.push(tcr);
                    if let Some(ref r) = receipt_opt {
                        events.push(AgUiEvent::custom("executionReceipt", r.clone(), now_ms));
                    }

                    let mut next_state = match &input.state {
                        Value::Object(m) => m.clone(),
                        _ => Map::new(),
                    };
                    next_state.insert("generation".to_owned(), json!(generation));
                    next_state.insert(
                        "resumedInterruptId".to_owned(),
                        json!(resume_item.interrupt_id),
                    );
                    next_state.insert("decision".to_owned(), json!(decision));
                    next_state.insert("result".to_owned(), res.clone());
                    events.push(AgUiEvent::state_snapshot(Value::Object(next_state), now_ms));
                    push_text_message(&mut events, &message_id, &result_text, now_ms);
                    events.push(AgUiEvent::step_finished("gap.interrupt_resume", now_ms));

                    let mut fin = AgUiEvent::run_finished(
                        &thread_id,
                        &run_id,
                        RunOutcome::Success,
                        Some(res),
                        now_ms,
                    );
                    let mut fin_meta = base_meta;
                    if let Some(r) = receipt_opt {
                        fin_meta.insert("executionReceipt".to_owned(), r);
                    }
                    fin.metadata = Some(fin_meta);
                    events.push(fin);
                    return (StatusCode::OK, sse_headers(), encode_compacted_sse(&events));
                }
                Err(err_msg) => {
                    let safe_err = crate::redact::redact(&err_msg);
                    events.push(AgUiEvent::state_snapshot(
                        json!({
                            "generation": generation,
                            "resumedInterruptId": resume_item.interrupt_id,
                            "decision": decision,
                            "error": safe_err,
                        }),
                        now_ms,
                    ));
                    events.push(AgUiEvent::step_finished("gap.interrupt_resume", now_ms));
                    events.push(AgUiEvent::run_error(
                        safe_err,
                        "GAP_VALIDATION_ERROR",
                        now_ms,
                    ));
                    return (StatusCode::OK, sse_headers(), encode_compacted_sse(&events));
                }
            }
        } else if !is_approve {
            events.push(AgUiEvent::step_started("gap.interrupt_resume", now_ms));
            events.push(AgUiEvent::step_finished("gap.interrupt_resume", now_ms));
            events.push(AgUiEvent::run_error(
                format!(
                    "Unsupported interrupt resume status `{}`",
                    resume_item.status
                ),
                "GAP_VALIDATION_ERROR",
                now_ms,
            ));
            return (StatusCode::OK, sse_headers(), encode_compacted_sse(&events));
        }
    }

    // 2. Explicit GAP-QL execution via `forwardedProps.gapql`.
    if let Some(gql_req) = extract_gapql(&input) {
        let approved_resume = input.resume.iter().find(|r| {
            r.status.eq_ignore_ascii_case("approve") || r.status.eq_ignore_ascii_case("approved")
        });
        let exec_req = extract_gap_execute_request(&gql_req, approved_resume);
        let tool_name = if is_mutation_query(&exec_req.query) {
            "gap_mutate"
        } else {
            "gap_query"
        };

        events.push(AgUiEvent::step_started("gap.execute", now_ms));
        let tool_call_id = format!("tc_{run_id}");
        events.push(AgUiEvent::tool_call_start(
            &tool_call_id,
            tool_name,
            Some(message_id.clone()),
            now_ms,
        ));
        if let Ok(args_str) = serde_json::to_string(&exec_req) {
            events.push(AgUiEvent::tool_call_args(&tool_call_id, args_str, now_ms));
        }
        events.push(AgUiEvent::tool_call_end(&tool_call_id, now_ms));

        let exec_val = gw.execute(exec_req).await;
        let receipt_opt = exec_val.pointer("/extensions/gap/receipt").cloned();

        if let Some(interrupt) = detect_approval_interrupt(&exec_val, &run_id) {
            let mut next_state = match &input.state {
                Value::Object(m) => m.clone(),
                _ => Map::new(),
            };
            next_state.insert("generation".to_owned(), json!(generation));
            next_state.insert("status".to_owned(), json!("input_required"));
            next_state.insert("pendingInterrupt".to_owned(), json!(&interrupt));
            next_state.insert("threadId".to_owned(), json!(&thread_id));
            events.push(AgUiEvent::state_snapshot(Value::Object(next_state), now_ms));
            if let Some(ref r) = receipt_opt {
                events.push(AgUiEvent::custom("executionReceipt", r.clone(), now_ms));
            }
            events.push(AgUiEvent::step_finished("gap.execute", now_ms));

            let mut fin = AgUiEvent::run_finished(
                &thread_id,
                &run_id,
                RunOutcome::Interrupt {
                    interrupts: vec![interrupt],
                },
                None,
                now_ms,
            );
            let mut fin_meta = base_meta;
            if let Some(r) = receipt_opt {
                fin_meta.insert("executionReceipt".to_owned(), r);
            }
            fin.metadata = Some(fin_meta);
            events.push(fin);
            return (StatusCode::OK, sse_headers(), encode_compacted_sse(&events));
        }

        let result_text = format_compact_result_text(&exec_val);
        let mut tcr = AgUiEvent::tool_call_result(
            format!("tmsg_{run_id}"),
            &tool_call_id,
            &result_text,
            now_ms,
        );
        if let Some(ref r) = receipt_opt {
            let mut tcr_meta = Map::new();
            tcr_meta.insert("executionReceipt".to_owned(), r.clone());
            tcr.metadata = Some(tcr_meta);
        }
        events.push(tcr);
        if let Some(ref r) = receipt_opt {
            events.push(AgUiEvent::custom("executionReceipt", r.clone(), now_ms));
        }

        let mut next_state = match &input.state {
            Value::Object(m) => m.clone(),
            _ => Map::new(),
        };
        next_state.insert("generation".to_owned(), json!(generation));
        if let Some(data) = exec_val.get("data") {
            next_state.insert("lastData".to_owned(), data.clone());
        }
        if let Some(errs) = exec_val.get("errors") {
            next_state.insert("errors".to_owned(), errs.clone());
        }
        events.push(AgUiEvent::state_snapshot(Value::Object(next_state), now_ms));
        push_text_message(&mut events, &message_id, &result_text, now_ms);
        events.push(AgUiEvent::step_finished("gap.execute", now_ms));

        let mut fin = AgUiEvent::run_finished(
            &thread_id,
            &run_id,
            RunOutcome::Success,
            exec_val.get("data").cloned(),
            now_ms,
        );
        let mut fin_meta = base_meta;
        if let Some(r) = receipt_opt {
            fin_meta.insert("executionReceipt".to_owned(), r);
        }
        fin.metadata = Some(fin_meta);
        events.push(fin);
        return (StatusCode::OK, sse_headers(), encode_compacted_sse(&events));
    }

    // 3. Natural-language user intent -> advisory `gap.resolve` discovery (never mutates).
    if let Some(intent) = extract_user_intent(&input) {
        events.push(AgUiEvent::step_started("gap.discover", now_ms));
        let tool_call_id = format!("tc_{run_id}");
        events.push(AgUiEvent::tool_call_start(
            &tool_call_id,
            "gap_search",
            Some(message_id.clone()),
            now_ms,
        ));
        events.push(AgUiEvent::tool_call_args(
            &tool_call_id,
            json!({ "intent": &intent, "maxCandidates": 5 }).to_string(),
            now_ms,
        ));
        events.push(AgUiEvent::tool_call_end(&tool_call_id, now_ms));

        let mut vars = Map::new();
        vars.insert("intent".to_owned(), json!(intent));
        let resolve_req = GapExecuteRequest {
            query: "query ResolveIntent($intent: String!) { gap { resolve(input: { intent: $intent, maxCandidates: 5 }) { outcome abstentionReason router tokensEstimate candidates { operationName branch reason score skeleton } } } }".to_owned(),
            variables: vars,
            operation_name: Some("ResolveIntent".to_owned()),
            include_receipt: false,
            dry_run: false,
            idempotency_key: None,
            approved_by: None,
            approval_id: None,
            extensions: None,
        };
        let resolve_val = gw.execute(resolve_req).await;
        let result_text = format_compact_result_text(&resolve_val);
        events.push(AgUiEvent::tool_call_result(
            format!("tmsg_{run_id}"),
            &tool_call_id,
            &result_text,
            now_ms,
        ));
        events.push(AgUiEvent::state_snapshot(
            json!({
                "generation": generation,
                "resolve": resolve_val.pointer("/data/gap/resolve").cloned().unwrap_or(Value::Null),
            }),
            now_ms,
        ));
        push_text_message(&mut events, &message_id, &result_text, now_ms);
        events.push(AgUiEvent::step_finished("gap.discover", now_ms));

        let mut fin = AgUiEvent::run_finished(
            &thread_id,
            &run_id,
            RunOutcome::Success,
            resolve_val.get("data").cloned(),
            now_ms,
        );
        fin.metadata = Some(base_meta);
        events.push(fin);
        return (StatusCode::OK, sse_headers(), encode_compacted_sse(&events));
    }

    // 4. Overview fallback returning L0 MetaGraph.
    events.push(AgUiEvent::step_started("gap.overview", now_ms));
    let meta = gw.metagraph_json();
    events.push(AgUiEvent::state_snapshot(meta.clone(), now_ms));
    let help = format!(
        "GAP gateway ready (generation {generation}, {} branches). Supply forwardedProps.gapql or a user intent message.",
        status.branch_count
    );
    push_text_message(&mut events, &message_id, &help, now_ms);
    events.push(AgUiEvent::step_finished("gap.overview", now_ms));
    let mut fin =
        AgUiEvent::run_finished(&thread_id, &run_id, RunOutcome::Success, Some(meta), now_ms);
    fin.metadata = Some(base_meta);
    events.push(fin);
    (StatusCode::OK, sse_headers(), encode_compacted_sse(&events))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_advertises_agui_v1_and_axes() {
        let caps = capabilities_json();
        assert_eq!(caps.get("protocol"), Some(&json!("ag-ui")));
        assert_eq!(caps.get("version"), Some(&json!(AG_UI_PROTOCOL_VERSION)));
        assert_eq!(caps.get("interrupts"), Some(&json!(true)));
        assert_eq!(caps.get("streamCompaction"), Some(&json!(true)));
    }

    #[test]
    fn sse_compaction_and_interrupt_encoding_roundtrips() {
        let interrupt = AgUiInterrupt {
            id: "apr-123".to_owned(),
            reason: "approval_required".to_owned(),
            payload: json!({
                "operation": "vmDelete",
                "sideEffect": "IRREVERSIBLE",
            }),
        };

        let events = vec![
            AgUiEvent::run_started("thr-1", "run-1", None, Some(1_000)),
            AgUiEvent::step_started("gap.execute", Some(1_001)),
            AgUiEvent::text_message_start("m1", "assistant", Some(1_002)),
            AgUiEvent::text_message_content("m1", "Awaiting ", Some(1_003)),
            AgUiEvent::text_message_content("m1", "approval", Some(1_004)),
            AgUiEvent::text_message_end("m1", Some(1_005)),
            AgUiEvent::state_snapshot(
                json!({ "status": "input_required", "pendingInterrupt": &interrupt }),
                Some(1_006),
            ),
            AgUiEvent::step_finished("gap.execute", Some(1_007)),
            AgUiEvent::run_finished(
                "thr-1",
                "run-1",
                RunOutcome::Interrupt {
                    interrupts: vec![interrupt.clone()],
                },
                None,
                Some(1_008),
            ),
        ];

        let sse_bytes = encode_compacted_sse(&events);
        let sse_str = String::from_utf8(sse_bytes).expect("valid UTF-8 SSE");

        let frames: Vec<Value> = sse_str
            .split("\n\n")
            .filter(|block| !block.trim().is_empty())
            .map(|block| {
                let data_line = block.strip_prefix("data: ").expect("SSE data prefix");
                serde_json::from_str(data_line).expect("valid JSON event")
            })
            .collect();

        // Two adjacent TEXT_MESSAGE_CONTENT chunks compacted into one frame (9 -> 8 frames).
        assert_eq!(frames.len(), 8);
        let text_frames: Vec<&Value> = frames
            .iter()
            .filter(|f| f.get("type") == Some(&json!("TEXT_MESSAGE_CONTENT")))
            .collect();
        assert_eq!(text_frames.len(), 1);
        assert_eq!(
            text_frames[0].get("delta"),
            Some(&json!("Awaiting approval"))
        );

        let fin = frames.last().expect("RUN_FINISHED frame");
        assert_eq!(fin.get("type"), Some(&json!("RUN_FINISHED")));
        assert_eq!(fin.pointer("/outcome/type"), Some(&json!("interrupt")));
        assert_eq!(
            fin.pointer("/outcome/interrupts/0/id"),
            Some(&json!("apr-123"))
        );
        assert_eq!(
            fin.pointer("/outcome/interrupts/0/reason"),
            Some(&json!("approval_required"))
        );
    }

    #[test]
    fn detect_approval_interrupt_reads_pending_approval_and_errors() {
        let pending_resp = json!({
            "data": null,
            "errors": [],
            "extensions": {
                "gap": {
                    "decision": "INPUT_REQUIRED",
                    "pendingApproval": {
                        "id": "apr-xyz",
                        "operation": "imagePrune"
                    }
                }
            }
        });
        let int1 = detect_approval_interrupt(&pending_resp, "run-9").expect("interrupt");
        assert_eq!(int1.id, "apr-xyz");
        assert_eq!(int1.reason, "approval_required");

        let err_resp = json!({
            "data": null,
            "errors": [{
                "message": "Approval required",
                "extensions": {
                    "code": "GAP_APPROVAL_REQUIRED",
                    "approvalId": "apr-err-1"
                }
            }]
        });
        let int2 = detect_approval_interrupt(&err_resp, "run-10").expect("err interrupt");
        assert_eq!(int2.id, "apr-err-1");
        assert_eq!(int2.reason, "approval_required");
    }

    #[test]
    fn extract_gapql_and_user_intent_helpers_work() {
        let input: RunAgentInput = serde_json::from_value(json!({
            "threadId": "t1",
            "runId": "r1",
            "messages": [{ "role": "user", "content": "list containers" }],
            "forwardedProps": {
                "gapql": {
                    "query": "{ dockerContainers { id name } }"
                }
            }
        }))
        .expect("parse RunAgentInput");

        assert_eq!(
            extract_user_intent(&input).as_deref(),
            Some("list containers")
        );
        let gql = extract_gapql(&input).expect("extract gapql");
        assert_eq!(
            gql.query.as_deref(),
            Some("{ dockerContainers { id name } }")
        );
    }
}
