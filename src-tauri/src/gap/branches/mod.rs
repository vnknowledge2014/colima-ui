//! In-process zero-spawn GraphProtocol NGC (`gap.ngc.v1.Connector`) branches for ColimaUI (`v2.0.1`).
//!
//! All 8 domain branches (`system`, `colima`, `docker`, `k8s`, `security`, `net`, `kb`, `sandbox`) share this
//! module's schema generator, prost<->JSON converters, bounded idempotency replay cache (`FED-010`),
//! `dry_run` handler (`NGC-031`), and RAII broadcast subscription streamer (`NGC-040`).

pub mod colima;
pub mod docker;
pub mod k8s;
pub mod kb;
pub mod net;
pub mod sandbox;
pub mod security;
pub mod system;

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Mutex;

use async_stream::stream;
use futures_util::stream as fut_stream;
use gap_core::error::{NgcErrorCode, NgcErrorInfo};
use gap_ngc_sdk::connector::{BoxStream, NgcResult};
use gap_ngc_sdk::error::{json_map_to_prost_struct, prost_struct_to_json_map};
use gap_proto::NGC_WIRE_VERSION;
use gap_proto::ngc::v1::{
    Capabilities as ProtoCapabilities, Complete, ConnectorDescription, DescribeRequest,
    DescribeResponse, Event, Limits, MetaSummary, MutateRequest, MutateResponse, MutationOutcome,
    OpKind, OperationDescriptor, Protocol as ProtoProtocol, QueryResponse, RowSetChunk,
    SideEffectHint, query_response,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tokio_stream::StreamExt as _;
use tokio_stream::wrappers::BroadcastStream;
use tokio_util::sync::CancellationToken;

const MAX_REPLAY_ENTRIES: usize = 256;

/// Caller scope classification emitted in `OperationDescriptor.annotations` and enforced by Cedar (`INV-05`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpScope {
    PeerCallable,
    DesktopLocal,
}

/// Single source of truth describing both a GraphQL field in `schema_sdl` and its
/// matching `OperationDescriptor` so composition never hits field/descriptor drift.
#[derive(Clone, Copy)]
pub struct BranchOpSpec {
    pub name: &'static str,
    pub kind: OpKind,
    pub side_effect: SideEffectHint,
    pub compensate: Option<&'static str>,
    pub description: &'static str,
    pub args_sdl: &'static str,
    pub return_type: &'static str,
    pub idempotent: bool,
    pub cost_weight: u32,
    pub input_schema_json: Option<&'static str>,
    pub example_intent: Option<&'static str>,
    pub example_gapql: Option<&'static str>,
    pub scope: OpScope,
}

impl BranchOpSpec {
    pub const fn query(name: &'static str, return_type: &'static str, description: &'static str) -> Self {
        Self {
            name,
            kind: OpKind::Query,
            side_effect: SideEffectHint::SeNone,
            compensate: None,
            description,
            args_sdl: "(input: JSON)",
            return_type,
            idempotent: true,
            cost_weight: 1,
            input_schema_json: None,
            example_intent: None,
            example_gapql: None,
            scope: OpScope::PeerCallable,
        }
    }

    pub const fn query_args(
        name: &'static str,
        args_sdl: &'static str,
        return_type: &'static str,
        description: &'static str,
    ) -> Self {
        Self {
            name,
            kind: OpKind::Query,
            side_effect: SideEffectHint::SeNone,
            compensate: None,
            description,
            args_sdl,
            return_type,
            idempotent: true,
            cost_weight: 1,
            input_schema_json: None,
            example_intent: None,
            example_gapql: None,
            scope: OpScope::PeerCallable,
        }
    }

    pub const fn mutation(
        name: &'static str,
        side_effect: SideEffectHint,
        return_type: &'static str,
        description: &'static str,
    ) -> Self {
        Self {
            name,
            kind: OpKind::Mutation,
            side_effect,
            compensate: None,
            description,
            args_sdl: "(input: JSON)",
            return_type,
            idempotent: false,
            cost_weight: 2,
            input_schema_json: None,
            example_intent: None,
            example_gapql: None,
            scope: OpScope::PeerCallable,
        }
    }

    pub const fn mutation_reversible(
        name: &'static str,
        compensate: &'static str,
        return_type: &'static str,
        description: &'static str,
    ) -> Self {
        Self {
            name,
            kind: OpKind::Mutation,
            side_effect: SideEffectHint::SeReversible,
            compensate: Some(compensate),
            description,
            args_sdl: "(input: JSON)",
            return_type,
            idempotent: false,
            cost_weight: 2,
            input_schema_json: None,
            example_intent: None,
            example_gapql: None,
            scope: OpScope::PeerCallable,
        }
    }

