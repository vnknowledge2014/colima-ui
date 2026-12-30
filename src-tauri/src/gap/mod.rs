//! ColimaUI Native GraphProtocol (`GAP v2.2.0` / `M23`) Supergraph Gateway.
//!
//! Powered directly by `gap_server::EmbeddedGatewayBuilder` with 8 core in-process NGC branches
//! (`system`, `colima`, `docker`, `k8s`, `security`, `net`, `kb`, `sandbox`), opt-in hot-mounted
//! `M19` Computer-Use branches (`browser`, `computer`), `M21` Adaptive Hardware-Symbiotic Engine
//! (`HardwareProfile`, Aho-Corasick + SWAR `Redactor`, Cedar bitset evaluator, Bloom semi-join &
//! SQLite `RotatingNegativeShield`), LMAX Disruptor rings, `[exec.micro_batch]`
//! coalescing, Diamond Non-Blocking Audit Sequencer, Cedar-isolated `OperationCache`, pre-parse
//! `ResponseCache`, multi-mode transport switching (`local_ipc` UDS with `GAPB` v1 + NDJSON,
//! `offline_lan` PQC `lan+pqc://`, HTTP loopback), warm BLAKE3 `SnapshotCache`, Dual-Mode A2A
//! text agent, System-1 Router v2 (`Query.gap.decide`), Cedar four-eyes authorization, and hybrid
//! Ed25519 + ML-DSA-65 W3C VC v2.0 execution receipts.

pub mod a2a_agent;
pub mod branches;
pub mod decision;
pub mod peer_connector;
pub mod receipts;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use gap_core::clock::Timestamp;
use gap_core::config::{
    BranchAuthSpec, BrowserBranchSpec, ComputerBranchSpec, ComputerDriverKind, CuaIsolationMode,
    DEFAULT_CUA_DENIED_APPS, DEFAULT_CUA_MAX_ACTIONS_PER_SESSION,
    DEFAULT_CUA_MAX_SCREENSHOT_BYTES, DEFAULT_CUA_SESSION_TIMEOUT_MS, GapConfig,
    MAX_CUA_MAX_ACTIONS_PER_SESSION, MAX_CUA_MAX_SCREENSHOT_BYTES, MAX_CUA_SESSION_TIMEOUT_MS,
    MIN_CUA_SESSION_TIMEOUT_MS, PeerTransportKind, Profile, has_forbidden_cua_scheme,
};
use gap_core::context::{
    Budget, Principal, PrincipalKind, RequestContext, TraceCtx,
};
use gap_core::decision::{DecideBatchRequest, DecisionBatchView, DecisionEvaluationService};
use gap_core::ids::{IdempotencyKey, TenantId};
use gap_core::snapshot::{OpKind, TrustTier};
use gap_core::traits::{GraphqlEngine, GraphqlRequest, GraphqlResponse};
use gap_core::transport_mode::{
    EndpointUri, LocalIpcModeConfig, OfflineLanModeConfig, TransportModesConfig, TransportOrigin,
};
use gap_ngc_browser::{BrowserConnector, BrowserPolicy, CdpBrowserDriver};
use gap_ngc_computer::{ComputerConnector, ComputerConnectorConfig};
use gap_ngc_peer::config::PeerConnectorConfig;
use gap_ngc_peer::connector::PeerConnector;
use gap_ngc_peer::{StdioPeerConfig, StdioPeerTransport, UdsPeerConfig, UdsPeerTransport};
use gap_ngc_sdk::core::{ServerConfig as SdkServerConfig, ServerCore};
use gap_ngc_sdk::uds::CancellationToken;
use gap_sec::audit::{ReceiptDecision, TaintSummary};
use gap_sec::authn::crypto::hash::{blake3_hash, hex_encode};
use gap_sec::authz::DEFAULT_CEDAR_SCHEMA;
use gap_sec::pairing::{HybridPeerPublicKey, PairedPeerRecord};
use gap_sec::vault::Redactor;
use gap_server::{
    EmbeddedGateway, EmbeddedGatewayBuilder, LanPqcServerMaterial, TransportModesStatusSnapshot,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::OnceCell;

use self::a2a_agent::{ColimaAiA2aTextHandler, ColimaFleetRuntimeProvider};
use self::branches::colima::ColimaConnector;
use self::branches::docker::DockerConnector;
use self::branches::k8s::K8sConnector;
use self::branches::kb::KbConnector;
use self::branches::net::NetConnector;
use self::branches::sandbox::SandboxConnector;
use self::branches::security::SecurityConnector;
use self::branches::system::SystemConnector;
use self::decision::{
    DEFAULT_GEMINI_DECISIONS_ENDPOINT, DEFAULT_OLLAMA_ENDPOINT, HotSwappableDecisionService,
    OllamaDecisionModelInfo, SUPPORTED_ROUTER_PROVIDERS, build_decision_slot_with_discovered,
    discover_ollama_decision_models_async,
};
use self::receipts::{GapReceiptStore, ReceiptSignInput};

const GATEWAY_DEADLINE_SECS: u64 = 300;
const GATEWAY_BUDGET_UNITS: u32 = 50_000;
const DESKTOP_HUMAN_ID: &str = "colima-desktop-human";

/// Canonical v2.2.0 HTTP/SSE/protocol endpoints advertised by [`GapStatusSummary`].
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

/// Live status of the opt-in `M19` Browser (`gap-ngc-browser`) CUA branch.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapBrowserCuaStatus {
    pub enabled: bool,
    pub trust_tier: String,
    pub kill_switch_tripped: bool,
    pub cdp_endpoint: Option<String>,
    pub allowed_hosts: Vec<String>,
    pub webmcp_enabled: bool,
    pub allow_screenshots: bool,
    pub allow_set_of_mark: bool,
    pub max_actions_per_session: u32,
    pub session_timeout_ms: u32,
}

/// Live status of the opt-in `M19` Computer (`gap-ngc-computer`) CUA branch.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapComputerCuaStatus {
    pub enabled: bool,
    pub trust_tier: String,
    pub isolation: String,
    pub driver: String,
    pub kill_switch_tripped: bool,
    pub allowed_apps: Vec<String>,
    pub denied_apps_count: usize,
    pub allow_screenshots: bool,
    pub allow_set_of_mark: bool,
    pub max_actions_per_session: u32,
    pub session_timeout_ms: u32,
}

/// Combined `M19` Computer-Use governance summary (`CUA-001`..`CUA-016`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapCuaStatusSummary {
    pub browser: GapBrowserCuaStatus,
    pub computer: GapComputerCuaStatus,
    pub response_cache_excludes_cua: bool,
    pub execution_tier_priority: bool,
}

/// System-1 Router v2 (`[router]`, `M18`) persisted configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapRouterSettings {
    #[serde(default = "default_router_provider")]
    pub provider: String,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default = "default_router_pqc_tls")]
    pub pqc_tls_mode: String,
    #[serde(default = "default_router_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub min_confidence: Option<f64>,
    #[serde(default)]
    pub max_len: Option<usize>,
}

fn default_router_provider() -> String {
    "auto".to_owned()
}

fn default_router_pqc_tls() -> String {
    "hybrid_preferred".to_owned()
}

const fn default_router_timeout_ms() -> u64 {
    1500
}

impl Default for GapRouterSettings {
    fn default() -> Self {
        Self {
            provider: default_router_provider(),
            endpoint: None,
            model: None,
            api_key_env: None,
            pqc_tls_mode: default_router_pqc_tls(),
            timeout_ms: default_router_timeout_ms(),
            min_confidence: None,
            max_len: None,
        }
    }
}

/// System-1 Router v2 live summary exposed in `gapStatus` and `gapRouterConfig`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapRouterStatusSummary {
    pub provider: String,
    pub endpoint: Option<String>,
    pub model: Option<String>,
    pub api_key_env: Option<String>,
    pub pqc_tls_mode: String,
    pub timeout_ms: u64,
    pub min_confidence: Option<f64>,
    pub max_len: Option<usize>,
    pub active_backend: String,
    pub using_native_s1: bool,
    pub degraded_warning: Option<String>,
    pub supported_providers: Vec<String>,
    pub ollama_decision_models: Vec<OllamaDecisionModelInfo>,
    pub offload_capabilities: Value,
}

/// Input payload for configuring and hot-mounting the `browser` CUA branch (`M19`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigureBrowserCuaInput {
    pub enabled: bool,
    #[serde(default)]
    pub cdp_endpoint: Option<String>,
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    #[serde(default = "default_true")]
    pub webmcp_enabled: bool,
    #[serde(default)]
    pub allow_screenshots: bool,
    #[serde(default)]
    pub allow_set_of_mark: bool,
    #[serde(default)]
    pub max_actions_per_session: Option<u32>,
    #[serde(default)]
    pub session_timeout_ms: Option<u32>,
    #[serde(default)]
    pub max_screenshot_bytes: Option<u32>,
}

/// Input payload for configuring and hot-mounting the `computer` CUA branch (`M19`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigureComputerCuaInput {
    pub enabled: bool,
    #[serde(default)]
    pub isolation: Option<String>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub allow_local_desktop: bool,
    #[serde(default)]
    pub allowed_apps: Vec<String>,
    #[serde(default)]
    pub allow_screenshots: bool,
    #[serde(default)]
    pub allow_set_of_mark: bool,
    #[serde(default)]
    pub max_actions_per_session: Option<u32>,
    #[serde(default)]
    pub session_timeout_ms: Option<u32>,
    #[serde(default)]
    pub max_screenshot_bytes: Option<u32>,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Default)]
struct CuaRuntimeState {
    browser_spec: Option<BrowserBranchSpec>,
    browser_kill_switch: Option<gap_ngc_browser::KillSwitch>,
    computer_spec: Option<ComputerBranchSpec>,
    computer_kill_switch: Option<gap_ngc_computer::KillSwitch>,
}

