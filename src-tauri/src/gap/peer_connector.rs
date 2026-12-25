//! Unified local NGC (`gap.ngc.v1.Connector`) facade for ColimaUI (`FED-020`, `FED-021`).
//!
//! Exposes all peer-callable `Query` and `Mutation` operations across ColimaUI's 8 core branches
//! as a single NGC subgraph connector served simultaneously over:
//! - **Model C (`unix://`)**: `~/.gap/run/colima-ui.sock` (`0700` dir, `0600` socket, OS `peer_cred()`)
//! - **Model B (`stdio://`)**: `cui ngc-stdio` (NDJSON-RPC 2.0 over `stdin`/`stdout`, logs on `stderr`)
//!
//! Every request runs through [`ColimaGapGateway::execute_as_peer`] as a `PrincipalKind::Service`
//! caller carrying the server-stamped [`TransportOrigin`] — never as `colima-desktop-human` — so
//! Cedar `INV-04`/`INV-05`, `desktop_local` bans, approval gates, and `REC-001` receipts apply identically.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gap_core::error::{NgcErrorCode, NgcErrorInfo};
use gap_core::transport_mode::TransportOrigin;
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_ngc_sdk::error::json_map_to_prost_struct;
use gap_proto::NGC_WIRE_VERSION;
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, ExplainResponse, HealthRequest, HealthResponse,
    MutateRequest, MutateResponse, MutationOutcome, OpKind, QueryRequest, QueryResponse,
    ServingStatus,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::branches::{
    BranchOpSpec, all_peer_callable_ops, build_describe_response, combined_peer_types_sdl,
    extract_raw_map, is_desktop_local_op, mutate_applied, normalize_branch_op, query_one,
};
use super::{ColimaGapGateway, GapErrorView, GapExecuteRequest};

/// Canonical NGC subgraph identifier advertised to Master Supergraphs.
pub const PEER_CONNECTOR_ID: &str = "colima-ui";

const PEER_NODE_CATEGORIES: &[&str] = &[
    "Container",
    "Image",
    "ColimaInstance",
    "Pod",
    "Vulnerability",
    "DomainRoute",
    "Article",
    "Sandbox",
];

const PEER_EDGE_PREDICATES: &[&str] = &[
    "RUNS_IMAGE",
    "RUNS",
    "SCHEDULED_ON",
    "HAS_CVE",
    "ROUTES_TO",
];

const PEER_SYNOPSIS: &str =
    "ColimaUI unified local container, VM, Kubernetes, security & networking NGC subgraph";

/// Unified NGC [`Connector`] wrapping [`ColimaGapGateway`] for `unix://` and `stdio://` peers.
#[derive(Clone)]
pub struct ColimaPeerConnector {
    gw: Arc<ColimaGapGateway>,
    origin: TransportOrigin,
    peer_subject: String,
    peer_uid: Option<u32>,
}

impl std::fmt::Debug for ColimaPeerConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ColimaPeerConnector")
            .field("origin", &self.origin)
            .field("peer_subject", &self.peer_subject)
            .field("peer_uid", &self.peer_uid)
            .finish_non_exhaustive()
    }
}

impl ColimaPeerConnector {
    /// Creates a connector forwarding peer requests into `gw` under `origin` and `peer_subject`.
    #[must_use]
    pub fn new(
        gw: Arc<ColimaGapGateway>,
        origin: TransportOrigin,
        peer_subject: impl Into<String>,
    ) -> Self {
        Self {
            gw,
            origin,
            peer_subject: peer_subject.into(),
            peer_uid: None,
        }
    }

    /// Sets an optional OS peer UID stamped onto the service principal (`OPS-056`).
    #[must_use]
    pub const fn with_peer_uid(mut self, uid: Option<u32>) -> Self {
        self.peer_uid = uid;
        self
    }
}

fn find_peer_op(op_name: &str) -> Option<BranchOpSpec> {
    all_peer_callable_ops()
        .into_iter()
        .find(|spec| spec.name == op_name)
}