    pub const fn subscription(
        name: &'static str,
        args_sdl: &'static str,
        return_type: &'static str,
        description: &'static str,
    ) -> Self {
        Self {
            name,
            kind: OpKind::Subscription,
            side_effect: SideEffectHint::SeNone,
            compensate: None,
            description,
            args_sdl,
            return_type,
            idempotent: true,
            cost_weight: 1,
            input_schema_json: None,
            example_intent: None,
            example_gapql: None,
            scope: OpScope::PeerCallable,
        }
    }

    /// Attach a JSON Schema describing accepted `input` arguments (including enums and required keys).
    pub const fn with_schema(mut self, schema_json: &'static str) -> Self {
        self.input_schema_json = Some(schema_json);
        self
    }

    /// Attach a canonical positive natural-language intent + GAPQL example.
    pub const fn with_example(mut self, intent: &'static str, gapql: &'static str) -> Self {
        self.example_intent = Some(intent);
        self.example_gapql = Some(gapql);
        self
    }

    /// Mark an operation as restricted to local desktop callers (blocked for federated `service` peers).
    pub const fn desktop_local(mut self) -> Self {
        self.scope = OpScope::DesktopLocal;
        self
    }
}

fn summarize_input_schema(schema: &Map<String, Value>) -> (Option<String>, Option<String>) {
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return (None, None);
    };
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map_or_default(|arr| arr.iter().filter_map(Value::as_str).collect());
    let mut keys = Vec::with_capacity(props.len());
    let mut parts = Vec::with_capacity(props.len());
    for (k, v) in props {
        keys.push(k.as_str());
        let req_mark = if required.contains(&k.as_str()) { "*" } else { "" };
        if let Some(enum_vals) = v.get("enum").and_then(Value::as_array) {
            let rendered: Vec<String> = enum_vals
                .iter()
                .filter_map(|ev| ev.as_str().map(str::to_owned).or_else(|| Some(ev.to_string())))
                .collect();
            parts.push(format!("{k}{req_mark}: {{{}}}", rendered.join("|")));
        } else if let Some(ty) = v.get("type").and_then(Value::as_str) {
            parts.push(format!("{k}{req_mark}: {ty}"));
        } else {
            parts.push(format!("{k}{req_mark}"));
        }
    }
    let keys_csv = if keys.is_empty() {
        None
    } else {
        Some(keys.join(","))
    };
    let doc_hint = if parts.is_empty() {
        None
    } else {
        Some(format!("Args: {}", parts.join(", ")))
    };
    (keys_csv, doc_hint)
}