/// Live `M21` Adaptive Hardware-Symbiotic Engine telemetry (`spec/20-adaptive-engine.md`, `OPT-006`..`OPT-014`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapAdaptiveEngineSummary {
    pub simd_tier: String,
    pub logical_cores: usize,
    pub cache_line_bytes: usize,
    pub recommended_hot_shards: usize,
    pub recommended_bg_threads: usize,
    pub bloom_semi_join: bool,
    pub idempotency_shield: bool,
    pub quantized_vector_mode: String,
    pub redactor_automaton: bool,
    pub cedar_bitset_eval: bool,
    pub slot_pool_ring: bool,
}

/// Unified local subgraph status (`~/.gap/run/colima-ui.sock`, `cui ngc-stdio`, pure child mode & `gap.toml` snippets).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GapSubgraphSummary {
    pub ngc_uds_enabled: bool,
    pub ngc_uds_bound: bool,
    pub ngc_uds_socket: String,
    pub ngc_uds_error: Option<String>,
    pub http_server_enabled: bool,
    pub http_server_running: bool,
    pub pure_child_mode: bool,
    pub peer_callable_ops: usize,
    pub cui_binary_path: Option<String>,
    pub cui_sha256: Option<String>,
    pub unix_gap_toml: String,
    pub stdio_gap_toml: String,
}

/// Input payload for mounting an external local `unix://` or `stdio://` NGC peer branch (`FED-020`, `FED-021`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachLocalPeerInput {
    pub branch_id: String,
    pub transport: String,
    pub endpoint: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub trust_tier: Option<String>,
    #[serde(default)]
    pub idle_ttl_ms: Option<u64>,
}

#[derive(Debug, Clone, Default)]
struct NgcUdsSnapshot {
    enabled: bool,
    bound: bool,
    socket_path: String,
    error: Option<String>,
}

#[derive(Debug, Default)]
struct NgcUdsRuntime {
    cancel: Option<CancellationToken>,
    handle: Option<tokio::task::JoinHandle<()>>,
    socket_path: Option<PathBuf>,
}

const CORE_BRANCH_IDS: &[&str] = &[
    "system", "colima", "docker", "k8s", "security", "net", "kb", "sandbox",
];

static HEADLESS_STDIO_MODE: AtomicBool = AtomicBool::new(false);

/// Enables headless stdio mode (`cui ngc-stdio` / `cui mcp`) so Desktop sockets are never bound or unlinked.
pub fn set_headless_stdio_mode(enabled: bool) {
    HEADLESS_STDIO_MODE.store(enabled, Ordering::Release);
}

/// Returns `true` when running inside a serverless stdio command (`cui ngc-stdio` / `cui mcp`).
pub fn is_headless_stdio_mode() -> bool {
    HEADLESS_STDIO_MODE.load(Ordering::Acquire)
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
    pub snapshot_cache_hit: bool,
    pub response_cache_enabled: bool,
    pub operation_cache_enabled: bool,
    pub pre_parse_response_cache: bool,
    pub micro_batch_enabled: bool,
    pub ipc_framing: String,
    pub ipc_socket_path: Option<String>,
    pub transport_modes: TransportModesStatusSnapshot,
    #[serde(default)]
    pub adaptive_engine: GapAdaptiveEngineSummary,
    #[serde(default)]
    pub subgraph: GapSubgraphSummary,
    pub cua: GapCuaStatusSummary,
    pub router: GapRouterStatusSummary,
    #[serde(default)]
    pub a2a_profile: String,
    #[serde(default)]
    pub a2a_fleet_introspection: bool,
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

/// ColimaUI's embedded `GraphProtocol v2.2.0` supergraph runtime.
pub struct ColimaGapGateway {
    gateway: EmbeddedGateway,
    pub receipts: Arc<GapReceiptStore>,
    base_dir: PathBuf,
    peer_inbound: bool,
    response_cache_enabled: bool,
    a2a_enterprise_fleet: bool,
    tenant: TenantId,
    policy_version_hex: String,
    cua_state: Arc<RwLock<CuaRuntimeState>>,
    router_config: Arc<RwLock<GapRouterSettings>>,
    discovered_ollama_s1: Arc<RwLock<Vec<OllamaDecisionModelInfo>>>,
    decision_router: Arc<HotSwappableDecisionService>,
    ngc_uds_runtime: Arc<tokio::sync::Mutex<NgcUdsRuntime>>,
    ngc_uds_snapshot: Arc<RwLock<NgcUdsSnapshot>>,
    ngc_uds_cancel: Arc<std::sync::Mutex<Option<CancellationToken>>>,
    http_server_enabled: Arc<AtomicBool>,
    self_ref: GatewayRef,
    persist_settings: AtomicBool,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct GatewayRef(Arc<OnceLock<Weak<ColimaGapGateway>>>);

impl GatewayRef {
    pub(crate) fn new() -> Self {
        Self(Arc::new(OnceLock::new()))
    }

    pub(crate) fn bind(&self, gw: &Arc<ColimaGapGateway>) {
        let _ = self.0.set(Arc::downgrade(gw));
    }

    pub(crate) fn try_resolve(&self) -> Option<Arc<ColimaGapGateway>> {
        if let Some(arc) = self.0.get().and_then(Weak::upgrade) {
            return Some(arc);
        }
        try_active_gateway()
    }

    pub(crate) async fn resolve_async(&self) -> Result<Arc<ColimaGapGateway>, String> {
        if let Some(arc) = self.0.get().and_then(Weak::upgrade) {
            return Ok(arc);
        }
        active_gateway().await
    }
}

impl Drop for ColimaGapGateway {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.ngc_uds_cancel.lock() {
            if let Some(tok) = guard.take() {
                tok.cancel();
            }
        }
    }
}

impl std::fmt::Debug for ColimaGapGateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ColimaGapGateway")
            .field("base_dir", &self.base_dir)
            .field("peer_inbound", &self.peer_inbound)
            .field("response_cache_enabled", &self.response_cache_enabled)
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
        && !(context.approved && context.approverIsDifferent)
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

@id("forbid-service-peer-desktop-local-ops")
forbid (
    principal,
    action in [Action::"Discover", Action::"Execute", Action::"Mutate"],
    resource
) when {
    principal.kind == "service"
        && resource has id
        && [
            "system.uiNavigate",
            "system.cliInstall",
            "system.gapSetPeerInbound",
            "system.gapSetTransportModes",
            "system.gapLanPromotePeer",
            "system.gapLanRevokePeer",
            "system.gapConfigureBrowserCua",
            "system.gapConfigureComputerCua",
            "system.gapUnregisterBranch"
        ].contains(resource.id)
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

fn colima_cedar_schema() -> String {
    DEFAULT_CEDAR_SCHEMA.replacen(
        "scopes: Set<String>",
        "scopes: Set<String>,\n    transport_origin?: String,\n    transport_uid?: Long,\n    transport_fingerprint?: String",
        1,
    )
}

fn now_timestamp() -> Timestamp {
    Timestamp::try_from(std::time::SystemTime::now()).unwrap_or(Timestamp::UNIX_EPOCH)
}

fn paired_peer_to_json(rec: &PairedPeerRecord) -> Value {
    json!({
        "peerId": rec.peer_id,
        "endpoint": rec.endpoint.as_str(),
        "pinnedIp": rec.pinned_ip.map(|ip| ip.to_string()),
        "publicKey": rec.public_key.to_base64url(),
        "fingerprint": rec.fingerprint.to_prefixed_string(),
        "trustTier": match rec.trust_tier {
            TrustTier::T0 => "T0",
            TrustTier::T1 => "T1",
            TrustTier::T2 => "T2",
        },
        "status": rec.status,
        "pairedAt": rec.paired_at.to_string(),
        "promotedAt": rec.promoted_at.map(|t| t.to_string()),
        "lastVerifiedAt": rec.last_verified_at.map(|t| t.to_string()),
        "driftDetectedAt": rec.drift_detected_at.map(|t| t.to_string()),
    })
}

fn normalize_cua_app(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let base = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed.as_str());
    base.strip_suffix(".app").unwrap_or(base).to_owned()
}

fn validate_env_var_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 64 {
        return Err("apiKeyEnv must be a valid uppercase env var name (1..=64 chars)".to_owned());
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err("apiKeyEnv must not be empty".to_owned());
    };
    if !first.is_ascii_uppercase()
        || !chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(
            "apiKeyEnv must match ^[A-Z][A-Z0-9_]{0,63}$ (never paste raw API keys, INV-15)"
                .to_owned(),
        );
    }
    Ok(name.to_owned())
}

fn validate_router_settings(input: &GapRouterSettings) -> Result<GapRouterSettings, String> {
    let provider = input.provider.trim().to_ascii_lowercase();
    if !SUPPORTED_ROUTER_PROVIDERS.contains(&provider.as_str()) {
        return Err(format!(
            "unsupported router provider `{provider}` (expected one of: {})",
            SUPPORTED_ROUTER_PROVIDERS.join(", ")
        ));
    }
    let pqc_tls_mode = input.pqc_tls_mode.trim().to_ascii_lowercase();
    if !matches!(
        pqc_tls_mode.as_str(),
        "hybrid_preferred" | "hybrid_strict" | "classical_only"
    ) {
        return Err(format!(
            "unsupported router pqcTlsMode `{pqc_tls_mode}` (expected hybrid_preferred, hybrid_strict, or classical_only)"
        ));
    }
    let endpoint = input
        .endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let lower = s.to_ascii_lowercase();
            if !(lower.starts_with("http://") || lower.starts_with("https://")) {
                return Err(format!(
                    "router endpoint must start with http:// or https://, got `{s}`"
                ));
            }
            if has_forbidden_cua_scheme(s) || s.chars().any(char::is_whitespace) {
                return Err(format!("invalid router endpoint URL `{s}`"));
            }
            Ok(s.to_owned())
        })
        .transpose()?;
    let model = input
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let api_key_env = input
        .api_key_env
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_env_var_name)
        .transpose()?;
    let timeout_ms = input.timeout_ms.clamp(50, 30_000);
    if let Some(conf) = input.min_confidence {
        if !(0.0..=1.0).contains(&conf) || !conf.is_finite() {
            return Err("router minConfidence must be finite within 0.0..=1.0".to_owned());
        }
    }
    let max_len = input.max_len.map(|n| n.clamp(64, 131_072));
    Ok(GapRouterSettings {
        provider,
        endpoint,
        model,
        api_key_env,
        pqc_tls_mode,
        timeout_ms,
        min_confidence: input.min_confidence,
        max_len,
    })
}