fn extract_input_value(raw: Value) -> Value {
    if let Some(inner) = raw.as_object().and_then(|m| m.get("input")) {
        inner.clone()
    } else {
        raw
    }
}

fn map_graphql_errors(errors: &[GapErrorView]) -> NgcErrorInfo {
    let first = &errors[0];
    let code_upper = first.code.as_deref().unwrap_or("").to_ascii_uppercase();
    let msg_lower = first.message.to_ascii_lowercase();
    let ngc_code = if code_upper.contains("FORBIDDEN")
        || msg_lower.contains("forbidden")
        || msg_lower.contains("cedar")
        || msg_lower.contains("not allowed")
    {
        NgcErrorCode::PermissionDenied
    } else if code_upper.contains("APPROVAL")
        || msg_lower.contains("approval required")
        || msg_lower.contains("four-eyes")
    {
        NgcErrorCode::FailedPrecondition
    } else if code_upper.contains("VALIDATION") || msg_lower.contains("invalid") {
        NgcErrorCode::InvalidArgument
    } else {
        NgcErrorCode::Internal
    };
    let joined = errors
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    NgcErrorInfo::new(ngc_code, joined)
}

fn normalize_payload_map(val: Value) -> Map<String, Value> {
    match val {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("ok".to_owned(), Value::Bool(true));
            map.insert("data".to_owned(), other);
            map
        }
    }
}

impl Connector for ColimaPeerConnector {
    async fn describe(
        &self,
        req: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        let ops = all_peer_callable_ops();
        let types_sdl = combined_peer_types_sdl();
        Ok(build_describe_response(
            &req,
            PEER_CONNECTOR_ID,
            &types_sdl,
            &ops,
            PEER_NODE_CATEGORIES,
            PEER_EDGE_PREDICATES,
            PEER_SYNOPSIS,
        ))
    }