/// Builds a valid [`DescribeResponse`] with deterministic BLAKE3 `spec_hash`, `capabilities.idempotency = true`,
/// JSON Schema `input_schema`, canonical `examples`, and Cedar/approval/scope `annotations`.
pub fn build_describe_response(
    req: &DescribeRequest,
    connector_id: &str,
    extra_types_sdl: &str,
    ops: &[BranchOpSpec],
    node_categories: &[&str],
    edge_predicates: &[&str],
    synopsis_hint: &str,
) -> DescribeResponse {
    let mut query_fields = String::new();
    let mut mutation_fields = String::new();
    let mut subscription_fields = String::new();
    let mut descriptors = Vec::with_capacity(ops.len());

    for spec in ops {
        let side_effect_dir = if spec.kind == OpKind::Mutation {
            match spec.side_effect {
                SideEffectHint::SeIrreversible => " @sideEffect(level: IRREVERSIBLE)",
                SideEffectHint::SeReversible => " @sideEffect(level: REVERSIBLE)",
                _ => " @sideEffect(level: NONE)",
            }
        } else {
            ""
        };
        let comp_dir = spec
            .compensate
            .map_or_else(String::new, |c| format!(" @compensate(with: \"{c}\")"));

        let parsed_schema: Option<Map<String, Value>> = spec
            .input_schema_json
            .and_then(|s| serde_json::from_str::<Map<String, Value>>(s).ok());
        let (input_keys_csv, schema_doc_hint) = parsed_schema
            .as_ref()
            .map_or((None, None), summarize_input_schema);

        let side_effect_label = match spec.side_effect {
            SideEffectHint::SeIrreversible => "IRREVERSIBLE",
            SideEffectHint::SeReversible => "REVERSIBLE",
            _ => "NONE",
        };
        let scope_label = match spec.scope {
            OpScope::DesktopLocal => "desktop_local",
            OpScope::PeerCallable => "peer_callable",
        };
        let approval_gate = if spec.side_effect == SideEffectHint::SeIrreversible {
            "required_for_non_desktop"
        } else {
            "none"
        };

        let mut doc = spec.description.to_owned();
        if let Some(ref hint) = schema_doc_hint {
            doc.push(' ');
            doc.push_str(hint);
            doc.push('.');
        }
        if spec.scope == OpScope::DesktopLocal {
            doc.push_str(" [scope: desktop_local]");
        }
        if spec.side_effect == SideEffectHint::SeIrreversible {
            doc.push_str(" [approval: required_for_non_desktop]");
        }

        let line = format!(
            "  \"\"\"{}\"\"\"\n  {}{}: {}{}{} @cost(weight: {})\n",
            doc.replace('"', "'"),
            spec.name,
            spec.args_sdl,
            spec.return_type,
            side_effect_dir,
            comp_dir,
            spec.cost_weight.max(1)
        );
        match spec.kind {
            OpKind::Query => query_fields.push_str(&line),
            OpKind::Mutation => mutation_fields.push_str(&line),
            OpKind::Subscription => subscription_fields.push_str(&line),
            _ => {}
        }

        let mut annotations = std::collections::HashMap::new();
        annotations.insert("side_effect".to_owned(), side_effect_label.to_owned());
        annotations.insert("approval_gate".to_owned(), approval_gate.to_owned());
        annotations.insert("principal_scope".to_owned(), scope_label.to_owned());
        annotations.insert(
            "dry_run_supported".to_owned(),
            if spec.kind == OpKind::Mutation {
                "true"
            } else {
                "false"
            }
            .to_owned(),
        );
        if let Some(comp) = spec.compensate {
            annotations.insert("compensate".to_owned(), comp.to_owned());
        }
        if let Some(keys_csv) = input_keys_csv {
            annotations.insert("input_keys".to_owned(), keys_csv);
        }

        let examples = match (spec.example_intent, spec.example_gapql) {
            (Some(intent), Some(gapql)) => vec![gap_proto::ngc::v1::Example {
                intent: intent.to_owned(),
                gapql: gapql.to_owned(),
                negative: false,
            }],
            _ => Vec::new(),
        };

        let input_schema = parsed_schema.as_ref().map(json_map_to_prost_struct);

        descriptors.push(OperationDescriptor {
            name: spec.name.to_owned(),
            kind: spec.kind as i32,
            description: doc,
            input_schema,
            side_effect_hint: spec.side_effect as i32,
            idempotent_hint: spec.idempotent,
            supports_dry_run: spec.kind == OpKind::Mutation,
            compensation_operation: spec.compensate.unwrap_or("").to_owned(),
            examples,
            cost_weight: spec.cost_weight.max(1),
            annotations,
            ..OperationDescriptor::default()
        });
    }

    let mut sdl = String::new();
    if !extra_types_sdl.trim().is_empty() {
        sdl.push_str(extra_types_sdl.trim());
        sdl.push_str("\n\n");
    }
    if !query_fields.is_empty() {
        let _ = writeln!(sdl, "type Query {{\n{query_fields}}}");
    }
    if !mutation_fields.is_empty() {
        let _ = writeln!(sdl, "type Mutation {{\n{mutation_fields}}}");
    }
    let has_sub = !subscription_fields.is_empty();
    if has_sub {
        let _ = writeln!(sdl, "type Subscription {{\n{subscription_fields}}}");
    }

    let spec_hash = blake3::hash(sdl.as_bytes()).to_hex().to_string();
    if !req.known_spec_hash.is_empty() && req.known_spec_hash == spec_hash {
        return DescribeResponse {
            not_modified: true,
            description: None,
        };
    }

    DescribeResponse {
        not_modified: false,
        description: Some(ConnectorDescription {
            connector_id: connector_id.to_owned(),
            connector_version: env!("CARGO_PKG_VERSION").to_owned(),
            ngc_version: NGC_WIRE_VERSION.to_owned(),
            protocol: ProtoProtocol::Graphql as i32,
            spec_hash,
            capabilities: Some(ProtoCapabilities {
                idempotency: true,
                dry_run: true,
                subscribe: has_sub,
                ..ProtoCapabilities::default()
            }),
            limits: Some(Limits {
                max_batch_size: 32,
                max_in_flight: 32,
                max_page_size: 200,
                default_timeout_ms: 300_000,
                max_response_bytes: 16_777_216,
            }),
            schema_sdl: sdl,
            operations: descriptors,
            meta: Some(MetaSummary {
                node_categories: node_categories.iter().map(|s| (*s).to_owned()).collect(),
                edge_predicates: edge_predicates.iter().map(|s| (*s).to_owned()).collect(),
                synopsis_hint: synopsis_hint.to_owned(),
            }),
            auth: None,
        }),
    }
}