fn validate_cdp_endpoint(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("browser cdpEndpoint must not be empty".to_owned());
    }
    if has_forbidden_cua_scheme(trimmed) {
        return Err(format!("forbidden URL scheme in cdpEndpoint `{trimmed}` (CUA-003)"));
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("ws://")
        .or_else(|| lower.strip_prefix("wss://"))
        .or_else(|| lower.strip_prefix("http://"))
        .or_else(|| lower.strip_prefix("https://"))
        .ok_or_else(|| {
            "browser cdpEndpoint must use ws://, wss://, http://, or https://".to_owned()
        })?;
    if rest.is_empty() || rest.starts_with('/') || trimmed.chars().any(char::is_whitespace) {
        return Err(format!("malformed browser cdpEndpoint `{trimmed}`"));
    }
    let authority = rest.split('/').next().unwrap_or(rest);
    if authority.contains('@') {
        return Err("browser cdpEndpoint must not embed userinfo credentials (INV-15)".to_owned());
    }
    Ok(trimmed.to_owned())
}

fn parse_cua_isolation(raw: Option<&str>) -> Result<CuaIsolationMode, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("sandboxed") => Ok(CuaIsolationMode::Sandboxed),
        Some("local_desktop") => Ok(CuaIsolationMode::LocalDesktop),
        Some(other) => Err(format!(
            "unsupported isolation mode `{other}` (expected sandboxed or local_desktop)"
        )),
    }
}

fn parse_computer_driver(raw: Option<&str>) -> Result<ComputerDriverKind, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("sandboxed") => Ok(ComputerDriverKind::Sandboxed),
        Some("mac_os_ax") | Some("macos_ax") => Ok(ComputerDriverKind::MacOsAx),
        Some("linux_at_spi") => Ok(ComputerDriverKind::LinuxAtSpi),
        Some("windows_uia") => Ok(ComputerDriverKind::WindowsUia),
        Some(other) => Err(format!(
            "unsupported computer driver `{other}` (expected sandboxed, mac_os_ax, linux_at_spi, or windows_uia)"
        )),
    }
}

fn isolation_str(mode: CuaIsolationMode) -> &'static str {
    match mode {
        CuaIsolationMode::Sandboxed => "sandboxed",
        CuaIsolationMode::LocalDesktop => "local_desktop",
    }
}

fn driver_str(driver: ComputerDriverKind) -> &'static str {
    match driver {
        ComputerDriverKind::Sandboxed => "sandboxed",
        ComputerDriverKind::MacOsAx => "mac_os_ax",
        ComputerDriverKind::LinuxAtSpi => "linux_at_spi",
        ComputerDriverKind::WindowsUia => "windows_uia",
    }
}

fn toml_escape_string(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('"', "\\\"")
}