    async fn query(
        &self,
        req: QueryRequest,
        _scope: CallScope,
    ) -> NgcResult<BoxStream<QueryResponse>> {
        let op = normalize_branch_op(PEER_CONNECTOR_ID, &req.operation);
        if is_desktop_local_op(op) {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::PermissionDenied,
                format!("operation `{op}` is restricted to desktop_local callers (INV-05)"),
            ));
        }
        let Some(spec) = find_peer_op(op) else {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::InvalidArgument,
                format!("unknown peer-callable query operation `{op}`"),
            ));
        };
        if spec.kind != OpKind::Query {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::InvalidArgument,
                format!("operation `{op}` is not a Query; use Mutate"),
            ));
        }

        let input_val = extract_input_value(extract_raw_map(req.arguments.as_ref()));
        let mut vars = Map::new();
        vars.insert("input".to_owned(), input_val);
        let exec_req = GapExecuteRequest {
            query: format!("query($input: JSON) {{ {op}(input: $input) {{ ok data }} }}"),
            variables: vars,
            ..GapExecuteRequest::default()
        };

        let resp = self
            .gw
            .execute_as_peer(exec_req, self.origin, &self.peer_subject, self.peer_uid)
            .await;
        if !resp.errors.is_empty() {
            return Err(map_graphql_errors(&resp.errors));
        }

        let payload = resp
            .data
            .and_then(|d| d.get(op).cloned())
            .unwrap_or_else(|| json!({ "ok": true, "data": null }));
        Ok(query_one(normalize_payload_map(payload)))
    }

    async fn mutate(
        &self,
        req: MutateRequest,
        _scope: CallScope,
    ) -> NgcResult<MutateResponse> {
        let op = normalize_branch_op(PEER_CONNECTOR_ID, &req.operation);
        if is_desktop_local_op(op) {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::PermissionDenied,
                format!("operation `{op}` is restricted to desktop_local callers (INV-05)"),
            ));
        }
        let Some(spec) = find_peer_op(op) else {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::InvalidArgument,
                format!("unknown peer-callable mutation operation `{op}`"),
            ));
        };
        if spec.kind != OpKind::Mutation {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::InvalidArgument,
                format!("operation `{op}` is not a Mutation; use Query"),
            ));
        }

        let input_val = extract_input_value(extract_raw_map(req.arguments.as_ref()));
        let mut vars = Map::new();
        vars.insert("input".to_owned(), input_val);

        let approved_by = req
            .approval
            .as_ref()
            .map(|a| a.decided_by.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let approval_id = req
            .approval
            .as_ref()
            .map(|a| a.approval_id.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let idempotency_key = req
            .ctx
            .as_ref()
            .map(|c| c.idempotency_key.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let exec_req = GapExecuteRequest {
            query: format!("mutation($input: JSON) {{ {op}(input: $input) {{ ok data }} }}"),
            variables: vars,
            dry_run: req.dry_run,
            idempotency_key,
            approved_by,
            approval_id,
            ..GapExecuteRequest::default()
        };

        let resp = self
            .gw
            .execute_as_peer(exec_req, self.origin, &self.peer_subject, self.peer_uid)
            .await;
        if !resp.errors.is_empty() {
            return Err(map_graphql_errors(&resp.errors));
        }

        let payload = resp
            .data
            .and_then(|d| d.get(op).cloned())
            .unwrap_or_else(|| json!({ "ok": true, "data": null }));
        let result_map = normalize_payload_map(payload);
        if req.dry_run {
            Ok(MutateResponse {
                result: Some(json_map_to_prost_struct(&result_map)),
                outcome: MutationOutcome::OutcomeDryRun as i32,
                was_replayed: false,
                compensation_token: String::new(),
                error: None,
                dry_run_report: Some(json_map_to_prost_struct(&result_map)),
            })
        } else {
            Ok(mutate_applied(result_map))
        }
    }

    async fn health(&self, _req: HealthRequest, _scope: CallScope) -> NgcResult<HealthResponse> {
        let count = all_peer_callable_ops().len();
        let mut details = Map::new();
        details.insert("service".to_owned(), Value::String(PEER_CONNECTOR_ID.to_owned()));
        details.insert(
            "version".to_owned(),
            Value::String(env!("CARGO_PKG_VERSION").to_owned()),
        );
        details.insert("peerCallableOps".to_owned(), json!(count));
        Ok(HealthResponse {
            status: ServingStatus::Serving as i32,
            version: NGC_WIRE_VERSION.to_owned(),
            details: Some(json_map_to_prost_struct(&details)),
        })
    }

    async fn explain(&self, req: QueryRequest, _scope: CallScope) -> NgcResult<ExplainResponse> {
        let op = normalize_branch_op(PEER_CONNECTOR_ID, &req.operation);
        Ok(ExplainResponse {
            native_query: format!("gapql:{PEER_CONNECTOR_ID}.{op}"),
            ..ExplainResponse::default()
        })
    }
}

/// Resolves `~/.gap/run/colima-ui.sock` per `FED-020`, falling back to `<app_data_dir>/gap/colima-ui.sock`.
#[must_use]
pub fn default_ngc_uds_socket_path() -> PathBuf {
    gap_ngc_peer::default_app_socket_path(PEER_CONNECTOR_ID)
        .unwrap_or_else(|_| crate::path_util::app_data_dir().join("gap").join("colima-ui.sock"))
}

/// Finds the installed `cui` binary path for serverless `stdio://` Master Supergraph configs.
#[must_use]
pub fn resolve_cui_binary_path() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if exe
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "cui" || n == "cui.exe")
            && exe.is_file()
        {
            return Some(exe);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let cargo_bin = Path::new(&home).join(".cargo").join("bin").join("cui");
        if cargo_bin.is_file() {
            return Some(cargo_bin);
        }
    }
    let usr_local = PathBuf::from("/usr/local/bin/cui");
    if usr_local.is_file() {
        return Some(usr_local);
    }
    let opt_hb = PathBuf::from("/opt/homebrew/bin/cui");
    if opt_hb.is_file() {
        return Some(opt_hb);
    }
    None
}