/// Combined GraphQL payload/event types SDL across all 8 core ColimaUI branches.
pub(crate) fn combined_peer_types_sdl() -> String {
    [
        system::TYPES_SDL,
        colima::TYPES_SDL,
        docker::TYPES_SDL,
        k8s::TYPES_SDL,
        security::TYPES_SDL,
        net::TYPES_SDL,
        kb::TYPES_SDL,
        sandbox::TYPES_SDL,
    ]
    .iter()
    .map(|s| s.trim())
    .collect::<Vec<_>>()
    .join("\n\n")
}

/// All `Query` and `Mutation` descriptors exposed to external local/federated NGC peers.
/// Excludes `OpScope::DesktopLocal` ops and `OpKind::Subscription` streams.
pub(crate) fn all_peer_callable_ops() -> Vec<BranchOpSpec> {
    let mut out = Vec::new();
    for branch_ops in [
        system::OPS,
        colima::OPS,
        docker::OPS,
        k8s::OPS,
        security::OPS,
        net::OPS,
        kb::OPS,
        sandbox::OPS,
    ] {
        for spec in branch_ops {
            if spec.scope == OpScope::PeerCallable
                && matches!(spec.kind, OpKind::Query | OpKind::Mutation)
            {
                out.push(*spec);
            }
        }
    }
    out
}

/// Returns `true` when `op_name` is marked `OpScope::DesktopLocal` in any core branch.
pub(crate) fn is_desktop_local_op(op_name: &str) -> bool {
    for branch_ops in [
        system::OPS,
        colima::OPS,
        docker::OPS,
        k8s::OPS,
        security::OPS,
        net::OPS,
        kb::OPS,
        sandbox::OPS,
    ] {
        if branch_ops
            .iter()
            .any(|spec| spec.name == op_name && spec.scope == OpScope::DesktopLocal)
        {
            return true;
        }
    }
    false
}

/// Strips an optional `<branch>.` prefix emitted by GraphProtocol `runPipeline`/`submitTask` dispatchers.
pub fn normalize_branch_op<'a>(branch: &str, op: &'a str) -> &'a str {
    op.strip_prefix(branch)
        .and_then(|rest| rest.strip_prefix('.'))
        .unwrap_or(op)
}

/// Normalize JSON values decoded from `prost_types::Struct` back into integer JSON numbers
/// whenever a finite `f64` `NumberValue` has zero fractional part and fits cleanly in `u64`/`i64`.
///
/// Protobuf `google.protobuf.Value` represents every number as an IEEE-754 `f64`, causing
/// `serde_json::from_value` into integer struct fields (`u32`, `u64`, `i64`, etc.) to fail with
/// `invalid type: floating point '8.0', expected u32` across all NGC branches.
pub fn normalize_prost_json(value: Value) -> Value {
    const U64_UPPER_EXCL: f64 = 18_446_744_073_709_551_616.0; // 2^64 (exact power of 2 in f64)
    const I64_LOWER_INCL: f64 = -9_223_372_036_854_775_808.0; // -2^63 (exact power of 2 in f64)

    match value {
        Value::Number(num) => {
            if num.is_u64() || num.is_i64() {
                return Value::Number(num);
            }
            if let Some(f) = num.as_f64() {
                if f.is_finite() && f.fract() == 0.0 {
                    if (0.0..U64_UPPER_EXCL).contains(&f) {
                        return Value::Number(serde_json::Number::from(f as u64));
                    }
                    if (I64_LOWER_INCL..0.0).contains(&f) {
                        return Value::Number(serde_json::Number::from(f as i64));
                    }
                }
            }
            Value::Number(num)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(normalize_prost_json).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, normalize_prost_json(v)))
                .collect(),
        ),
        other => other,
    }
}

/// Extract normalized JSON input from `QueryRequest::arguments` or `MutateRequest::arguments`.
///
/// Supports both explicit `input` wrapper (`op(input: {...})`) and flat named fields (`op(all: true)`).
pub fn extract_input(args: Option<&prost_types::Struct>) -> Value {
    let Some(st) = args else {
        return Value::Object(Map::new());
    };
    let map = prost_struct_to_json_map(st);
    let normalized = normalize_prost_json(Value::Object(map));
    if let Some(inner) = normalized.get("input") {
        if !inner.is_null() {
            return inner.clone();
        }
    }
    normalized
}