fn build_gap_toml(
    api_tokens: &[(&str, &str)],
    response_cache_enabled: bool,
    router: &GapRouterSettings,
    a2a_enterprise_fleet: bool,
) -> String {
    let a2a_block = if a2a_enterprise_fleet {
        r#"
[a2a]
runtime_profile = "enterprise"

[a2a.fleet_introspection]
enabled = true
require_mtls_or_ipc = true
max_trust_tier = "T1"
"#
    } else {
        r#"
[a2a]
runtime_profile = "lite"
"#
    };
    let cache_block = if response_cache_enabled {
        r#"
[gateway.response_cache]
enabled = true
max_entries = 2048
ttl_secs = 15
max_entry_bytes = 262144
"#
    } else {
        ""
    };

    let router_block = if matches!(router.provider.as_str(), "local" | "auto" | "ollama") {
        String::new()
    } else if router.provider == "laya_candle" {
        let mut s = format!(
            "\n[router]\nprovider = \"laya_candle\"\ntimeout_ms = {}\npqc_tls_mode = \"{}\"\n",
            router.timeout_ms,
            toml_escape_string(&router.pqc_tls_mode),
        );
        if let Some(ref model) = router.model {
            s.push_str(&format!("model = \"{}\"\n", toml_escape_string(model)));
        }
        s
    } else {
        let effective_ep = router.endpoint.clone().or_else(|| {
            matches!(
                router.provider.as_str(),
                "gemini_decision_1" | "gemini_decisions"
            )
            .then(|| DEFAULT_GEMINI_DECISIONS_ENDPOINT.to_owned())
        });
        if let Some(ep) = effective_ep {
            let mut s = format!(
                "\n[router]\nprovider = \"{}\"\ntimeout_ms = {}\npqc_tls_mode = \"{}\"\nendpoint = \"{}\"\n",
                toml_escape_string(&router.provider),
                router.timeout_ms,
                toml_escape_string(&router.pqc_tls_mode),
                toml_escape_string(&ep),
            );
            if let Some(ref model) = router.model {
                s.push_str(&format!("model = \"{}\"\n", toml_escape_string(model)));
            }
            if let Some(ref env_name) = router.api_key_env {
                s.push_str(&format!(
                    "api_key_secret = \"env://{}\"\n",
                    toml_escape_string(env_name)
                ));
            }
            if let Some(conf) = router.min_confidence {
                s.push_str(&format!("min_confidence = {conf}\n"));
            }
            if let Some(max_len) = router.max_len {
                s.push_str(&format!("max_len = {max_len}\n"));
            }
            s
        } else {
            String::new()
        }
    };

    let mut toml = format!(
        r#"
profile = "dev"

[auth]
allow_anonymous = false

[gateway]
graphql_field_suggestions = false
{cache_block}
[gateway.fast_path]
operation_cache_enabled = true
operation_cache_max_entries = 4096
pre_parse_response_cache = true

[exec.micro_batch]
enabled = true
window_us = 250
max_batch = 64
ring_capacity = 1024
wait_strategy = "adaptive"

[server.runtime]
topology = "work_stealing"
wait_strategy = "adaptive"
tcp_nodelay = true
{a2a_block}{router_block}
[security]
policy_dir = "policies"
four_eyes_approval = true

[limits]
request_deadline_ms = 300000
max_response_body_bytes = 16777216

[audit]
issuer = "urn:colima-ui:gap"
"#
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

    fs::write(policies_dir.join("schema.cedarschema"), colima_cedar_schema())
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
        Self::build_with_options_and_cache(
            base_dir,
            api_tokens,
            peer_inbound,
            false,
            a2a_base_url,
        )
        .await
    }

    /// Builds a full native `EmbeddedGateway` with explicit `ResponseCache` and LMAX fast-path configuration (`GAP v2.2.0`).
    pub async fn build_with_options_and_cache(
        base_dir: &Path,
        api_tokens: &[(&str, &str)],
        peer_inbound: bool,
        response_cache_enabled: bool,
        a2a_base_url: Option<&str>,
    ) -> Result<Self, String> {
        Self::build_with_full_options(
            base_dir,
            api_tokens,
            peer_inbound,
            response_cache_enabled,
            a2a_base_url,
            GapRouterSettings::default(),
        )
        .await
    }

    /// Builds a full native `EmbeddedGateway` with `ResponseCache`, `[exec.micro_batch]`, and System-1 Router v2 (`GAP v2.2.0`).
    pub async fn build_with_full_options(
        base_dir: &Path,
        api_tokens: &[(&str, &str)],
        peer_inbound: bool,
        response_cache_enabled: bool,
        a2a_base_url: Option<&str>,
        router_config: GapRouterSettings,
    ) -> Result<Self, String> {
        Self::build_with_all_options(
            base_dir,
            api_tokens,
            peer_inbound,
            response_cache_enabled,
            a2a_base_url,
            router_config,
            false,
        )
        .await
    }

    /// Builds a full native `EmbeddedGateway` with optional `enterprise` A2A fleet introspection (`ADR-060`).
    pub async fn build_with_all_options(
        base_dir: &Path,
        api_tokens: &[(&str, &str)],
        peer_inbound: bool,
        response_cache_enabled: bool,
        a2a_base_url: Option<&str>,
        router_config: GapRouterSettings,
        a2a_enterprise_fleet: bool,
    ) -> Result<Self, String> {
        let validated_router = validate_router_settings(&router_config)?;
        fs::create_dir_all(base_dir)
            .map_err(|e| format!("failed to prepare GAP base dir {}: {e}", base_dir.display()))?;
        write_policy_files(base_dir)?;

        let receipts = Arc::new(GapReceiptStore::new_in_dir(base_dir)?);
        let toml = build_gap_toml(
            api_tokens,
            response_cache_enabled,
            &validated_router,
            a2a_enterprise_fleet,
        );
        let cfg = GapConfig::from_toml_str(&toml)
            .map_err(|e| format!("invalid GAP configuration: {e}"))?;

        let policies_src = colima_cedar_policies();
        let cedar_schema = colima_cedar_schema();
        let policy_version_hex = hex_encode(&blake3_hash(policies_src.as_bytes()));
        let base_url = a2a_base_url.map_or_else(default_a2a_base_url, str::to_owned);

        let self_ref = GatewayRef::new();
        let builder = EmbeddedGatewayBuilder::from_config(cfg)
            .with_base_dir(base_dir)
            .with_sqlite_path(base_dir.join("state/gap.db"))
            .with_branch(
                "system",
                TrustTier::T0,
                SystemConnector::with_gateway_ref(self_ref.clone()),
            )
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
            .with_branch(
                "kb",
                TrustTier::T0,
                KbConnector::with_gateway_ref(self_ref.clone()),
            )
            .map_err(|e| format!("failed to attach `kb` branch: {e}"))?
            .with_branch("sandbox", TrustTier::T0, SandboxConnector::new())
            .map_err(|e| format!("failed to attach `sandbox` branch: {e}"))?
            .with_a2a_text_agent(Arc::new(ColimaAiA2aTextHandler::with_gateway_ref(
                self_ref.clone(),
            )))
            .with_a2a_fleet_provider(Arc::new(ColimaFleetRuntimeProvider::with_gateway_ref(
                self_ref.clone(),
            )))
            .with_a2a_base_url(base_url)
            .with_peer_inbound(peer_inbound)
            .with_peer_inbound_require_mtls(false)
            .with_cedar_policy_with_schema(&cedar_schema, policies_src)
            .map_err(|e| format!("failed to compile Cedar policy set: {e}"))?;

        let discovered_s1 = if !(cfg!(test) || crate::path_util::is_test_environment())
            && matches!(validated_router.provider.as_str(), "auto" | "ollama")
        {
            let ep = validated_router
                .endpoint
                .as_deref()
                .unwrap_or(DEFAULT_OLLAMA_ENDPOINT);
            discover_ollama_decision_models_async(ep, Duration::from_millis(1200))
                .await
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let decision_router = Arc::new(HotSwappableDecisionService::from_settings_with_discovered(
            &validated_router,
            base_dir,
            &discovered_s1,
        ));
        let builder = builder.with_decision_service(
            Arc::clone(&decision_router) as Arc<dyn DecisionEvaluationService>,
        );

        let gateway = builder
            .build()
            .await
            .map_err(|e| format!("EmbeddedGateway build failed: {e}"))?;

        let default_uds = peer_connector::default_ngc_uds_socket_path()
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            gateway,
            receipts,
            base_dir: base_dir.to_path_buf(),
            peer_inbound,
            response_cache_enabled,
            a2a_enterprise_fleet,
            tenant: TenantId::default_tenant(),
            policy_version_hex,
            cua_state: Arc::new(RwLock::new(CuaRuntimeState::default())),
            router_config: Arc::new(RwLock::new(validated_router)),
            discovered_ollama_s1: Arc::new(RwLock::new(discovered_s1)),
            decision_router,
            ngc_uds_runtime: Arc::new(tokio::sync::Mutex::new(NgcUdsRuntime::default())),
            ngc_uds_snapshot: Arc::new(RwLock::new(NgcUdsSnapshot {
                enabled: false,
                bound: false,
                socket_path: default_uds,
                error: None,
            })),
            ngc_uds_cancel: Arc::new(std::sync::Mutex::new(None)),
            http_server_enabled: Arc::new(AtomicBool::new(!crate::api_server::is_ipc_only_env())),
            self_ref,
            persist_settings: AtomicBool::new(false),
        })
    }

    pub fn bind_self(self: &Arc<Self>) {
        self.self_ref.bind(self);
    }

    pub fn set_persist_settings(&self, persist: bool) {
        self.persist_settings.store(persist, Ordering::Release);
    }

    pub fn persists_settings(&self) -> bool {
        self.persist_settings.load(Ordering::Acquire)
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// Returns a [`ColimaFleetRuntimeProvider`] bound to this gateway instance (`ADR-060`).
    pub fn fleet_runtime_provider(&self) -> ColimaFleetRuntimeProvider {
        ColimaFleetRuntimeProvider::with_gateway_ref(self.self_ref.clone())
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

        let snap_cache_hit = self.gateway.snapshot_cache_status().from_cache;
        let ipc_sock = cfg!(unix).then(|| self.ipc_socket_path().to_string_lossy().into_owned());
        let transport_modes = self.gateway.transport_controller().status();

        let hw = gap_core::hw_profile::HardwareProfile::detect();
        let eng_cfg = &self.gateway.assembled().config.engine;
        let simd_tier = match hw.simd_tier {
            gap_core::hw_profile::SimdTier::Scalar => "scalar",
            gap_core::hw_profile::SimdTier::Neon => "neon",
            gap_core::hw_profile::SimdTier::NeonDotProd => "neon_dotprod",
            gap_core::hw_profile::SimdTier::Avx2 => "avx2",
            gap_core::hw_profile::SimdTier::Avx512Vnni => "avx512_vnni",
        };
        let quantized_vector_mode = match eng_cfg.quantized_vector_mode {
            gap_core::hw_profile::VectorQuantMode::Auto => "auto",
            gap_core::hw_profile::VectorQuantMode::Float32 => "float32",
            gap_core::hw_profile::VectorQuantMode::Sq8 => "sq8",
            gap_core::hw_profile::VectorQuantMode::Binary1Bit => "binary_1bit",
        };
        let adaptive_engine = GapAdaptiveEngineSummary {
            simd_tier: simd_tier.to_owned(),
            logical_cores: hw.logical_cores,
            cache_line_bytes: hw.cache_line_bytes,
            recommended_hot_shards: hw.recommended_hot_shards,
            recommended_bg_threads: hw.recommended_bg_threads,
            bloom_semi_join: eng_cfg.bloom_semi_join,
            idempotency_shield: eng_cfg.idempotency_shield,
            quantized_vector_mode: quantized_vector_mode.to_owned(),
            redactor_automaton: eng_cfg.redactor_automaton,
            cedar_bitset_eval: eng_cfg.cedar_bitset_eval,
            slot_pool_ring: eng_cfg.slot_pool_ring,
        };

        GapStatusSummary {
            protocol_version: "2.2.0".to_owned(),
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
            snapshot_cache_hit: snap_cache_hit,
            response_cache_enabled: self.response_cache_enabled,
            operation_cache_enabled: true,
            pre_parse_response_cache: self.response_cache_enabled,
            micro_batch_enabled: true,
            ipc_framing: "gapb-v1+ndjson".to_owned(),
            ipc_socket_path: ipc_sock,
            transport_modes,
            adaptive_engine,
            subgraph: self.subgraph_summary(),
            cua: self.cua_status(),
            router: self.router_status(),
            a2a_profile: if self.a2a_enterprise_fleet {
                "enterprise".to_owned()
            } else {
                "lite".to_owned()
            },
            a2a_fleet_introspection: self.a2a_enterprise_fleet,
            warnings,
            endpoints: GapEndpointsSummary::default(),
        }
    }

    /// Updates the cached `http_server_enabled` flag reflected in [`GapSubgraphSummary`].
    pub fn set_http_server_enabled(&self, enabled: bool) {
        self.http_server_enabled.store(enabled, Ordering::Release);
    }

    /// Computes live [`GapSubgraphSummary`] for `~/.gap/run/colima-ui.sock`, `cui ngc-stdio`, and Pure Child mode.
    pub fn subgraph_summary(&self) -> GapSubgraphSummary {
        static CACHED_CUI_META: OnceLock<(Option<PathBuf>, Option<String>)> = OnceLock::new();
        let (cui_path, cui_sha) = CACHED_CUI_META.get_or_init(|| {
            let p = peer_connector::resolve_cui_binary_path();
            let sha = p.as_deref().and_then(peer_connector::compute_file_sha256_hex);
            (p, sha)
        });
        let snap = self
            .ngc_uds_snapshot
            .read()
            .map_or_default(|g| g.clone());
        let sock_path = if snap.socket_path.trim().is_empty() {
            peer_connector::default_ngc_uds_socket_path()
        } else {
            PathBuf::from(&snap.socket_path)
        };
        let (unix_gap_toml, stdio_gap_toml) = peer_connector::build_master_gap_toml_snippets(
            &sock_path,
            cui_path.as_deref(),
            cui_sha.as_deref(),
        );
        let http_running = crate::api_server::is_http_server_running();
        let http_enabled =
            !crate::api_server::is_ipc_only_env() && self.http_server_enabled.load(Ordering::Acquire);
        GapSubgraphSummary {
            ngc_uds_enabled: snap.enabled,
            ngc_uds_bound: snap.bound,
            ngc_uds_socket: sock_path.to_string_lossy().into_owned(),
            ngc_uds_error: snap.error,
            http_server_enabled: http_enabled,
            http_server_running: http_running,
            pure_child_mode: !http_enabled && !http_running,
            peer_callable_ops: branches::all_peer_callable_ops().len(),
            cui_binary_path: cui_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            cui_sha256: cui_sha.clone(),
            unix_gap_toml,
            stdio_gap_toml,
        }
    }

    /// Hot-toggles the standard `~/.gap/run/colima-ui.sock` NGC peer UDS listener (`FED-020`).
    #[cfg(unix)]
    pub async fn enable_ngc_peer_uds(
        self: &Arc<Self>,
        enabled: bool,
        socket_override: Option<PathBuf>,
    ) -> Result<GapSubgraphSummary, String> {
        let mut rt = self.ngc_uds_runtime.lock().await;
        if let Some(tok) = rt.cancel.take() {
            tok.cancel();
        }
        if let Some(handle) = rt.handle.take() {
            let _ = handle.await;
        }
        if let Some(old_path) = rt.socket_path.take() {
            let _ = fs::remove_file(old_path);
        }
        if let Ok(mut guard) = self.ngc_uds_cancel.lock() {
            *guard = None;
        }

        let target_path = socket_override.unwrap_or_else(peer_connector::default_ngc_uds_socket_path);
        let target_display = target_path.to_string_lossy().into_owned();

        if !enabled {
            if let Ok(mut snap) = self.ngc_uds_snapshot.write() {
                *snap = NgcUdsSnapshot {
                    enabled: false,
                    bound: false,
                    socket_path: target_display,
                    error: None,
                };
            }
            return Ok(self.subgraph_summary());
        }

        let listener = match gap_ngc_sdk::uds::bind_secure_uds(&target_path) {
            Ok(l) => l,
            Err(e) => {
                let msg = format!("failed to bind NGC UDS `{target_display}`: {e}");
                if let Ok(mut snap) = self.ngc_uds_snapshot.write() {
                    *snap = NgcUdsSnapshot {
                        enabled: true,
                        bound: false,
                        socket_path: target_display,
                        error: Some(msg.clone()),
                    };
                }
                return Err(msg);
            }
        };
        let owner_uid = gap_ngc_sdk::uds::socket_owner_uid(&target_path)
            .map_err(|e| format!("failed to inspect owner UID of `{target_display}`: {e}"))?;

        let connector = peer_connector::ColimaPeerConnector::new(
            Arc::clone(self),
            TransportOrigin::LocalUnixSocket,
            "colima-uds-peer",
        )
        .with_peer_uid(Some(owner_uid));
        let core = Arc::new(ServerCore::new(connector, SdkServerConfig::default()));
        let token = CancellationToken::new();
        let serve_tok = token.clone();
        let serve_path = target_path.clone();
        let snap_ref = Arc::clone(&self.ngc_uds_snapshot);
        let handle = tokio::spawn(async move {
            let res = gap_ngc_sdk::uds::serve_uds_with_listener(
                listener,
                owner_uid,
                core,
                gap_ngc_sdk::uds::UdsServeOptions::default(),
                serve_tok,
            )
            .await;
            let _ = fs::remove_file(&serve_path);
            if let Ok(mut snap) = snap_ref.write() {
                snap.bound = false;
                if let Err(err) = res {
                    snap.error = Some(err.to_string());
                }
            }
        });

        rt.cancel = Some(token.clone());
        rt.handle = Some(handle);
        rt.socket_path = Some(target_path);
        if let Ok(mut guard) = self.ngc_uds_cancel.lock() {
            *guard = Some(token);
        }
        if let Ok(mut snap) = self.ngc_uds_snapshot.write() {
            *snap = NgcUdsSnapshot {
                enabled: true,
                bound: true,
                socket_path: target_display,
                error: None,
            };
        }
        Ok(self.subgraph_summary())
    }

    #[cfg(not(unix))]
    pub async fn enable_ngc_peer_uds(
        self: &Arc<Self>,
        _enabled: bool,
        _socket_override: Option<PathBuf>,
    ) -> Result<GapSubgraphSummary, String> {
        Err("NGC Unix domain socket listener is unavailable on non-Unix platforms".to_owned())
    }

    /// Hot-mounts an external local `unix://` or `stdio://` NGC peer subgraph (`FED-020`, `FED-021`).
    /// Defaults to `TrustTier::T2` quarantine (`FED-025`).
    pub async fn attach_local_peer(&self, input: AttachLocalPeerInput) -> Result<Value, String> {
        let branch_id = input.branch_id.trim().to_ascii_lowercase();
        if branch_id.len() < 2
            || branch_id.len() > 62
            || !branch_id.starts_with(|c: char| c.is_ascii_lowercase())
            || !branch_id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        {
            return Err(format!(
                "Invalid branchId `{branch_id}` (must match [a-z][a-z0-9_-]{{1,61}})"
            ));
        }
        if CORE_BRANCH_IDS.contains(&branch_id.as_str()) {
            return Err(format!(
                "Cannot override core ColimaUI branch `{branch_id}` with an external peer"
            ));
        }

        let trust = match input
            .trust_tier
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None | Some("T2") | Some("t2") => TrustTier::T2,
            Some("T1") | Some("t1") => TrustTier::T1,
            Some(other) => {
                return Err(format!(
                    "Invalid trustTier `{other}` for local peer (expected T2 or T1; T0 reserved)"
                ));
            }
        };

        let transport_kind = match input.transport.trim().to_ascii_lowercase().as_str() {
            "unix" | "uds" => PeerTransportKind::Unix,
            "stdio" | "exec" => PeerTransportKind::Stdio,
            other => {
                return Err(format!(
                    "Unsupported local peer transport `{other}` (expected unix or stdio)"
                ));
            }
        };

        let endpoint = input.endpoint.trim().to_owned();
        let mut pcfg = PeerConnectorConfig::new(&branch_id, "colima-ui", &endpoint);
        pcfg.transport = transport_kind;
        pcfg.trust_tier = trust;

        let redactor = Arc::new(Redactor::new());
        let generation = match transport_kind {
            PeerTransportKind::Unix => {
                let mut uds_cfg = UdsPeerConfig::from_endpoint(&endpoint)
                    .map_err(|e| format!("Invalid unix:// endpoint: {e}"))?;
                uds_cfg.redactor = Arc::clone(&redactor);
                let transport = UdsPeerTransport::new(uds_cfg);
                let connector = PeerConnector::with_security(pcfg, transport, redactor, None)
                    .map_err(|e| format!("Failed to build unix PeerConnector: {e}"))?;
                self.gateway
                    .register_branch(&branch_id, connector, trust)
                    .await
                    .map_err(|e| format!("Failed to register unix peer `{branch_id}`: {e}"))?
            }
            PeerTransportKind::Stdio => {
                let parsed = EndpointUri::parse(&endpoint)
                    .map_err(|e| format!("Invalid stdio:// endpoint: {}", e.reason))?;
                let binary_path = parsed
                    .path()
                    .filter(|p| parsed.host().is_none() && p.starts_with('/'))
                    .map(PathBuf::from)
                    .ok_or_else(|| {
                        "stdio:// endpoint must specify an absolute binary path (FED-021)"
                            .to_owned()
                    })?;
                let sha256 = input
                    .sha256
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        "stdio peer requires 64-hex `sha256` binary pinning (SEC-062)".to_owned()
                    })?;
                let mut allow_list = gap_sec::manifest::ExecAllowList::new();
                allow_list
                    .register(&binary_path, Some(sha256))
                    .map_err(|e| format!("ExecAllowList rejected binary: {e}"))?;
                let launcher = gap_sec::sandbox::SandboxLauncher::new(allow_list);
                let mut stdio_cfg = StdioPeerConfig::new(
                    binary_path,
                    trust,
                    self.base_dir.clone(),
                    launcher,
                )
                .with_args(input.args);
                if let Some(ttl_ms) = input.idle_ttl_ms {
                    if !(1_000..=86_400_000).contains(&ttl_ms) {
                        return Err("idleTtlMs must be within 1000..=86400000".to_owned());
                    }
                    stdio_cfg = stdio_cfg.with_idle_ttl(Duration::from_millis(ttl_ms));
                }
                stdio_cfg.redactor = Arc::clone(&redactor);
                stdio_cfg.endpoint_hint = Some(endpoint.clone());
                let transport = StdioPeerTransport::new(stdio_cfg)
                    .map_err(|e| format!("Invalid stdio peer config: {e}"))?;
                let connector = PeerConnector::with_security(pcfg, transport, redactor, None)
                    .map_err(|e| format!("Failed to build stdio PeerConnector: {e}"))?;
                self.gateway
                    .register_branch(&branch_id, connector, trust)
                    .await
                    .map_err(|e| format!("Failed to register stdio peer `{branch_id}`: {e}"))?
            }
            _ => unreachable!("filtered above"),
        };

        Ok(json!({
            "branchId": branch_id,
            "transport": match transport_kind {
                PeerTransportKind::Unix => "unix",
                PeerTransportKind::Stdio => "stdio",
                _ => "unknown",
            },
            "endpoint": endpoint,
            "trustTier": match trust {
                TrustTier::T0 => "T0",
                TrustTier::T1 => "T1",
                TrustTier::T2 => "T2",
            },
            "snapshotGeneration": generation,
        }))
    }

    /// Detaches an externally mounted local peer branch (refuses core 8 ColimaUI branches).
    pub async fn detach_local_peer(&self, branch_id: &str) -> Result<u64, String> {
        let trimmed = branch_id.trim();
        if CORE_BRANCH_IDS.contains(&trimmed) {
            return Err(format!("Cannot detach core ColimaUI branch `{trimmed}`"));
        }
        self.gateway
            .unregister_branch(trimmed)
            .await
            .map_err(|e| format!("Failed to detach peer branch `{trimmed}`: {e}"))
    }

    /// Returns the live status of opt-in `M19` Computer-Use branches (`browser`, `computer`).
    pub fn cua_status(&self) -> GapCuaStatusSummary {
        let snap = self.gateway.assembled().snapshot_handle.pin();
        let browser_mounted = snap.branches.values().any(|b| b.id.as_str() == "browser");
        let computer_mounted = snap.branches.values().any(|b| b.id.as_str() == "computer");
        let guard = self.cua_state.read().ok();

        let browser = if let Some(spec) = guard.as_ref().and_then(|g| g.browser_spec.as_ref()) {
            let tripped = guard
                .as_ref()
                .and_then(|g| g.browser_kill_switch.as_ref())
                .is_some_and(gap_ngc_browser::KillSwitch::is_tripped);
            GapBrowserCuaStatus {
                enabled: browser_mounted,
                trust_tier: "T2".to_owned(),
                kill_switch_tripped: tripped,
                cdp_endpoint: Some(spec.cdp_endpoint.clone()),
                allowed_hosts: spec.allowed_hosts.clone(),
                webmcp_enabled: spec.webmcp_enabled,
                allow_screenshots: spec.allow_screenshots,
                allow_set_of_mark: spec.allow_set_of_mark,
                max_actions_per_session: spec.max_actions_per_session,
                session_timeout_ms: spec.session_timeout_ms,
            }
        } else {
            let tripped = guard
                .as_ref()
                .and_then(|g| g.browser_kill_switch.as_ref())
                .is_some_and(gap_ngc_browser::KillSwitch::is_tripped);
            GapBrowserCuaStatus {
                enabled: browser_mounted,
                trust_tier: "T2".to_owned(),
                kill_switch_tripped: tripped,
                cdp_endpoint: None,
                allowed_hosts: Vec::new(),
                webmcp_enabled: true,
                allow_screenshots: false,
                allow_set_of_mark: false,
                max_actions_per_session: DEFAULT_CUA_MAX_ACTIONS_PER_SESSION,
                session_timeout_ms: DEFAULT_CUA_SESSION_TIMEOUT_MS,
            }
        };

        let computer = if let Some(spec) = guard.as_ref().and_then(|g| g.computer_spec.as_ref()) {
            let tripped = guard
                .as_ref()
                .and_then(|g| g.computer_kill_switch.as_ref())
                .is_some_and(gap_ngc_computer::KillSwitch::is_triggered);
            GapComputerCuaStatus {
                enabled: computer_mounted,
                trust_tier: "T2".to_owned(),
                isolation: isolation_str(spec.isolation).to_owned(),
                driver: driver_str(spec.driver).to_owned(),
                kill_switch_tripped: tripped,
                allowed_apps: spec.allowed_apps.clone(),
                denied_apps_count: spec.denied_apps.len(),
                allow_screenshots: spec.allow_screenshots,
                allow_set_of_mark: spec.allow_set_of_mark,
                max_actions_per_session: spec.max_actions_per_session,
                session_timeout_ms: spec.session_timeout_ms,
            }
        } else {
            let tripped = guard
                .as_ref()
                .and_then(|g| g.computer_kill_switch.as_ref())
                .is_some_and(gap_ngc_computer::KillSwitch::is_triggered);
            GapComputerCuaStatus {
                enabled: computer_mounted,
                trust_tier: "T2".to_owned(),
                isolation: "sandboxed".to_owned(),
                driver: "sandboxed".to_owned(),
                kill_switch_tripped: tripped,
                allowed_apps: Vec::new(),
                denied_apps_count: DEFAULT_CUA_DENIED_APPS.len(),
                allow_screenshots: false,
                allow_set_of_mark: false,
                max_actions_per_session: DEFAULT_CUA_MAX_ACTIONS_PER_SESSION,
                session_timeout_ms: DEFAULT_CUA_SESSION_TIMEOUT_MS,
            }
        };

        GapCuaStatusSummary {
            browser,
            computer,
            response_cache_excludes_cua: true,
            execution_tier_priority: true,
        }
    }

    /// Returns the active System-1 Router v2 configuration summary (`M18`).
    pub fn router_status(&self) -> GapRouterStatusSummary {
        let cfg = self
            .router_config
            .read()
            .map_or_default(|g| g.clone());
        let (_slot_provider, active_backend, using_native_s1, degraded_warning) =
            self.decision_router.snapshot_meta();
        let ollama_decision_models = self
            .discovered_ollama_s1
            .read()
            .map_or_default(|g| g.clone());
        GapRouterStatusSummary {
            provider: cfg.provider,
            endpoint: cfg.endpoint,
            model: cfg.model,
            api_key_env: cfg.api_key_env,
            pqc_tls_mode: cfg.pqc_tls_mode,
            timeout_ms: cfg.timeout_ms,
            min_confidence: cfg.min_confidence,
            max_len: cfg.max_len,
            active_backend,
            using_native_s1,
            degraded_warning,
            supported_providers: SUPPORTED_ROUTER_PROVIDERS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            ollama_decision_models,
            offload_capabilities: json!({
                "s1ToLlmFastPath": true,
                "preRoutedDiscovery": true,
                "llmToS1RiskGate": true,
                "llmToS1DecideTool": true,
                "fastTierRouting": true,
            }),
        }
    }

    pub fn router_timeout_ms(&self) -> u64 {
        self.router_config
            .read()
            .map_or(1500, |g| g.timeout_ms.clamp(50, 30_000))
    }

    pub fn router_active_backend(&self) -> String {
        self.decision_router.snapshot_meta().1
    }

    #[cfg(test)]
    pub(crate) fn swap_decision_slot_for_test(&self, slot: self::decision::ActiveDecisionSlot) {
        self.decision_router.swap(slot);
    }

    /// Configures and hot-mounts (or unmounts) the `browser` CUA branch at `TrustTier::T2` (`CUA-001`..`CUA-014`).
    pub async fn configure_browser_cua(
        &self,
        input: ConfigureBrowserCuaInput,
    ) -> Result<GapCuaStatusSummary, String> {
        if !input.enabled {
            let ks = self
                .cua_state
                .read()
                .ok()
                .and_then(|g| g.browser_kill_switch.clone());
            if let Some(switch) = ks {
                switch.trip();
            }
            let _ = self.gateway.unregister_branch("browser").await;
            if let Ok(mut guard) = self.cua_state.write() {
                guard.browser_spec = None;
            }
            if self.persists_settings() {
                if let Ok(raw) = serde_json::to_string(&input) {
                    let _ = crate::commands::knowledge_bank::set_setting(
                        "gap_cua_browser_config".to_owned(),
                        raw,
                    )
                    .await;
                }
            }
            return Ok(self.cua_status());
        }

        let endpoint = validate_cdp_endpoint(input.cdp_endpoint.as_deref().unwrap_or_default())?;
        let allowed_hosts: Vec<String> = input
            .allowed_hosts
            .iter()
            .map(|h| h.trim().to_owned())
            .filter(|h| !h.is_empty())
            .collect();
        let spec = BrowserBranchSpec {
            cdp_endpoint: endpoint,
            allowed_hosts,
            webmcp_enabled: input.webmcp_enabled,
            allow_screenshots: input.allow_screenshots,
            max_screenshot_bytes: input
                .max_screenshot_bytes
                .unwrap_or(DEFAULT_CUA_MAX_SCREENSHOT_BYTES)
                .clamp(1, MAX_CUA_MAX_SCREENSHOT_BYTES),
            max_actions_per_session: input
                .max_actions_per_session
                .unwrap_or(DEFAULT_CUA_MAX_ACTIONS_PER_SESSION)
                .clamp(1, MAX_CUA_MAX_ACTIONS_PER_SESSION),
            allow_set_of_mark: input.allow_set_of_mark,
            require_approval_for_destructive: true,
            mask_sensitive_fields: true,
            session_timeout_ms: input
                .session_timeout_ms
                .unwrap_or(DEFAULT_CUA_SESSION_TIMEOUT_MS)
                .clamp(MIN_CUA_SESSION_TIMEOUT_MS, MAX_CUA_SESSION_TIMEOUT_MS),
            auth: BranchAuthSpec::default(),
        };

        let redactor = Arc::new(Redactor::new());
        let policy = BrowserPolicy::from_spec(spec.clone())
            .with_redactor(redactor)
            .with_approval_verifying_key(self.receipts.ed25519_verifying_key());
        let kill_switch = policy.kill_switch.clone();
        let driver = Arc::new(CdpBrowserDriver::new(policy.clone()));
        let connector = BrowserConnector::new("browser", policy, driver);

        self.gateway
            .register_branch("browser", connector, TrustTier::T2)
            .await
            .map_err(|e| format!("failed to hot-mount `browser` CUA branch: {e}"))?;

        if let Ok(mut guard) = self.cua_state.write() {
            guard.browser_spec = Some(spec);
            guard.browser_kill_switch = Some(kill_switch);
        }
        if self.persists_settings() {
            if let Ok(raw) = serde_json::to_string(&input) {
                let _ = crate::commands::knowledge_bank::set_setting(
                    "gap_cua_browser_config".to_owned(),
                    raw,
                )
                .await;
            }
        }
        Ok(self.cua_status())
    }

    /// Configures and hot-mounts (or unmounts) the `computer` CUA branch at `TrustTier::T2` (`CUA-001`..`CUA-014`).
    pub async fn configure_computer_cua(
        &self,
        input: ConfigureComputerCuaInput,
    ) -> Result<GapCuaStatusSummary, String> {
        if !input.enabled {
            let ks = self
                .cua_state
                .read()
                .ok()
                .and_then(|g| g.computer_kill_switch.clone());
            if let Some(switch) = ks {
                switch.trigger();
            }
            let _ = self.gateway.unregister_branch("computer").await;
            if let Ok(mut guard) = self.cua_state.write() {
                guard.computer_spec = None;
            }
            if self.persists_settings() {
                if let Ok(raw) = serde_json::to_string(&input) {
                    let _ = crate::commands::knowledge_bank::set_setting(
                        "gap_cua_computer_config".to_owned(),
                        raw,
                    )
                    .await;
                }
            }
            return Ok(self.cua_status());
        }

        let allowed_apps: Vec<String> = input
            .allowed_apps
            .iter()
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty())
            .collect();
        if allowed_apps.is_empty() {
            return Err("computer allowedApps must contain at least one application (CUA-008)".to_owned());
        }
        for app in &allowed_apps {
            let norm = normalize_cua_app(app);
            if DEFAULT_CUA_DENIED_APPS.iter().any(|d| *d == norm) {
                return Err(format!(
                    "application `{app}` is unconditionally denied by CUA security policy (CUA-008)"
                ));
            }
        }

        let isolation = parse_cua_isolation(input.isolation.as_deref())?;
        if isolation == CuaIsolationMode::LocalDesktop && !input.allow_local_desktop {
            return Err(
                "local_desktop isolation requires explicit allowLocalDesktop = true (CUA-008)"
                    .to_owned(),
            );
        }
        let driver = parse_computer_driver(input.driver.as_deref())?;
        let denied_apps: Vec<String> = DEFAULT_CUA_DENIED_APPS
            .iter()
            .map(|s| (*s).to_owned())
            .collect();

        let spec = ComputerBranchSpec {
            isolation,
            driver,
            allow_local_desktop: input.allow_local_desktop,
            allowed_apps,
            denied_apps,
            sandbox_endpoint: None,
            allow_screenshots: input.allow_screenshots,
            max_screenshot_bytes: input
                .max_screenshot_bytes
                .unwrap_or(DEFAULT_CUA_MAX_SCREENSHOT_BYTES)
                .clamp(1, MAX_CUA_MAX_SCREENSHOT_BYTES),
            max_actions_per_session: input
                .max_actions_per_session
                .unwrap_or(DEFAULT_CUA_MAX_ACTIONS_PER_SESSION)
                .clamp(1, MAX_CUA_MAX_ACTIONS_PER_SESSION),
            allow_set_of_mark: input.allow_set_of_mark,
            require_approval_for_destructive: true,
            mask_sensitive_fields: true,
            session_timeout_ms: input
                .session_timeout_ms
                .unwrap_or(DEFAULT_CUA_SESSION_TIMEOUT_MS)
                .clamp(MIN_CUA_SESSION_TIMEOUT_MS, MAX_CUA_SESSION_TIMEOUT_MS),
            auth: BranchAuthSpec::default(),
        };

        let kill_switch = gap_ngc_computer::KillSwitch::new();
        let cfg = ComputerConnectorConfig {
            connector_id: "computer".to_owned(),
            connector_version: "0.1.0".to_owned(),
            spec: spec.clone(),
            profile: Profile::Dev,
            trust_tier: Some(TrustTier::T2),
            driver: None,
            vault: None,
            redactor: Arc::new(Redactor::new()),
            kill_switch: kill_switch.clone(),
            snapshot_generation: 1,
        };
        let connector = ComputerConnector::new(cfg)
            .map_err(|e| format!("failed to build `computer` CUA connector: {e}"))?
            .with_approval_verifying_key(self.receipts.ed25519_verifying_key());

        self.gateway
            .register_branch("computer", connector, TrustTier::T2)
            .await
            .map_err(|e| format!("failed to hot-mount `computer` CUA branch: {e}"))?;

        if let Ok(mut guard) = self.cua_state.write() {
            guard.computer_spec = Some(spec);
            guard.computer_kill_switch = Some(kill_switch);
        }
        if self.persists_settings() {
            if let Ok(raw) = serde_json::to_string(&input) {
                let _ = crate::commands::knowledge_bank::set_setting(
                    "gap_cua_computer_config".to_owned(),
                    raw,
                )
                .await;
            }
        }
        Ok(self.cua_status())
    }

    /// Trips the cooperative emergency kill switch for `browser`, `computer`, or `all` (`CUA-010`).
    pub async fn trigger_cua_kill_switch(
        &self,
        target: &str,
        unregister: bool,
    ) -> Result<GapCuaStatusSummary, String> {
        let mode = target.trim().to_ascii_lowercase();
        if !matches!(mode.as_str(), "all" | "browser" | "computer") {
            return Err(format!(
                "invalid kill-switch target `{target}` (expected all, browser, or computer)"
            ));
        }
        let hit_browser = mode == "all" || mode == "browser";
        let hit_computer = mode == "all" || mode == "computer";

        let (browser_ks, computer_ks) = {
            let mut guard = self
                .cua_state
                .write()
                .map_err(|_| "CUA state lock poisoned".to_owned())?;
            let b_ks = if hit_browser {
                let sw = guard
                    .browser_kill_switch
                    .get_or_insert_with(gap_ngc_browser::KillSwitch::new)
                    .clone();
                if unregister {
                    guard.browser_spec = None;
                }
                Some(sw)
            } else {
                None
            };
            let c_ks = if hit_computer {
                let sw = guard
                    .computer_kill_switch
                    .get_or_insert_with(gap_ngc_computer::KillSwitch::new)
                    .clone();
                if unregister {
                    guard.computer_spec = None;
                }
                Some(sw)
            } else {
                None
            };
            (b_ks, c_ks)
        };

        if let Some(sw) = browser_ks {
            sw.trip();
            if unregister {
                let _ = self.gateway.unregister_branch("browser").await;
            }
        }
        if let Some(sw) = computer_ks {
            sw.trigger();
            if unregister {
                let _ = self.gateway.unregister_branch("computer").await;
            }
        }
        Ok(self.cua_status())
    }

    /// Validates, persists, and live hot-swaps System-1 Router v2 settings (`gap_router_config`, zero restart).
    pub async fn set_router_config(
        &self,
        input: GapRouterSettings,
    ) -> Result<GapRouterStatusSummary, String> {
        let validated = validate_router_settings(&input)?;
        if self.persists_settings() {
            let raw = serde_json::to_string(&validated)
                .map_err(|e| format!("failed to serialize router config: {e}"))?;
            crate::commands::knowledge_bank::set_setting("gap_router_config".to_owned(), raw)
                .await
                .map_err(|e| format!("failed to persist gap_router_config: {e}"))?;
        }

        let discovered_s1 = if !(cfg!(test) || crate::path_util::is_test_environment())
            && matches!(validated.provider.as_str(), "auto" | "ollama")
        {
            let ep = validated
                .endpoint
                .as_deref()
                .unwrap_or(DEFAULT_OLLAMA_ENDPOINT);
            discover_ollama_decision_models_async(ep, Duration::from_millis(1200))
                .await
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let next_slot =
            build_decision_slot_with_discovered(&validated, &self.base_dir, &discovered_s1);
        self.decision_router.swap(next_slot);
        if let Ok(mut guard) = self.discovered_ollama_s1.write() {
            *guard = discovered_s1;
        }
        if let Ok(mut guard) = self.router_config.write() {
            *guard = validated;
        }
        Ok(self.router_status())
    }

    /// Unregisters only optional dynamic CUA branches (`browser` or `computer`).
    pub async fn unregister_dynamic_branch(&self, branch_id: &str) -> Result<u64, String> {
        let id = branch_id.trim();
        if !matches!(id, "browser" | "computer") {
            return Err(format!(
                "refusing to unregister core branch `{id}`; only `browser` and `computer` are removable"
            ));
        }
        self.gateway
            .unregister_branch(id)
            .await
            .map_err(|e| format!("failed to unregister `{id}` branch: {e}"))
    }

    /// Returns the Unix domain socket path used by `local_ipc` (`hub.sock`).
    pub fn ipc_socket_path(&self) -> PathBuf {
        self.base_dir.join("hub.sock")
    }

    /// Returns live status across all 3 `GraphProtocol v2.2.0` transport modes (`OPS-050`).
    pub fn transport_modes_status(&self) -> TransportModesStatusSnapshot {
        self.gateway.transport_controller().status()
    }

    /// Hot-toggles `local_ipc` (Unix domain socket) without interrupting other modes (`OPS-050`).
    pub async fn enable_local_ipc(
        &self,
        enabled: bool,
        custom_socket: Option<String>,
    ) -> Result<TransportModesStatusSnapshot, String> {
        let mut next = self.gateway.transport_controller().active_modes();
        let sock = if enabled {
            Some(
                custom_socket
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| self.ipc_socket_path().to_string_lossy().into_owned()),
            )
        } else {
            None
        };
        next.local_ipc = LocalIpcModeConfig {
            enabled,
            unix_socket: sock,
            ..next.local_ipc
        };
        self.gateway
            .set_transport_modes(next)
            .await
            .map_err(|e| format!("failed to toggle local_ipc transport: {e}"))
    }

    /// Hot-toggles `offline_lan` (`lan+pqc://`) with local P-256 TLS material (`FED-023`, `OPS-050`).
    pub async fn enable_offline_lan(
        &self,
        enabled: bool,
        listen: Option<String>,
        allow_cidrs: Option<Vec<String>>,
    ) -> Result<TransportModesStatusSnapshot, String> {
        let mut modes = self.gateway.transport_controller().active_modes();
        if enabled {
            let ca = crate::commands::local_tls::init_or_load_ca_at(&self.base_dir.join("lan_tls"))?;
            let leaf =
                crate::commands::local_tls::mint_leaf_cert(&ca, "gap-lan.colima.localhost")?;
            self.gateway
                .transport_controller()
                .set_lan_tls_material(LanPqcServerMaterial {
                    cert_chain_der: vec![leaf.cert_der, ca.cert_der],
                    private_key_der: leaf.key_pkcs8_der,
                });
        }
        modes.offline_lan = OfflineLanModeConfig {
            enabled,
            listen: listen
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or(modes.offline_lan.listen),
            lan_allow_cidrs: allow_cidrs.unwrap_or(modes.offline_lan.lan_allow_cidrs),
            ..modes.offline_lan
        };
        self.gateway
            .set_transport_modes(modes)
            .await
            .map_err(|e| format!("failed to toggle offline_lan transport: {e}"))
    }

    /// Atomically updates enabled transport modes (`local_ipc` and/or `offline_lan`).
    pub async fn set_transport_modes(
        &self,
        local_ipc_enabled: Option<bool>,
        local_ipc_socket: Option<String>,
        offline_lan_enabled: Option<bool>,
        offline_lan_listen: Option<String>,
        offline_lan_cidrs: Option<Vec<String>>,
    ) -> Result<TransportModesStatusSnapshot, String> {
        let mut next: TransportModesConfig = self.gateway.transport_controller().active_modes();
        if let Some(ipc_on) = local_ipc_enabled {
            let sock = if ipc_on {
                Some(
                    local_ipc_socket
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| self.ipc_socket_path().to_string_lossy().into_owned()),
                )
            } else {
                None
            };
            next.local_ipc = LocalIpcModeConfig {
                enabled: ipc_on,
                unix_socket: sock,
                ..next.local_ipc
            };
        }
        if let Some(lan_on) = offline_lan_enabled {
            if lan_on {
                let ca = crate::commands::local_tls::init_or_load_ca_at(
                    &self.base_dir.join("lan_tls"),
                )?;
                let leaf =
                    crate::commands::local_tls::mint_leaf_cert(&ca, "gap-lan.colima.localhost")?;
                self.gateway
                    .transport_controller()
                    .set_lan_tls_material(LanPqcServerMaterial {
                        cert_chain_der: vec![leaf.cert_der, ca.cert_der],
                        private_key_der: leaf.key_pkcs8_der,
                    });
            }
            next.offline_lan = OfflineLanModeConfig {
                enabled: lan_on,
                listen: offline_lan_listen
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(next.offline_lan.listen),
                lan_allow_cidrs: offline_lan_cidrs.unwrap_or(next.offline_lan.lan_allow_cidrs),
                ..next.offline_lan
            };
        }
        self.gateway
            .set_transport_modes(next)
            .await
            .map_err(|e| format!("failed to update transport modes: {e}"))
    }

    /// Returns this node's RFC 10073 hybrid PQC LAN identity (`nodeId`, `publicKey`, `fingerprint`).
    pub fn lan_identity_summary(&self) -> Result<Value, String> {
        let ctrl = self.gateway.transport_controller();
        let pk = ctrl
            .lan_identity()
            .public_key()
            .map_err(|e| format!("failed reading LAN public key: {e}"))?;
        let status = ctrl.status();
        Ok(json!({
            "nodeId": ctrl.lan_node_id(),
            "publicKey": pk.to_base64url(),
            "fingerprint": pk.fingerprint().to_prefixed_string(),
            "pairedPeers": status.paired_peers,
            "offlineLanEndpoint": status.offline_lan.bound_endpoint,
        }))
    }

    /// Lists all persisted TOFU LAN peer records (`FED-024`, `FED-025`).
    pub fn lan_list_peers(&self) -> Value {
        let records = self.gateway.transport_controller().trust_store().list();
        Value::Array(records.iter().map(paired_peer_to_json).collect())
    }

    /// Issues a signed short-lived `gap-pair://v1/...` QR pairing URI for a target peer public key.
    pub fn lan_issue_qr(
        &self,
        endpoint: &str,
        target_public_key_b64: &str,
        ttl_ms: i64,
    ) -> Result<Value, String> {
        let ctrl = self.gateway.transport_controller();
        let target_pk = HybridPeerPublicKey::from_base64url(target_public_key_b64.trim())
            .map_err(|e| format!("invalid target public key: {e}"))?;
        let now_ms = now_timestamp().unix_millis();
        let clamped_ttl = ttl_ms.clamp(60_000, 86_400_000);
        let token = ctrl
            .issue_qr_pairing_token(endpoint, &target_pk, now_ms, clamped_ttl)
            .map_err(|e| format!("failed issuing QR pairing token: {e}"))?;
        let qr_uri = token
            .to_qr_uri()
            .map_err(|e| format!("failed encoding QR pairing URI: {e}"))?;
        Ok(json!({
            "qrUri": qr_uri,
            "peerId": token.peer_id,
            "endpoint": token.endpoint.as_str(),
            "expiresAtUnixMs": token.expires_at_unix_ms,
        }))
    }

    /// Verifies and stores a peer from a signed `gap-pair://v1/...` QR URI (defaults to `T2` quarantine).
    pub fn lan_accept_qr(&self, qr_uri: &str, pinned_ip: Option<&str>) -> Result<Value, String> {
        let ip = match pinned_ip.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => Some(
                raw.parse::<std::net::IpAddr>()
                    .map_err(|e| format!("invalid pinnedIp `{raw}`: {e}"))?,
            ),
            None => None,
        };
        let rec = self
            .gateway
            .transport_controller()
            .accept_qr_pairing(qr_uri.trim(), ip, now_timestamp())
            .map_err(|e| format!("failed accepting QR pairing: {e}"))?;
        Ok(paired_peer_to_json(&rec))
    }

    /// Promotes a paired LAN peer from `T2` quarantine to `T1` (`FED-025`).
    pub fn lan_promote_peer(&self, peer_id: &str) -> Result<Value, String> {
        let rec = self
            .gateway
            .transport_controller()
            .trust_store()
            .promote(peer_id.trim(), now_timestamp())
            .map_err(|e| format!("failed promoting peer `{peer_id}`: {e}"))?;
        Ok(paired_peer_to_json(&rec))
    }

    /// Revokes a paired LAN peer immediately and purges its pinned identity (`FED-027`).
    pub fn lan_revoke_peer(&self, peer_id: &str) -> Result<Value, String> {
        let info = self
            .gateway
            .transport_controller()
            .revoke_lan_peer(peer_id.trim())
            .map_err(|e| format!("failed revoking peer `{peer_id}`: {e}"))?;
        Ok(json!({
            "revoked": true,
            "peerId": info.peer_id,
            "endpoint": info.endpoint.as_str(),
            "purgedFingerprint": info.purged_fingerprint.to_prefixed_string(),
        }))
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

    fn build_peer_context(
        &self,
        origin: TransportOrigin,
        peer_subject: &str,
        peer_uid: Option<u32>,
        idempotency_key: Option<&str>,
    ) -> Result<RequestContext, String> {
        let principal = Principal::new(peer_subject, PrincipalKind::Service, self.tenant.clone())
            .with_transport_origin(origin, peer_uid, None);
        let mut principal = principal;
        // Local peer callers intentionally exclude `admin:schema` and `tasks:decide`
        // so desktop_local Cedar policies (INV-05) and human approval gates hold strictly.
        principal.scopes = BTreeSet::from(["read:all".to_owned(), "mutate:run".to_owned()]);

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
        .map_err(|e| format!("failed to build peer GAP RequestContext: {}", e.message()))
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
        self.execute_with_context(ctx, DESKTOP_HUMAN_ID, req).await
    }

    /// Executes a GAP-QL document as a `PrincipalKind::Service` peer with server-stamped [`TransportOrigin`].
    pub async fn execute_as_peer(
        &self,
        req: GapExecuteRequest,
        origin: TransportOrigin,
        peer_subject: &str,
        peer_uid: Option<u32>,
    ) -> GapExecuteResponse {
        let ctx = match self.build_peer_context(
            origin,
            peer_subject,
            peer_uid,
            req.idempotency_key.as_deref(),
        ) {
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
        self.execute_with_context(ctx, peer_subject, req).await
    }

    async fn execute_with_context(
        &self,
        ctx: RequestContext,
        actor_id: &str,
        req: GapExecuteRequest,
    ) -> GapExecuteResponse {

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
                    actor_chain: vec![actor_id.to_owned()],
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
                        tasks(first: 100) {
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
                    || n.get("pendingApprovals")
                        .and_then(Value::as_array)
                        .is_some_and(|arr| !arr.is_empty())
                    || n.get("state").and_then(Value::as_str) == Some("INPUT_REQUIRED")
            })
            .cloned()
            .collect();

        json!({
            "pending": pending,
            "pendingCount": pending.len(),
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
            let response_cache_enabled =
                crate::commands::knowledge_bank::get_setting("gap_response_cache".to_owned())
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
            let router_config = crate::commands::knowledge_bank::get_setting("gap_router_config".to_owned())
                .await
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<GapRouterSettings>(&raw).ok())
                .and_then(|cfg| validate_router_settings(&cfg).ok())
                .unwrap_or_default();
            #[cfg(unix)]
            let local_ipc_enabled =
                crate::commands::knowledge_bank::get_setting("gap_local_ipc".to_owned())
                    .await
                    .ok()
                    .flatten()
                    .is_none_or(|v| !v.trim().eq_ignore_ascii_case("false"));
            #[cfg(unix)]
            let ngc_uds_enabled =
                crate::commands::knowledge_bank::get_setting("gap_ngc_uds".to_owned())
                    .await
                    .ok()
                    .flatten()
                    .is_none_or(|v| !v.trim().eq_ignore_ascii_case("false"));
            let http_server_enabled = crate::api_server::is_http_server_enabled().await;
            let a2a_enterprise_fleet =
                crate::commands::knowledge_bank::get_setting("gap_a2a_fleet_introspection".to_owned())
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
            let gw = Arc::new(
                ColimaGapGateway::build_with_all_options(
                    &base_dir,
                    &[("colima-api-client", token.as_str())],
                    peer_inbound,
                    response_cache_enabled,
                    None,
                    router_config,
                    a2a_enterprise_fleet,
                )
                .await?,
            );
            gw.bind_self();
            gw.set_persist_settings(true);
            gw.set_http_server_enabled(http_server_enabled);
            if !crate::path_util::is_test_environment() {
                if let Some(raw_browser) =
                    crate::commands::knowledge_bank::get_setting("gap_cua_browser_config".to_owned())
                        .await
                        .ok()
                        .flatten()
                {
                    if let Ok(input) = serde_json::from_str::<ConfigureBrowserCuaInput>(&raw_browser) {
                        if input.enabled {
                            if let Err(err) = gw.configure_browser_cua(input).await {
                                eprintln!("[colima-ui] warning: failed to restore browser CUA branch: {err}");
                            }
                        }
                    }
                }
                if let Some(raw_computer) =
                    crate::commands::knowledge_bank::get_setting("gap_cua_computer_config".to_owned())
                        .await
                        .ok()
                        .flatten()
                {
                    if let Ok(input) = serde_json::from_str::<ConfigureComputerCuaInput>(&raw_computer) {
                        if input.enabled {
                            if let Err(err) = gw.configure_computer_cua(input).await {
                                eprintln!("[colima-ui] warning: failed to restore computer CUA branch: {err}");
                            }
                        }
                    }
                }
            }
            #[cfg(unix)]
            if local_ipc_enabled && !crate::path_util::is_test_environment() && !is_headless_stdio_mode() {
                if let Err(err) = gw.enable_local_ipc(true, None).await {
                    eprintln!("[colima-ui] warning: failed to bind local_ipc hub.sock: {err}");
                }
            }
            #[cfg(unix)]
            if ngc_uds_enabled && !crate::path_util::is_test_environment() && !is_headless_stdio_mode() {
                if let Err(err) = gw.enable_ngc_peer_uds(true, None).await {
                    eprintln!("[colima-ui] warning: failed to bind NGC peer UDS colima-ui.sock: {err}");
                }
            }
            Ok(gw)
        })
        .await
        .cloned()
}