/// Computes lowercase hex SHA-256 of an on-disk binary for `FED-021` `gap.toml` pinning.
#[must_use]
pub fn compute_file_sha256_hex(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Some(hex)
}

/// Generates ready-to-paste `[[branches]]` TOML blocks for a Master Supergraph (`gap.toml`).
#[must_use]
pub fn build_master_gap_toml_snippets(
    uds_path: &Path,
    cui_path: Option<&Path>,
    cui_sha256: Option<&str>,
) -> (String, String) {
    let uds_ep = format!("unix://{}", uds_path.display());
    let unix_toml = format!(
        "[[branches]]\n\
         id = \"colima_ui\"\n\
         protocol = \"peer\"\n\
         trust = \"T2\" # promote to T1 after verification\n\
         [branches.peer]\n\
         transport = \"unix\"\n\
         endpoint = \"{uds_ep}\"\n"
    );

    let bin_display = cui_path.map_or_else(
        || "/Users/<you>/.cargo/bin/cui".to_owned(),
        |p| p.display().to_string(),
    );
    let sha_display = cui_sha256.unwrap_or("<run shasum -a 256 ~/.cargo/bin/cui>");
    let stdio_toml = format!(
        "[[branches]]\n\
         id = \"colima_ui\"\n\
         protocol = \"peer\"\n\
         trust = \"T2\" # promote to T1 after verification\n\
         [branches.peer]\n\
         transport = \"stdio\"\n\
         endpoint = \"stdio://{bin_display}\"\n\
         args = [\"ngc-stdio\"]\n\
         sha256 = \"{sha_display}\"\n\
         idle_ttl_ms = 60000\n"
    );

    (unix_toml, stdio_toml)
}

#[cfg(test)]
mod tests {
    use super::super::branches::OpScope;
    use super::*;

    #[test]
    fn peer_describe_excludes_desktop_local_and_subscriptions() {
        let ops = all_peer_callable_ops();
        assert!(!ops.is_empty(), "expected peer-callable operations");
        assert!(
            !ops.iter().any(|o| o.scope == OpScope::DesktopLocal),
            "desktop_local ops must never be exposed in peer Describe"
        );
        assert!(
            !ops.iter().any(|o| o.kind == OpKind::Subscription),
            "subscriptions must be excluded from unary peer Describe"
        );
        assert!(is_desktop_local_op("uiNavigate"));
        assert!(!is_desktop_local_op("containers"));
    }

    #[test]
    fn master_gap_toml_snippets_include_unix_and_stdio_fields() {
        let (unix_toml, stdio_toml) = build_master_gap_toml_snippets(
            Path::new("/Users/demo/.gap/run/colima-ui.sock"),
            Some(Path::new("/Users/demo/.cargo/bin/cui")),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"),
        );
        assert!(unix_toml.contains("transport = \"unix\""));
        assert!(unix_toml.contains("unix:///Users/demo/.gap/run/colima-ui.sock"));
        assert!(stdio_toml.contains("transport = \"stdio\""));
        assert!(stdio_toml.contains("stdio:///Users/demo/.cargo/bin/cui"));
        assert!(stdio_toml.contains("args = [\"ngc-stdio\"]"));
        assert!(stdio_toml.contains("idle_ttl_ms = 60000"));
    }

    #[test]
    fn combined_sdl_contains_all_eight_payload_types() {
        let sdl = combined_peer_types_sdl();
        for name in [
            "type SystemPayload",
            "type ColimaPayload",
            "type DockerPayload",
            "type K8sPayload",
            "type SecurityPayload",
            "type NetPayload",
            "type KbPayload",
            "type SandboxPayload",
        ] {
            assert!(sdl.contains(name), "missing {name} in combined peer SDL");
        }
    }
}