/// Merge flat GraphQL arguments alongside explicit `input` so helpers find either spelling.
pub fn extract_raw_map(args: Option<&prost_types::Struct>) -> Value {
    let Some(st) = args else {
        return Value::Object(Map::new());
    };
    let map = prost_struct_to_json_map(st);
    normalize_prost_json(Value::Object(map))
}

pub fn arg_opt_str<'a>(val: &'a Value, keys: &[&str]) -> Option<&'a str> {
    if let Some(obj) = val.as_object() {
        for k in keys {
            if let Some(s) = obj.get(*k).and_then(Value::as_str) {
                return Some(s);
            }
        }
        if let Some(inner) = obj.get("input").and_then(Value::as_object) {
            for k in keys {
                if let Some(s) = inner.get(*k).and_then(Value::as_str) {
                    return Some(s);
                }
            }
        }
    }
    None
}

pub fn arg_str(val: &Value, keys: &[&str], default: &str) -> String {
    arg_opt_str(val, keys).unwrap_or(default).to_owned()
}

pub fn arg_req_str(val: &Value, keys: &[&str], field_label: &str) -> NgcResult<String> {
    arg_opt_str(val, keys)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            NgcErrorInfo::new(
                NgcErrorCode::InvalidArgument,
                format!("Missing required field `{field_label}`"),
            )
        })
}