/// Returns the active gateway ONLY if already initialized (never spawns a gateway).
pub fn try_active_gateway() -> Option<Arc<ColimaGapGateway>> {
    if let Ok(guard) = test_override_lock().read() {
        if let Some(ref weak) = *guard {
            if let Some(arc) = weak.upgrade() {
                return Some(arc);
            }
        }
    }
    GLOBAL_GATEWAY.get().cloned()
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
    build_gateway_for_test_with_cache(dir, api_tokens, peer_inbound, false).await
}

/// Builds an isolated [`ColimaGapGateway`] rooted at `dir` with configurable `ResponseCache`.
pub async fn build_gateway_for_test_with_cache(
    dir: &Path,
    api_tokens: &[(&str, &str)],
    peer_inbound: bool,
    response_cache_enabled: bool,
) -> Result<Arc<ColimaGapGateway>, String> {
    crate::commands::knowledge_bank::init_knowledge_bank();
    let gw = Arc::new(
        ColimaGapGateway::build_with_options_and_cache(
            dir,
            api_tokens,
            peer_inbound,
            response_cache_enabled,
            Some("http://127.0.0.1:11420"),
        )
        .await?,
    );
    gw.bind_self();
    Ok(gw)
}

/// Builds an isolated [`ColimaGapGateway`] rooted at `dir` with `enterprise` A2A fleet introspection enabled.
pub async fn build_gateway_for_test_with_enterprise_fleet(
    dir: &Path,
    api_tokens: &[(&str, &str)],
) -> Result<Arc<ColimaGapGateway>, String> {
    crate::commands::knowledge_bank::init_knowledge_bank();
    let gw = Arc::new(
        ColimaGapGateway::build_with_all_options(
            dir,
            api_tokens,
            false,
            false,
            Some("http://127.0.0.1:11420"),
            GapRouterSettings::default(),
            true,
        )
        .await?,
    );
    gw.bind_self();
    Ok(gw)
}