pub fn arg_opt_bool(val: &Value, keys: &[&str]) -> Option<bool> {
    let find_in = |obj: &Map<String, Value>| -> Option<bool> {
        for k in keys {
            if let Some(v) = obj.get(*k) {
                if let Some(b) = v.as_bool() {
                    return Some(b);
                }
                if let Some(s) = v.as_str() {
                    return Some(matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"));
                }
            }
        }
        None
    };
    let obj = val.as_object()?;
    find_in(obj).or_else(|| obj.get("input").and_then(Value::as_object).and_then(find_in))
}

pub fn arg_bool(val: &Value, keys: &[&str], default: bool) -> bool {
    arg_opt_bool(val, keys).unwrap_or(default)
}

pub fn arg_u64(val: &Value, keys: &[&str]) -> Option<u64> {
    let find_in = |obj: &Map<String, Value>| -> Option<u64> {
        for k in keys {
            if let Some(v) = obj.get(*k) {
                if let Some(n) = v.as_u64() {
                    return Some(n);
                }
                if let Some(f) = v.as_f64() {
                    if f >= 0.0 && f.is_finite() {
                        return Some(f as u64);
                    }
                }
                if let Some(s) = v.as_str() {
                    if let Ok(n) = s.trim().parse::<u64>() {
                        return Some(n);
                    }
                }
            }
        }
        None
    };
    if let Some(obj) = val.as_object() {
        return find_in(obj).or_else(|| obj.get("input").and_then(Value::as_object).and_then(find_in));
    }
    None
}

pub fn arg_i64(val: &Value, keys: &[&str]) -> Option<i64> {
    let find_in = |obj: &Map<String, Value>| -> Option<i64> {
        for k in keys {
            if let Some(v) = obj.get(*k) {
                if let Some(n) = v.as_i64() {
                    return Some(n);
                }
                if let Some(f) = v.as_f64() {
                    if f.is_finite() {
                        return Some(f as i64);
                    }
                }
                if let Some(s) = v.as_str() {
                    if let Ok(n) = s.trim().parse::<i64>() {
                        return Some(n);
                    }
                }
            }
        }
        None
    };
    if let Some(obj) = val.as_object() {
        return find_in(obj).or_else(|| obj.get("input").and_then(Value::as_object).and_then(find_in));
    }
    None
}

pub fn arg_u32(val: &Value, keys: &[&str]) -> Option<u32> {
    arg_u64(val, keys).and_then(|n| u32::try_from(n).ok())
}

pub fn arg_u16(val: &Value, keys: &[&str]) -> Option<u16> {
    arg_u64(val, keys).and_then(|n| u16::try_from(n).ok())
}

pub fn arg_usize(val: &Value, keys: &[&str]) -> Option<usize> {
    arg_u64(val, keys).and_then(|n| usize::try_from(n).ok())
}

pub fn arg_vec_str(val: &Value, keys: &[&str]) -> Vec<String> {
    let find_in = |obj: &Map<String, Value>| -> Option<Vec<String>> {
        for k in keys {
            if let Some(arr) = obj.get(*k).and_then(Value::as_array) {
                return Some(
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                );
            }
        }
        None
    };
    if let Some(obj) = val.as_object() {
        if let Some(v) = find_in(obj) {
            return v;
        }
        if let Some(inner) = obj.get("input").and_then(Value::as_object) {
            if let Some(v) = find_in(inner) {
                return v;
            }
        }
    }
    Vec::new()
}

pub fn arg_value(val: &Value, keys: &[&str]) -> Option<Value> {
    if let Some(obj) = val.as_object() {
        for k in keys {
            if let Some(v) = obj.get(*k) {
                return Some(v.clone());
            }
        }
        if let Some(inner) = obj.get("input").and_then(Value::as_object) {
            for k in keys {
                if let Some(v) = inner.get(*k) {
                    return Some(v.clone());
                }
            }
        }
    }
    None
}

pub fn deserialize_input<T: DeserializeOwned>(val: &Value) -> NgcResult<T> {
    let candidate = if let Some(inner) = val.get("input") {
        if inner.is_object() {
            inner.clone()
        } else {
            val.clone()
        }
    } else {
        val.clone()
    };
    serde_json::from_value::<T>(normalize_prost_json(candidate)).map_err(|e| {
        NgcErrorInfo::new(
            NgcErrorCode::InvalidArgument,
            format!("Invalid input payload: {}", crate::redact::redact(&e.to_string())),
        )
    })
}

pub fn to_ngc_err(err: impl std::fmt::Display) -> NgcErrorInfo {
    let redacted = crate::redact::redact(&err.to_string());
    let lower = redacted.to_ascii_lowercase();
    let code = if lower.contains("invalid")
        || lower.contains("missing")
        || lower.contains("denied")
        || lower.contains("not allowed")
        || lower.contains("unknown")
    {
        NgcErrorCode::InvalidArgument
    } else if lower.contains("not found") || lower.contains("does not exist") {
        NgcErrorCode::NotFound
    } else {
        NgcErrorCode::Internal
    };
    NgcErrorInfo::new(code, redacted)
}

/// Wraps any serializable domain result into `{ "ok": true, "data": <json> }`.
pub fn payload_map<T: Serialize>(data: T) -> NgcResult<Map<String, Value>> {
    let val = serde_json::to_value(data).map_err(to_ngc_err)?;
    let mut map = Map::new();
    map.insert("ok".to_owned(), Value::Bool(true));
    map.insert("data".to_owned(), val);
    Ok(map)
}

/// Converts a single JSON object row into a [`BoxStream<QueryResponse>`].
pub fn query_one(row: Map<String, Value>) -> BoxStream<QueryResponse> {
    query_rows(vec![row])
}

/// Converts a list of JSON object rows into a [`BoxStream<QueryResponse>`].
pub fn query_rows(rows: Vec<Map<String, Value>>) -> BoxStream<QueryResponse> {
    let prost_rows = rows.iter().map(json_map_to_prost_struct).collect();
    Box::pin(fut_stream::iter(vec![
        Ok(QueryResponse {
            chunk: Some(query_response::Chunk::Rows(RowSetChunk {
                foreach_index: 0,
                rows: prost_rows,
                last_for_index: true,
                error: None,
            })),
        }),
        Ok(QueryResponse {
            chunk: Some(query_response::Chunk::Complete(Complete {
                upstream_calls: 1,
                ..Complete::default()
            })),
        }),
    ]))
}

pub fn mutate_applied(result_map: Map<String, Value>) -> MutateResponse {
    MutateResponse {
        result: Some(json_map_to_prost_struct(&result_map)),
        outcome: MutationOutcome::OutcomeApplied as i32,
        was_replayed: false,
        compensation_token: String::new(),
        error: None,
        dry_run_report: None,
    }
}

pub fn mutate_dry_run(branch: &str, op: &str, args: &Value) -> MutateResponse {
    let report = json!({
        "ok": true,
        "dryRun": true,
        "branch": branch,
        "operation": op,
        "arguments": args,
        "message": format!("Dry-run validated for {branch}.{op}; no host mutation executed"),
    });
    let report_map = report.as_object().cloned().unwrap_or_default();
    MutateResponse {
        result: None,
        outcome: MutationOutcome::OutcomeDryRun as i32,
        was_replayed: false,
        compensation_token: String::new(),
        error: None,
        dry_run_report: Some(json_map_to_prost_struct(&report_map)),
    }
}

/// Bounded in-process idempotency cache for branch `Connector::mutate` (`FED-010`, `NGC-030`).
#[derive(Debug, Default)]
pub struct MutationCache {
    entries: Mutex<VecDeque<(String, MutateResponse)>>,
}

impl MutationCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Executes `f`, or returns a cached dry-run / idempotent replay response when applicable.
    pub async fn run_idempotent<F, Fut>(
        &self,
        branch: &str,
        req: &MutateRequest,
        args: &Value,
        f: F,
    ) -> NgcResult<MutateResponse>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = NgcResult<Map<String, Value>>>,
    {
        let op_name = normalize_branch_op(branch, &req.operation);
        if req.dry_run {
            return Ok(mutate_dry_run(branch, op_name, args));
        }

        let idem_key = req
            .ctx
            .as_ref()
            .map(|c| c.idempotency_key.trim())
            .filter(|s| !s.is_empty())
            .map(|s| format!("{op_name}:{s}"));

        if let Some(ref key) = idem_key {
            if let Ok(guard) = self.entries.lock() {
                if let Some((_, cached)) = guard.iter().find(|(k, _)| k == key) {
                    let mut replay = cached.clone();
                    replay.was_replayed = true;
                    return Ok(replay);
                }
            }
        }

        let map = f().await?;
        let resp = mutate_applied(map);

        if let Some(key) = idem_key {
            if let Ok(mut guard) = self.entries.lock() {
                if guard.len() >= MAX_REPLAY_ENTRIES {
                    guard.pop_front();
                }
                guard.push_back((key, resp.clone()));
            }
        }

        Ok(resp)
    }
}

/// Resolve explicit `topics` argument from a GraphQL `Subscription` call, falling back to branch defaults.
pub fn resolve_topics(args: Option<&prost_types::Struct>, defaults: &[&str]) -> Vec<String> {
    let val = extract_raw_map(args);
    let requested = arg_vec_str(&val, &["topics", "topicList"]);
    if !requested.is_empty() {
        return requested
            .into_iter()
            .filter(|s| !s.trim().is_empty() && s.len() <= 64)
            .take(16)
            .collect();
    }
    if let Some(single) = arg_opt_str(&val, &["topic"]) {
        if !single.trim().is_empty() && single.len() <= 64 {
            return vec![single.trim().to_owned()];
        }
    }
    defaults.iter().map(|s| (*s).to_owned()).collect()
}

/// Bridges ColimaUI's internal broadcast pub/sub bus (`crate::sse`) to `Connector::subscribe`.
///
/// Convenience synchronous wrapper around [`subscribe_sse_topics_async`] for optional static initial payloads.
pub fn subscribe_sse_topics(
    topics: Vec<String>,
    cancel: CancellationToken,
    emit_initial: Option<(&'static str, Value)>,
) -> BoxStream<Event> {
    subscribe_sse_topics_async(
        topics,
        cancel,
        emit_initial.map(|v| std::future::ready(Some(v))),
    )
}

/// Bridges ColimaUI's internal broadcast pub/sub bus (`crate::sse`) to `Connector::subscribe`.
///
/// Registers [`SubscriptionGuard`] eagerly before awaiting optional initial state inside the
/// returned stream so `subscriber_count` increments immediately and drops promptly on cancel.
pub fn subscribe_sse_topics_async<F>(
    topics: Vec<String>,
    cancel: CancellationToken,
    init_fut: Option<F>,
) -> BoxStream<Event>
where
    F: std::future::Future<Output = Option<(&'static str, Value)>> + Send + 'static,
{
    let (rx, guard) = crate::sse::subscribe_topics(&topics);
    let mut bcast = BroadcastStream::new(rx);

    Box::pin(stream! {
        let _keep_alive_guard = guard;
        let mut seq: u64 = 0;

        if let Some(fut) = init_fut {
            let maybe_init = tokio::select! {
                _ = cancel.cancelled() => return,
                res = fut => res,
            };
            if let Some((topic, init_val)) = maybe_init {
                seq = seq.saturating_add(1);
                let mut m = Map::new();
                m.insert("topic".to_owned(), Value::String(topic.to_owned()));
                m.insert("data".to_owned(), init_val);
                let now = chrono::Utc::now();
                yield Ok(Event {
                    id: format!("ev-{}-{}", topic, seq),
                    at: Some(prost_types::Timestamp {
                        seconds: now.timestamp(),
                        nanos: now.timestamp_subsec_nanos() as i32,
                    }),
                    payload: Some(json_map_to_prost_struct(&m)),
                    resume_token: seq.to_string(),
                });
            }
        }

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    break;
                }
                maybe = bcast.next() => {
                    match maybe {
                        Some(Ok(msg)) => {
                            let matches_filter = topics.is_empty()
                                || topics.iter().any(|t| {
                                    t == &msg.event
                                        || t.strip_suffix(".*")
                                            .is_some_and(|prefix| msg.event.starts_with(prefix))
                                });
                            if !matches_filter {
                                continue;
                            }
                            seq = seq.saturating_add(1);
                            let parsed_data = serde_json::from_str::<Value>(&msg.data)
                                .unwrap_or_else(|_| Value::String(msg.data.clone()));
                            let mut m = Map::new();
                            m.insert("topic".to_owned(), Value::String(msg.event.clone()));
                            m.insert("data".to_owned(), parsed_data);
                            let now = chrono::Utc::now();
                            yield Ok(Event {
                                id: format!("ev-{seq}"),
                                at: Some(prost_types::Timestamp {
                                    seconds: now.timestamp(),
                                    nanos: now.timestamp_subsec_nanos() as i32,
                                }),
                                payload: Some(json_map_to_prost_struct(&m)),
                                resume_token: seq.to_string(),
                            });
                        }
                        Some(Err(_lagged)) => {
                            seq = seq.saturating_add(1);
                            let mut m = Map::new();
                            m.insert("topic".to_owned(), Value::String("stream-lagged".to_owned()));
                            m.insert("data".to_owned(), json!({ "lagged": true }));
                            let now = chrono::Utc::now();
                            yield Ok(Event {
                                id: format!("ev-lag-{seq}"),
                                at: Some(prost_types::Timestamp {
                                    seconds: now.timestamp(),
                                    nanos: now.timestamp_subsec_nanos() as i32,
                                }),
                                payload: Some(json_map_to_prost_struct(&m)),
                                resume_token: seq.to_string(),
                            });
                        }
                        None => break,
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn prost_num(v: f64) -> prost_types::Value {
        prost_types::Value {
            kind: Some(prost_types::value::Kind::NumberValue(v)),
        }
    }

    fn prost_str(s: &str) -> prost_types::Value {
        prost_types::Value {
            kind: Some(prost_types::value::Kind::StringValue(s.to_string())),
        }
    }

    #[test]
    fn normalize_prost_json_converts_integral_floats_and_preserves_fractionals() {
        let input = serde_json::json!({
            "cpus": 8.0,
            "memory": 24.0,
            "disk": 80.0,
            "offset": -42.0,
            "neg_zero": -0.0,
            "ratio": 12.5,
            "nested": {
                "list": [1.0, 2.5, -3.0],
                "label": "default"
            }
        });

        let out = normalize_prost_json(input);
        assert_eq!(out["cpus"].as_u64(), Some(8));
        assert_eq!(out["memory"].as_u64(), Some(24));
        assert_eq!(out["disk"].as_u64(), Some(80));
        assert_eq!(out["offset"].as_i64(), Some(-42));
        assert_eq!(out["neg_zero"].as_u64(), Some(0));
        assert_eq!(out["ratio"].as_f64(), Some(12.5));
        assert!(out["ratio"].as_u64().is_none());
        assert_eq!(out["nested"]["list"][0].as_u64(), Some(1));
        assert_eq!(out["nested"]["list"][1].as_f64(), Some(2.5));
        assert_eq!(out["nested"]["list"][2].as_i64(), Some(-3));
        assert_eq!(out["nested"]["label"].as_str(), Some("default"));
    }

    #[test]
    fn extract_raw_map_deserializes_start_config_from_prost_struct() {
        let mut fields = BTreeMap::new();
        fields.insert("profile".to_string(), prost_str("default"));
        fields.insert("cpus".to_string(), prost_num(8.0));
        fields.insert("memory".to_string(), prost_num(24.0));
        fields.insert("disk".to_string(), prost_num(80.0));
        let st = prost_types::Struct { fields };

        let normalized = extract_raw_map(Some(&st));
        let cfg: crate::commands::colima::StartConfig =
            serde_json::from_value(normalized).expect("StartConfig should deserialize cleanly");

        assert_eq!(cfg.profile, "default");
        assert_eq!(cfg.cpus, 8);
        assert_eq!(cfg.memory, 24);
        assert_eq!(cfg.disk, 80);
    }

    #[test]
    fn deserialize_input_supports_float_fields_from_integral_and_fractional_numbers() {
        #[derive(Debug, serde::Deserialize, PartialEq)]
        struct FloatSample {
            whole_as_float: f64,
            fractional: f64,
            count: u32,
        }

        let payload = serde_json::json!({
            "input": {
                "whole_as_float": 4.0,
                "fractional": 12.5,
                "count": 8.0
            }
        });

        let parsed: FloatSample =
            deserialize_input(&payload).expect("FloatSample should deserialize cleanly");
        assert_eq!(
            parsed,
            FloatSample {
                whole_as_float: 4.0,
                fractional: 12.5,
                count: 8,
            }
        );
    }
}
