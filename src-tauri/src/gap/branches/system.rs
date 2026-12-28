//! `system` NGC branch (`TrustTier::T0`): System runtime discovery, capabilities,
//! settings & presets, diagnostics, telemetry, subscription, UI remote bridge,
//! and GAP gateway status / PQC receipts / four-eyes approvals.

use std::collections::HashMap;
use std::process::Command;

use gap_core::error::{NgcErrorCode, NgcErrorInfo};
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, Event, MutateRequest, MutateResponse, QueryRequest,
    QueryResponse, SideEffectHint, SubscribeRequest,
};
use serde_json::{Value, json};

use super::{
    BranchOpSpec, MutationCache, arg_bool, arg_opt_bool, arg_opt_str, arg_req_str, arg_str,
    arg_u64, arg_usize, arg_vec_str, build_describe_response, deserialize_input, extract_raw_map,
    normalize_branch_op, payload_map, query_one, resolve_topics, subscribe_sse_topics, to_ngc_err,
};
use crate::commands::{
    announcements, autostart, cli_install, colima, diagnostics, extensions, knowledge_bank,
    resolution, runtime, system, system_capabilities,
};
use crate::helpers::run_blocking;
use crate::{platform, pro, subscription, telemetry, tls_roots, ui_bridge};

pub(crate) const TYPES_SDL: &str = r#"
type SystemPayload {
  ok: Boolean!
  data: JSON
}

type SystemEvent {
  topic: String!
  data: JSON
}
"#;

pub(crate) const OPS: &[BranchOpSpec] = &[
    BranchOpSpec::query("systemCheck", "SystemPayload!", "Detect installed Colima, Docker, and Lima binaries and versions (cached)."),
    BranchOpSpec::query("colimaVersion", "SystemPayload!", "Return detected Colima CLI version."),
    BranchOpSpec::query("systemCapabilities", "SystemPayload!", "Probe available runtimes, CLIs, and system capabilities."),
    BranchOpSpec::query("engineResources", "SystemPayload!", "Inspect container engine CPU, memory, and disk usage."),
    BranchOpSpec::query("environmentResolutions", "SystemPayload!", "Inspect path/socket resolution provenance and launchd-vs-shell environment duality."),
    BranchOpSpec::query("hostSpecs", "SystemPayload!", "Detect host macOS/Linux CPU, RAM, disk, and Apple Silicon architecture."),
    BranchOpSpec::query("platform", "SystemPayload!", "Return OS and architecture platform metadata."),
    BranchOpSpec::query("homebrew", "SystemPayload!", "Detect Homebrew installation and version."),
    BranchOpSpec::query("checkTool", "SystemPayload!", "Check whether an allowlisted helper CLI (kubectl, kind, helm, krunkit, nerdctl, qemu-img) is installed.")
        .with_schema(r#"{"type":"object","properties":{"name":{"type":"string","enum":["kubectl","kind","helm","krunkit","nerdctl","qemu-img"]}},"required":["name"]}"#)
        .with_example("Check if kubectl is installed", "{ checkTool(input: { name: \"kubectl\" }) { ok data } }"),
    BranchOpSpec::query("runtimeInfo", "SystemPayload!", "Return active container runtime socket/binary info."),
    BranchOpSpec::query("appContext", "SystemPayload!", "Return bundled system prompt and Colima reference app context."),
    BranchOpSpec::query("readReference", "SystemPayload!", "Read a bounded bundled CLI reference markdown file by relative path."),
    BranchOpSpec::query("tlsTrustStatus", "SystemPayload!", "Inspect merged system + macOS Keychain TLS root certificate summary."),
    BranchOpSpec::query("autostartStatus", "SystemPayload!", "Check launchd/systemd login autostart status."),
    BranchOpSpec::query("diagnosticLogs", "SystemPayload!", "Collect Colima VM diagnostic logs for a profile."),
    BranchOpSpec::query("diagnosticBundle", "SystemPayload!", "Build redacted diagnostic bundle for bug reporting."),
    BranchOpSpec::query("announcements", "SystemPayload!", "Fetch release and security announcements feed."),
    BranchOpSpec::query("proStatus", "SystemPayload!", "Return ColimaUI edition and unlocked capabilities status."),
    BranchOpSpec::query("subscriptionState", "SystemPayload!", "Return current entitlement/subscription state."),
    BranchOpSpec::query("telemetryConsent", "SystemPayload!", "Inspect local telemetry consent state."),
    BranchOpSpec::query("telemetryShouldPrompt", "SystemPayload!", "Check if first-run telemetry consent prompt should be shown."),
    BranchOpSpec::query("telemetryPreview", "SystemPayload!", "Preview buffered telemetry events (never transmitted)."),
    BranchOpSpec::query("setting", "SystemPayload!", "Read one setting value by key (secret keys redacted)."),
    BranchOpSpec::query("allSettings", "SystemPayload!", "Read all application settings (secret keys redacted)."),
    BranchOpSpec::query("preset", "SystemPayload!", "Load a saved VM configuration preset by ID."),
    BranchOpSpec::query("allPresets", "SystemPayload!", "List all saved VM configuration presets."),
    BranchOpSpec::query("presetSnapshot", "SystemPayload!", "Load latest container snapshot for a preset and instance profile."),
    BranchOpSpec::query("allPresetSnapshots", "SystemPayload!", "List latest snapshots across presets for an instance profile."),
    BranchOpSpec::query("uiState", "SystemPayload!", "List valid UI pages and default A2A conversation session ID."),
    BranchOpSpec::query("gapStatus", "SystemPayload!", "Inspect EmbeddedGateway v2 generation, branches, ops, keys, receipts, and approvals."),
    BranchOpSpec::query("gapReceipts", "SystemPayload!", "List recent W3C VC v2.0 hybrid PQC execution receipts."),
    BranchOpSpec::query("gapApprovals", "SystemPayload!", "List pending and decided four-eyes approval items."),
    BranchOpSpec::query("gapPubkey", "SystemPayload!", "Export Ed25519 & ML-DSA-65 public keys and JWK Set."),
    BranchOpSpec::query("gapProvo", "SystemPayload!", "Export recent audit entries as W3C PROV-O JSON-LD."),
    BranchOpSpec::query("gapVerifyReceipt", "SystemPayload!", "Verify a W3C VC v2.0 receipt offline (Ed25519, ML-DSA-65, Merkle Anchor V2)."),
    BranchOpSpec::query("gapTransportStatus", "SystemPayload!", "Inspect active multi-mode transport listeners (local_ipc UDS, offline_lan PQC, http_server)."),
    BranchOpSpec::query("gapLanIdentity", "SystemPayload!", "Return this gateway's RFC 10073 hybrid ML-DSA-65 + Ed25519 LAN identity and fingerprint."),
    BranchOpSpec::query("gapLanPeers", "SystemPayload!", "List TOFU-paired offline LAN peers and trust tiers."),
    BranchOpSpec::query("gapCuaStatus", "SystemPayload!", "Inspect opt-in M19 Computer-Use (browser/computer) branch status and kill-switch state."),
    BranchOpSpec::query("gapRouterConfig", "SystemPayload!", "Inspect active System-1 Router v2 configuration (INV-15 env var names only)."),
    BranchOpSpec::query("checkReleaseUpdate", "SystemPayload!", "Check latest ColimaUI release on GitHub Releases API using merged TLS roots and SemVer comparison."),
    BranchOpSpec::query("cliInstallStatus", "SystemPayload!", "Inspect bundled `cui` CLI symlink status and AppTranslocation safety."),
    BranchOpSpec::query("extensionsList", "SystemPayload!", "List built-in and user declarative extension packs."),
    BranchOpSpec::query("extensionValidate", "SystemPayload!", "Validate a declarative YAML/JSON extension manifest without executing it."),
    BranchOpSpec::query("supervisorHealth", "SystemPayload!", "Inspect OTP supervision tree, profile actors, circuit breakers, and unified event ring metrics."),
    // Mutations
    BranchOpSpec::mutation("setSetting", SideEffectHint::SeNone, "SystemPayload!", "Persist an application setting key/value.")
        .with_schema(r#"{"type":"object","properties":{"key":{"type":"string"},"value":{"type":"string"}},"required":["key","value"]}"#)
        .with_example("Switch UI language to English", "{ setSetting(input: { key: \"app.language\", value: \"en\" }) { ok data } }"),
    BranchOpSpec::mutation("savePreset", SideEffectHint::SeNone, "SystemPayload!", "Create or update a named VM preset."),
    BranchOpSpec::mutation("deletePreset", SideEffectHint::SeIrreversible, "SystemPayload!", "Permanently delete a saved VM preset."),
    BranchOpSpec::mutation("savePresetSnapshot", SideEffectHint::SeNone, "SystemPayload!", "Save container snapshot for a preset/profile."),
    BranchOpSpec::mutation("setResourceSaver", SideEffectHint::SeNone, "SystemPayload!", "Configure idle VM Resource Saver daemon threshold."),
    BranchOpSpec::mutation("subscriptionStore", SideEffectHint::SeNone, "SystemPayload!", "Store verified entitlement token payload."),
    BranchOpSpec::mutation("subscriptionClear", SideEffectHint::SeNone, "SystemPayload!", "Clear stored subscription token cache."),
    BranchOpSpec::mutation("telemetrySetConsent", SideEffectHint::SeNone, "SystemPayload!", "Set opt-in telemetry consent decision."),
    BranchOpSpec::mutation("telemetryTrack", SideEffectHint::SeNone, "SystemPayload!", "Record closed-vocabulary local telemetry event when consented."),
    BranchOpSpec::mutation("uiNavigate", SideEffectHint::SeNone, "SystemPayload!", "Navigate live ColimaUI window/browser UI to a target page.")
        .desktop_local()
        .with_schema(r#"{"type":"object","properties":{"page":{"type":"string","enum":["dashboard","instances","environment","containers","images","volumes","networks","compose","topology","activity","security","kubernetes","linux-vms","models","terminal","sandboxes","settings","help"]}},"required":["page"]}"#)
        .with_example("Open Containers page", "mutation { uiNavigate(input: { page: \"containers\" }) { ok data } }"),
    BranchOpSpec::mutation("gapReloadBranch", SideEffectHint::SeNone, "SystemPayload!", "Hot-reload Kubernetes NGC branch without dropping pinned snapshots (INV-01)."),
    BranchOpSpec::mutation("gapSetTransportModes", SideEffectHint::SeNone, "SystemPayload!", "Hot-toggle local_ipc UDS, NGC peer UDS (~/.gap/run/colima-ui.sock), offline_lan PQC, and HTTP loopback settings.")
        .desktop_local()
        .with_schema(r#"{"type":"object","properties":{"localIpcEnabled":{"type":"boolean"},"localIpcSocket":{"type":"string"},"ngcUdsEnabled":{"type":"boolean"},"ngcUdsSocket":{"type":"string"},"httpServerEnabled":{"type":"boolean"},"offlineLanEnabled":{"type":"boolean"},"offlineLanListen":{"type":"string"},"offlineLanCidrs":{"type":"array","items":{"type":"string"}}}}"#),
    BranchOpSpec::mutation("gapAttachLocalPeer", SideEffectHint::SeNone, "SystemPayload!", "Hot-mount an external local unix:// or stdio:// NGC peer subgraph branch (defaults to T2).")
        .desktop_local()
        .with_schema(r#"{"type":"object","properties":{"branchId":{"type":"string"},"transport":{"type":"string","enum":["unix","stdio"]},"endpoint":{"type":"string"},"args":{"type":"array","items":{"type":"string"}},"sha256":{"type":"string"},"trustTier":{"type":"string","enum":["T2","T1"]},"idleTtlMs":{"type":"integer"}},"required":["branchId","transport","endpoint"]}"#)
        .with_example("Mount a local UDS peer subgraph", "mutation { gapAttachLocalPeer(input: { branchId: \"notes\", transport: \"unix\", endpoint: \"unix:///Users/you/.gap/run/notes.sock\" }) { ok data } }"),
    BranchOpSpec::mutation("gapDetachLocalPeer", SideEffectHint::SeNone, "SystemPayload!", "Detach an externally mounted local peer subgraph branch (core 8 branches protected).")
        .desktop_local()
        .with_schema(r#"{"type":"object","properties":{"branchId":{"type":"string"}},"required":["branchId"]}"#),
    BranchOpSpec::mutation("gapSetPeerInbound", SideEffectHint::SeNone, "SystemPayload!", "Persist opt-in /gap/ngc/v1/* subgraph federation setting.")
        .desktop_local()
        .with_schema(r#"{"type":"object","properties":{"enabled":{"type":"boolean"}},"required":["enabled"]}"#),
    BranchOpSpec::mutation("gapSetResponseCache", SideEffectHint::SeNone, "SystemPayload!", "Persist opt-in Cedar-scoped Moka ResponseCache setting.")
        .with_schema(r#"{"type":"object","properties":{"enabled":{"type":"boolean"}},"required":["enabled"]}"#),
    BranchOpSpec::mutation("gapLanIssueQr", SideEffectHint::SeNone, "SystemPayload!", "Issue a signed gap-pair://v1/... QR pairing URI targeting a peer hybrid public key.")
        .desktop_local(),
    BranchOpSpec::mutation("gapLanAcceptQr", SideEffectHint::SeNone, "SystemPayload!", "Verify and accept a signed gap-pair://v1/... QR pairing URI (defaults peer to T2).")
        .desktop_local(),
    BranchOpSpec::mutation("gapLanPromotePeer", SideEffectHint::SeNone, "SystemPayload!", "Promote a paired TOFU LAN peer from T2 quarantine to T1.")
        .desktop_local()
        .with_schema(r#"{"type":"object","properties":{"peerId":{"type":"string"}},"required":["peerId"]}"#),
    BranchOpSpec::mutation("gapLanRevokePeer", SideEffectHint::SeNone, "SystemPayload!", "Revoke a paired LAN peer and purge its pinned hybrid fingerprint.")
        .desktop_local()
        .with_schema(r#"{"type":"object","properties":{"peerId":{"type":"string"}},"required":["peerId"]}"#),
    BranchOpSpec::mutation("gapConfigureBrowserCua", SideEffectHint::SeReversible, "SystemPayload!", "Configure and hot-mount or unmount the M19 browser CUA branch at TrustTier T2.")
        .desktop_local(),
    BranchOpSpec::mutation("gapConfigureComputerCua", SideEffectHint::SeReversible, "SystemPayload!", "Configure and hot-mount or unmount the M19 computer CUA branch at TrustTier T2.")
        .desktop_local(),
    BranchOpSpec::mutation("gapTriggerCuaKillSwitch", SideEffectHint::SeNone, "SystemPayload!", "Trip the emergency cooperative CUA kill switch for browser, computer, or all.")
        .with_schema(r#"{"type":"object","properties":{"target":{"type":"string","enum":["browser","computer","all"]}},"required":["target"]}"#)
        .with_example("Trip all CUA kill switches", "mutation { gapTriggerCuaKillSwitch(input: { target: \"all\" }) { ok data } }"),
    BranchOpSpec::mutation("gapSetRouterConfig", SideEffectHint::SeNone, "SystemPayload!", "Validate and persist System-1 Router v2 settings using env var names only (INV-15).")
        .with_schema(r#"{"type":"object","properties":{"provider":{"type":"string","enum":["auto","ollama","local","laya_candle","laya_serve","jev","jev_lts","gemini_decision_1","gemini_decisions","receptron_laya","http_sidecar"]},"pqcTlsMode":{"type":"string","enum":["hybrid_preferred","hybrid_strict","classical_only"]},"endpoint":{"type":"string"},"model":{"type":"string"},"apiKeyEnv":{"type":"string"},"timeoutMs":{"type":"integer"}},"required":["provider"]}"#)
        .with_example("Switch System-1 router to auto", "mutation { gapSetRouterConfig(input: { provider: \"auto\" }) { ok data } }"),
    BranchOpSpec::mutation("gapUnregisterBranch", SideEffectHint::SeNone, "SystemPayload!", "Unregister an optional dynamic CUA branch (browser or computer).")
        .desktop_local()
        .with_schema(r#"{"type":"object","properties":{"branch":{"type":"string","enum":["browser","computer"]}},"required":["branch"]}"#),
    BranchOpSpec::mutation("cliInstall", SideEffectHint::SeNone, "SystemPayload!", "Install or update the bundled `cui` CLI symlink onto PATH safely.")
        .desktop_local(),
    BranchOpSpec::mutation("extensionInstall", SideEffectHint::SeNone, "SystemPayload!", "Validate and persist a user declarative extension manifest."),
    BranchOpSpec::mutation("extensionSetEnabled", SideEffectHint::SeNone, "SystemPayload!", "Enable or disable a declarative extension pack."),
    BranchOpSpec::mutation("extensionRemove", SideEffectHint::SeIrreversible, "SystemPayload!", "Remove a user-installed declarative extension pack."),
    BranchOpSpec::mutation("extensionRunAction", SideEffectHint::SeNone, "SystemPayload!", "Execute a declared safe extension action through GraphProtocol.")
        .with_schema(r#"{"type":"object","properties":{"extensionId":{"type":"string"},"actionId":{"type":"string"},"input":{"type":"object"}},"required":["extensionId","actionId"]}"#),
    // Subscription
    BranchOpSpec::subscription("uiEvents", "(topics: [String!])", "SystemEvent!", "Stream UI remote navigation and agent turn events."),
];

#[derive(Debug, Default)]
pub struct SystemConnector {
    cache: MutationCache,
    gateway: crate::gap::GatewayRef,
}

impl SystemConnector {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn with_gateway_ref(gateway: crate::gap::GatewayRef) -> Self {
        Self {
            cache: MutationCache::default(),
            gateway,
        }
    }
}

fn redact_settings_map(settings: HashMap<String, String>) -> Value {
    let mut obj = serde_json::Map::new();
    for (k, v) in settings {
        let safe = if knowledge_bank::is_secret_setting_key(&k) && !v.is_empty() {
            "[REDACTED]".to_owned()
        } else {
            v
        };
        obj.insert(k, Value::String(safe));
    }
    Value::Object(obj)
}

impl Connector for SystemConnector {
    async fn describe(&self, req: DescribeRequest, _scope: CallScope) -> NgcResult<DescribeResponse> {
        Ok(build_describe_response(
            &req,
            "system",
            TYPES_SDL,
            OPS,
            &["SystemInfo", "HostSpecs", "Setting", "Preset", "GatewayStatus", "Receipt"],
            &["HAS_CAPABILITY", "CONFIGURED_BY", "VERIFIED_BY"],
            "System diagnostics, settings, presets, TLS, UI bridge & GAP status",
        ))
    }

    async fn query(&self, req: QueryRequest, _scope: CallScope) -> NgcResult<BoxStream<QueryResponse>> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let op = normalize_branch_op("system", &req.operation);
        let data: Value = match op {
            "systemCheck" => serde_json::to_value(system::get_cached_system_info().await)
                .map_err(to_ngc_err)?,
            "colimaVersion" => Value::String(system::get_cached_system_info().await.colima_version),
            "systemCapabilities" => serde_json::to_value(
                system_capabilities::get_system_capabilities()
                    .await
                    .map_err(to_ngc_err)?,
            )
            .map_err(to_ngc_err)?,
            "engineResources" => serde_json::to_value(
                crate::commands::engine_resources::engine_resources()
                    .await
                    .map_err(to_ngc_err)?,
            )
            .map_err(to_ngc_err)?,
            "environmentResolutions" => {
                serde_json::to_value(resolution::get_environment_resolutions()).map_err(to_ngc_err)?
            }
            "hostSpecs" => {
                let specs = run_blocking(|| Ok(system::detect_host_specs()))
                    .await
                    .map_err(to_ngc_err)?;
                serde_json::to_value(specs).map_err(to_ngc_err)?
            }
            "platform" => {
                let info = run_blocking(|| Ok(platform::detect_platform()))
                    .await
                    .map_err(to_ngc_err)?;
                serde_json::to_value(info).map_err(to_ngc_err)?
            }
            "homebrew" => {
                let hb = run_blocking(|| Ok(system::homebrew_status_blocking()))
                    .await
                    .map_err(to_ngc_err)?;
                serde_json::to_value(hb).map_err(to_ngc_err)?
            }
            "checkTool" => {
                let name = arg_req_str(&raw, &["name"], "name")?;
                let allowed = ["kubectl", "kind", "helm", "krunkit", "nerdctl", "qemu-img"];
                if !allowed.contains(&name.as_str()) {
                    return Err(NgcErrorInfo::new(
                        NgcErrorCode::InvalidArgument,
                        format!("Unknown tool: {name}"),
                    ));
                }
                run_blocking(move || {
                    let resolved = crate::path_util::resolve_binary(&name);
                    let mut cmd = Command::new(&resolved);
                    if name == "kubectl" {
                        cmd.args(["version", "--client"]);
                    } else {
                        cmd.arg("version");
                    }
                    crate::path_util::apply_path_to_cmd(&mut cmd);
                    match cmd.output() {
                        Ok(o) if o.status.success() => {
                            let ver = String::from_utf8_lossy(&o.stdout)
                                .lines()
                                .next()
                                .unwrap_or("")
                                .trim()
                                .to_owned();
                            Ok(json!({ "installed": true, "version": ver }))
                        }
                        Ok(o) => {
                            let mut cmd2 = Command::new(&resolved);
                            cmd2.arg("--version");
                            crate::path_util::apply_path_to_cmd(&mut cmd2);
                            match cmd2.output() {
                                Ok(o2) if o2.status.success() => {
                                    let ver = String::from_utf8_lossy(&o2.stdout)
                                        .lines()
                                        .next()
                                        .unwrap_or("")
                                        .trim()
                                        .to_owned();
                                    Ok(json!({ "installed": true, "version": ver }))
                                }
                                _ => {
                                    let stderr = String::from_utf8_lossy(&o.stderr);
                                    Ok(json!({
                                        "installed": true,
                                        "version": stderr.lines().next().unwrap_or("").trim()
                                    }))
                                }
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            Ok(json!({ "installed": false, "version": "" }))
                        }
                        Err(e) => Err(format!("Failed to check {name}: {e}")),
                    }
                })
                .await
                .map_err(to_ngc_err)?
            }
            "runtimeInfo" => Value::String(runtime::get_runtime_info().await.map_err(to_ngc_err)?),
            "appContext" => Value::String(system::get_app_context_auto()),
            "readReference" => {
                let path = arg_req_str(&raw, &["path", "relPath", "rel_path"], "path")?;
                Value::String(system::read_reference_auto(&path).map_err(to_ngc_err)?)
            }
            "tlsTrustStatus" => serde_json::to_value(
                tls_roots::get_tls_trust_status().await.map_err(to_ngc_err)?,
            )
            .map_err(to_ngc_err)?,
            "autostartStatus" => {
                let st = run_blocking(|| Ok(autostart::autostart_status_blocking()))
                    .await
                    .map_err(to_ngc_err)?;
                serde_json::to_value(st).map_err(to_ngc_err)?
            }
            "diagnosticLogs" => {
                let profile = arg_str(&raw, &["profile"], "default");
                Value::String(colima::collect_diagnostic_logs(profile).await.map_err(to_ngc_err)?)
            }
            "diagnosticBundle" => {
                let error = arg_opt_str(&raw, &["error"]).map(str::to_owned);
                let container_id = arg_opt_str(&raw, &["containerId", "container_id"]).map(str::to_owned);
                let log_lines = arg_u64(&raw, &["logLines", "log_lines"]).and_then(|n| u32::try_from(n).ok());
                serde_json::to_value(diagnostics::build_bundle(error, container_id, log_lines).await)
                    .map_err(to_ngc_err)?
            }
            "announcements" => serde_json::to_value(
                announcements::announcements_fetch().await.map_err(to_ngc_err)?,
            )
            .map_err(to_ngc_err)?,
            "proStatus" => serde_json::to_value(pro::pro_status().await).map_err(to_ngc_err)?,
            "subscriptionState" => {
                let user_id = arg_opt_str(&raw, &["userId", "user_id"]).map(str::to_owned);
                serde_json::to_value(subscription::subscription_state(user_id).await)
                    .map_err(to_ngc_err)?
            }
            "telemetryConsent" => {
                serde_json::to_value(telemetry::telemetry_consent().await).map_err(to_ngc_err)?
            }
            "telemetryShouldPrompt" => Value::Bool(telemetry::telemetry_should_prompt().await),
            "telemetryPreview" => {
                serde_json::to_value(telemetry::telemetry_preview().await).map_err(to_ngc_err)?
            }
            "setting" => {
                let key = arg_req_str(&raw, &["key"], "key")?;
                match knowledge_bank::get_setting(key.clone()).await.map_err(to_ngc_err)? {
                    Some(v) => {
                        let safe = if knowledge_bank::is_secret_setting_key(&key) && !v.is_empty() {
                            "[REDACTED]".to_owned()
                        } else {
                            v
                        };
                        Value::String(safe)
                    }
                    None => Value::Null,
                }
            }
            "allSettings" => {
                redact_settings_map(knowledge_bank::get_all_settings().await.map_err(to_ngc_err)?)
            }
            "preset" => {
                let id = arg_req_str(&raw, &["id", "name"], "id")?;
                serde_json::to_value(knowledge_bank::get_preset(id).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "allPresets" => {
                serde_json::to_value(knowledge_bank::get_all_presets().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "presetSnapshot" => {
                let preset_id = arg_req_str(&raw, &["presetId", "preset_id"], "presetId")?;
                let profile = arg_str(&raw, &["instanceProfile", "instance_profile", "profile"], "default");
                serde_json::to_value(
                    knowledge_bank::load_preset_snapshot(preset_id, profile)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "allPresetSnapshots" => {
                let profile = arg_str(&raw, &["instanceProfile", "instance_profile", "profile"], "default");
                serde_json::to_value(
                    knowledge_bank::list_all_preset_snapshots(profile)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "uiState" => json!({
                "valid_pages": ui_bridge::VALID_UI_PAGES,
                "a2a_default_session_id": crate::commands::ai_chat::A2A_DEFAULT_CONVERSATION_ID,
            }),
            "gapStatus" => {
                let gw = self.gateway.resolve_async().await.map_err(to_ngc_err)?;
                serde_json::to_value(gw.status_summary()).map_err(to_ngc_err)?
            }
            "gapReceipts" => {
                let limit = arg_usize(&raw, &["limit"]).unwrap_or(20).clamp(1, 200);
                let gw = self.gateway.resolve_async().await.map_err(to_ngc_err)?;
                serde_json::to_value(gw.receipts.list_receipts(limit).map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "gapApprovals" => {
                let gw = self.gateway.resolve_async().await.map_err(to_ngc_err)?;
                serde_json::to_value(gw.list_approvals().await).map_err(to_ngc_err)?
            }
            "gapPubkey" => {
                let gw = self.gateway.resolve_async().await.map_err(to_ngc_err)?;
                serde_json::to_value(gw.receipts.export_pubkeys()).map_err(to_ngc_err)?
            }
            "gapProvo" => {
                let limit = arg_usize(&raw, &["limit"]).unwrap_or(20).clamp(1, 200);
                let gw = self.gateway.resolve_async().await.map_err(to_ngc_err)?;
                gw.receipts.export_provo_jsonld(limit).map_err(to_ngc_err)?
            }
            "gapVerifyReceipt" => {
                let receipt_json = arg_req_str(&raw, &["receiptJson", "receipt_json"], "receiptJson")?;
                let require_pqc = arg_bool(&raw, &["requirePqc", "require_pqc"], false);
                let expected = arg_opt_str(&raw, &["expectedPolicyVersion", "expected_policy_version"])
                    .map(str::to_owned);
                let gw = self.gateway.resolve_async().await.map_err(to_ngc_err)?;
                serde_json::to_value(gw.receipts.verify_receipt_json(
                    &receipt_json,
                    require_pqc,
                    expected.as_deref(),
                ))
                .map_err(to_ngc_err)?
            }
            "gapTransportStatus" => {
                let gw = self.gateway.resolve_async().await.map_err(to_ngc_err)?;
                serde_json::to_value(gw.transport_modes_status()).map_err(to_ngc_err)?
            }
            "gapLanIdentity" => {
                let gw = self.gateway.resolve_async().await.map_err(to_ngc_err)?;
                gw.lan_identity_summary().map_err(to_ngc_err)?
            }
            "gapLanPeers" => {
                let gw = self.gateway.resolve_async().await.map_err(to_ngc_err)?;
                gw.lan_list_peers()
            }
            "gapCuaStatus" => {
                let gw = self.gateway.resolve_async().await.map_err(to_ngc_err)?;
                serde_json::to_value(gw.cua_status()).map_err(to_ngc_err)?
            }
            "gapRouterConfig" => {
                let gw = self.gateway.resolve_async().await.map_err(to_ngc_err)?;
                serde_json::to_value(gw.router_status()).map_err(to_ngc_err)?
            }
            "checkReleaseUpdate" => serde_json::to_value(
                system::check_github_release_update()
                    .await
                    .map_err(to_ngc_err)?,
            )
            .map_err(to_ngc_err)?,
            "cliInstallStatus" => serde_json::to_value(
                run_blocking(cli_install::cli_install_status)
                    .await
                    .map_err(to_ngc_err)?,
            )
            .map_err(to_ngc_err)?,
            "extensionsList" => serde_json::to_value(
                run_blocking(|| Ok(extensions::extensions_list()))
                    .await
                    .map_err(to_ngc_err)?,
            )
            .map_err(to_ngc_err)?,
            "extensionValidate" => {
                let raw_manifest = arg_req_str(&raw, &["manifest", "raw", "yaml", "json"], "manifest")?;
                serde_json::to_value(extensions::extension_validate(&raw_manifest))
                    .map_err(to_ngc_err)?
            }
            "supervisorHealth" => json!({
                "supervisor": crate::supervisor::snapshot_json(),
                "profileActors": crate::profile_actor::active_profile_states(),
                "circuitBreakers": crate::circuit_guard::snapshot_json(),
                "eventRing": crate::event_ring::stats_json(),
            }),
            other => {
                let _ = arg_vec_str(&raw, &["_"]);
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("Unknown system query operation: {other}"),
                ));
            }
        };
        Ok(query_one(payload_map(data)?))
    }

    async fn mutate(&self, req: MutateRequest, _scope: CallScope) -> NgcResult<MutateResponse> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let raw_owned = raw.clone();
        let op = normalize_branch_op("system", &req.operation).to_owned();
        let gw_ref = self.gateway.clone();

        self.cache
            .run_idempotent("system", &req, &raw, move || async move {
                let raw = raw_owned;
                let data: Value = match op.as_str() {
                    "setSetting" => {
                        let key = arg_req_str(&raw, &["key"], "key")?;
                        let value = arg_opt_str(&raw, &["value"]).unwrap_or("").to_owned();
                        Value::String(knowledge_bank::set_setting(key, value).await.map_err(to_ngc_err)?)
                    }
                    "savePreset" => {
                        let id = arg_req_str(&raw, &["id", "name"], "id")?;
                        let config_json = arg_opt_str(&raw, &["configJson", "config_json", "config"])
                            .map_or_else(
                                || raw.get("config").map_or_else(String::new, |v| v.to_string()),
                                str::to_owned,
                            );
                        Value::String(knowledge_bank::save_preset(id, config_json).await.map_err(to_ngc_err)?)
                    }
                    "deletePreset" => {
                        let id = arg_req_str(&raw, &["id", "name"], "id")?;
                        Value::String(knowledge_bank::delete_preset(id).await.map_err(to_ngc_err)?)
                    }
                    "savePresetSnapshot" => {
                        let preset_id = arg_req_str(&raw, &["presetId", "preset_id"], "presetId")?;
                        let profile = arg_str(&raw, &["instanceProfile", "instance_profile", "profile"], "default");
                        let containers_json = arg_opt_str(&raw, &["containersJson", "containers_json"])
                            .unwrap_or("[]")
                            .to_owned();
                        let manual = arg_bool(&raw, &["isManualOverride", "is_manual_override"], false);
                        Value::String(
                            knowledge_bank::save_preset_snapshot(
                                preset_id,
                                profile,
                                containers_json,
                                manual,
                            )
                            .await
                            .map_err(to_ngc_err)?,
                        )
                    }
                    "setResourceSaver" => {
                        let enabled = arg_bool(&raw, &["enabled"], false);
                        let threshold = arg_u64(&raw, &["threshold"]).unwrap_or(15);
                        Value::String(
                            system::set_resource_saver_shared(enabled, threshold)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "subscriptionStore" => {
                        let payload: subscription::EntitlementPayload = deserialize_input(&raw)?;
                        serde_json::to_value(
                            subscription::subscription_store(payload)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "subscriptionClear" => serde_json::to_value(
                        subscription::subscription_clear().await.map_err(to_ngc_err)?,
                    )
                    .map_err(to_ngc_err)?,
                    "telemetrySetConsent" => {
                        let granted = arg_bool(&raw, &["granted"], false);
                        telemetry::telemetry_set_consent(granted)
                            .await
                            .map_err(to_ngc_err)?;
                        Value::String("saved".to_owned())
                    }
                    "telemetryTrack" => {
                        let kind = arg_str(&raw, &["kind", "event"], "feature_used");
                        match kind.as_str() {
                            "pro_gate_reached" => {
                                let cap: telemetry::events::GatedCapability = serde_json::from_value(
                                    raw.get("capability")
                                        .or_else(|| raw.get("input").and_then(|i| i.get("capability")))
                                        .cloned()
                                        .unwrap_or(Value::Null),
                                )
                                .map_err(to_ngc_err)?;
                                telemetry::telemetry_pro_gate_reached(cap).await;
                            }
                            "checkout_opened" => {
                                telemetry::telemetry_checkout_opened().await;
                            }
                            _ => {
                                let feat: telemetry::events::Feature = serde_json::from_value(
                                    raw.get("feature")
                                        .or_else(|| raw.get("input").and_then(|i| i.get("feature")))
                                        .cloned()
                                        .unwrap_or(Value::Null),
                                )
                                .map_err(to_ngc_err)?;
                                telemetry::telemetry_feature_used(feat).await;
                            }
                        }
                        Value::Bool(true)
                    }
                    "uiNavigate" => {
                        let page = arg_req_str(&raw, &["page"], "page")?;
                        let section = arg_opt_str(&raw, &["section"]);
                        let toast = arg_opt_str(&raw, &["toast", "message"]);
                        ui_bridge::emit_ui_navigate(&page, section, toast).map_err(to_ngc_err)?
                    }
                    "gapReloadBranch" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let generation = gw.hot_reload_k8s_branch().await.map_err(to_ngc_err)?;
                        json!({ "reloaded": "k8s", "snapshotGeneration": generation })
                    }
                    "gapSetTransportModes" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let local_ipc_enabled = arg_opt_bool(&raw, &["localIpcEnabled", "local_ipc_enabled", "localIpc"]);
                        let local_ipc_socket = arg_opt_str(&raw, &["localIpcSocket", "local_ipc_socket"]).map(str::to_owned);
                        let ngc_uds_enabled = arg_opt_bool(&raw, &["ngcUdsEnabled", "ngc_uds_enabled", "ngcUds"]);
                        let ngc_uds_socket = arg_opt_str(&raw, &["ngcUdsSocket", "ngc_uds_socket"]).map(str::to_owned);
                        let http_server_enabled = arg_opt_bool(&raw, &["httpServerEnabled", "http_server_enabled", "httpServer"]);
                        let offline_lan_enabled = arg_opt_bool(&raw, &["offlineLanEnabled", "offline_lan_enabled", "offlineLan"]);
                        let offline_lan_listen = arg_opt_str(&raw, &["offlineLanListen", "offline_lan_listen"]).map(str::to_owned);
                        let cidrs_raw = arg_vec_str(&raw, &["offlineLanCidrs", "offline_lan_cidrs", "lanAllowCidrs", "lan_allow_cidrs"]);
                        let offline_lan_cidrs = if cidrs_raw.is_empty()
                            && raw.get("offlineLanCidrs").is_none()
                            && raw.get("offline_lan_cidrs").is_none()
                            && raw.get("input").and_then(|i| i.get("offlineLanCidrs")).is_none()
                        {
                            None
                        } else {
                            Some(cidrs_raw)
                        };
                        if let Some(ipc_on) = local_ipc_enabled {
                            if gw.persists_settings() {
                                let _ = knowledge_bank::set_setting(
                                    "gap_local_ipc".to_owned(),
                                    if ipc_on { "true" } else { "false" }.to_owned(),
                                )
                                .await;
                            }
                        }
                        if let Some(uds_on) = ngc_uds_enabled {
                            if gw.persists_settings() {
                                let _ = knowledge_bank::set_setting(
                                    "gap_ngc_uds".to_owned(),
                                    if uds_on { "true" } else { "false" }.to_owned(),
                                )
                                .await;
                            }
                            let sock_override = ngc_uds_socket
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(std::path::PathBuf::from);
                            let _ = gw
                                .enable_ngc_peer_uds(uds_on, sock_override)
                                .await
                                .map_err(to_ngc_err)?;
                        }
                        let mut restart_required = false;
                        if let Some(http_on) = http_server_enabled {
                            if gw.persists_settings() {
                                let _ = knowledge_bank::set_setting(
                                    "gap_http_server".to_owned(),
                                    if http_on { "true" } else { "false" }.to_owned(),
                                )
                                .await
                                .map_err(to_ngc_err)?;
                            }
                            gw.set_http_server_enabled(http_on);
                            restart_required = true;
                        }
                        let snapshot = gw
                            .set_transport_modes(
                                local_ipc_enabled,
                                local_ipc_socket,
                                offline_lan_enabled,
                                offline_lan_listen,
                                offline_lan_cidrs,
                            )
                            .await
                            .map_err(to_ngc_err)?;
                        let mut out = serde_json::to_value(snapshot)
                            .map_err(to_ngc_err)?
                            .as_object()
                            .cloned()
                            .unwrap_or_default();
                        let sub = gw.subgraph_summary();
                        out.insert(
                            "ngcPeerUds".to_owned(),
                            serde_json::to_value(&sub).map_err(to_ngc_err)?,
                        );
                        out.insert(
                            "httpServerEnabled".to_owned(),
                            Value::Bool(sub.http_server_enabled),
                        );
                        out.insert("restartRequired".to_owned(), Value::Bool(restart_required));
                        Value::Object(out)
                    }
                    "gapAttachLocalPeer" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let input = crate::gap::AttachLocalPeerInput {
                            branch_id: arg_req_str(&raw, &["branchId", "branch_id", "id"], "branchId")?,
                            transport: arg_req_str(&raw, &["transport"], "transport")?,
                            endpoint: arg_req_str(&raw, &["endpoint"], "endpoint")?,
                            args: arg_vec_str(&raw, &["args"]),
                            sha256: arg_opt_str(&raw, &["sha256"]).map(str::to_owned),
                            trust_tier: arg_opt_str(&raw, &["trustTier", "trust_tier", "trust"])
                                .map(str::to_owned),
                            idle_ttl_ms: arg_u64(&raw, &["idleTtlMs", "idle_ttl_ms"]),
                        };
                        gw.attach_local_peer(input).await.map_err(to_ngc_err)?
                    }
                    "gapDetachLocalPeer" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let branch_id =
                            arg_req_str(&raw, &["branchId", "branch_id", "id"], "branchId")?;
                        let gen = gw.detach_local_peer(&branch_id).await.map_err(to_ngc_err)?;
                        json!({ "detached": branch_id, "snapshotGeneration": gen })
                    }
                    "gapSetPeerInbound" => {
                        let enabled = arg_bool(&raw, &["enabled"], false);
                        let _ = knowledge_bank::set_setting(
                            "gap_peer_inbound".to_owned(),
                            if enabled { "true" } else { "false" }.to_owned(),
                        )
                        .await
                        .map_err(to_ngc_err)?;
                        json!({ "peerInbound": enabled, "restartRequired": true })
                    }
                    "gapSetResponseCache" => {
                        let enabled = arg_bool(&raw, &["enabled"], false);
                        let _ = knowledge_bank::set_setting(
                            "gap_response_cache".to_owned(),
                            if enabled { "true" } else { "false" }.to_owned(),
                        )
                        .await
                        .map_err(to_ngc_err)?;
                        json!({ "responseCacheEnabled": enabled, "restartRequired": true })
                    }
                    "gapLanIssueQr" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let endpoint = arg_req_str(&raw, &["endpoint"], "endpoint")?;
                        let target_pk = arg_req_str(&raw, &["targetPublicKey", "target_public_key"], "targetPublicKey")?;
                        let ttl_ms = arg_u64(&raw, &["ttlMs", "ttl_ms"]).unwrap_or(300_000) as i64;
                        gw.lan_issue_qr(&endpoint, &target_pk, ttl_ms).map_err(to_ngc_err)?
                    }
                    "gapLanAcceptQr" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let qr_uri = arg_req_str(&raw, &["qrUri", "qr_uri"], "qrUri")?;
                        let pinned_ip = arg_opt_str(&raw, &["pinnedIp", "pinned_ip"]);
                        gw.lan_accept_qr(&qr_uri, pinned_ip).map_err(to_ngc_err)?
                    }
                    "gapLanPromotePeer" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let peer_id = arg_req_str(&raw, &["peerId", "peer_id"], "peerId")?;
                        gw.lan_promote_peer(&peer_id).map_err(to_ngc_err)?
                    }
                    "gapLanRevokePeer" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let peer_id = arg_req_str(&raw, &["peerId", "peer_id"], "peerId")?;
                        gw.lan_revoke_peer(&peer_id).map_err(to_ngc_err)?
                    }
                    "gapConfigureBrowserCua" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let input = crate::gap::ConfigureBrowserCuaInput {
                            enabled: arg_bool(&raw, &["enabled"], false),
                            cdp_endpoint: arg_opt_str(&raw, &["cdpEndpoint", "cdp_endpoint"]).map(str::to_owned),
                            allowed_hosts: arg_vec_str(&raw, &["allowedHosts", "allowed_hosts"]),
                            webmcp_enabled: arg_bool(&raw, &["webmcpEnabled", "webmcp_enabled"], true),
                            allow_screenshots: arg_bool(&raw, &["allowScreenshots", "allow_screenshots"], false),
                            allow_set_of_mark: arg_bool(&raw, &["allowSetOfMark", "allow_set_of_mark"], false),
                            max_actions_per_session: arg_u64(&raw, &["maxActionsPerSession", "max_actions_per_session"]).map(|n| n as u32),
                            session_timeout_ms: arg_u64(&raw, &["sessionTimeoutMs", "session_timeout_ms"]).map(|n| n as u32),
                            max_screenshot_bytes: arg_u64(&raw, &["maxScreenshotBytes", "max_screenshot_bytes"]).map(|n| n as u32),
                        };
                        let status = gw.configure_browser_cua(input).await.map_err(to_ngc_err)?;
                        serde_json::to_value(status).map_err(to_ngc_err)?
                    }
                    "gapConfigureComputerCua" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let input = crate::gap::ConfigureComputerCuaInput {
                            enabled: arg_bool(&raw, &["enabled"], false),
                            isolation: arg_opt_str(&raw, &["isolation"]).map(str::to_owned),
                            driver: arg_opt_str(&raw, &["driver"]).map(str::to_owned),
                            allow_local_desktop: arg_bool(&raw, &["allowLocalDesktop", "allow_local_desktop"], false),
                            allowed_apps: arg_vec_str(&raw, &["allowedApps", "allowed_apps"]),
                            allow_screenshots: arg_bool(&raw, &["allowScreenshots", "allow_screenshots"], false),
                            allow_set_of_mark: arg_bool(&raw, &["allowSetOfMark", "allow_set_of_mark"], false),
                            max_actions_per_session: arg_u64(&raw, &["maxActionsPerSession", "max_actions_per_session"]).map(|n| n as u32),
                            session_timeout_ms: arg_u64(&raw, &["sessionTimeoutMs", "session_timeout_ms"]).map(|n| n as u32),
                            max_screenshot_bytes: arg_u64(&raw, &["maxScreenshotBytes", "max_screenshot_bytes"]).map(|n| n as u32),
                        };
                        let status = gw.configure_computer_cua(input).await.map_err(to_ngc_err)?;
                        serde_json::to_value(status).map_err(to_ngc_err)?
                    }
                    "gapTriggerCuaKillSwitch" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let target = arg_opt_str(&raw, &["target"]).unwrap_or("all");
                        let unregister = arg_bool(&raw, &["unregister"], true);
                        let status = gw
                            .trigger_cua_kill_switch(target, unregister)
                            .await
                            .map_err(to_ngc_err)?;
                        serde_json::to_value(status).map_err(to_ngc_err)?
                    }
                    "gapSetRouterConfig" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let min_confidence = raw
                            .get("minConfidence")
                            .or_else(|| raw.get("min_confidence"))
                            .or_else(|| raw.get("input").and_then(|i| i.get("minConfidence").or_else(|| i.get("min_confidence"))))
                            .and_then(Value::as_f64);
                        let max_len = arg_u64(&raw, &["maxLen", "max_len"]).map(|n| n as usize);
                        let settings = crate::gap::GapRouterSettings {
                            provider: arg_opt_str(&raw, &["provider"]).unwrap_or("local").to_owned(),
                            endpoint: arg_opt_str(&raw, &["endpoint"]).map(str::to_owned),
                            model: arg_opt_str(&raw, &["model"]).map(str::to_owned),
                            api_key_env: arg_opt_str(&raw, &["apiKeyEnv", "api_key_env"]).map(str::to_owned),
                            pqc_tls_mode: arg_opt_str(&raw, &["pqcTlsMode", "pqc_tls_mode"])
                                .unwrap_or("hybrid_preferred")
                                .to_owned(),
                            timeout_ms: arg_u64(&raw, &["timeoutMs", "timeout_ms"]).unwrap_or(400),
                            min_confidence,
                            max_len,
                        };
                        let router = gw.set_router_config(settings).await.map_err(to_ngc_err)?;
                        json!({ "router": router, "restartRequired": false, "appliedLive": true })
                    }
                    "gapUnregisterBranch" => {
                        let gw = gw_ref.resolve_async().await.map_err(to_ngc_err)?;
                        let branch_id = arg_req_str(&raw, &["branchId", "branch_id"], "branchId")?;
                        let generation = gw
                            .unregister_dynamic_branch(&branch_id)
                            .await
                            .map_err(to_ngc_err)?;
                        json!({ "unregistered": branch_id, "snapshotGeneration": generation })
                    }
                    "cliInstall" => serde_json::to_value(
                        run_blocking(cli_install::cli_install)
                            .await
                            .map_err(to_ngc_err)?,
                    )
                    .map_err(to_ngc_err)?,
                    "extensionInstall" => {
                        let raw_manifest =
                            arg_req_str(&raw, &["manifest", "raw", "yaml", "json"], "manifest")?;
                        let installed = run_blocking(move || extensions::extension_install(&raw_manifest))
                            .await
                            .map_err(to_ngc_err)?;
                        serde_json::to_value(installed).map_err(to_ngc_err)?
                    }
                    "extensionSetEnabled" => {
                        let id = arg_req_str(&raw, &["id"], "id")?;
                        let enabled = arg_bool(&raw, &["enabled"], true);
                        let updated = run_blocking(move || extensions::extension_set_enabled(&id, enabled))
                            .await
                            .map_err(to_ngc_err)?;
                        serde_json::to_value(updated).map_err(to_ngc_err)?
                    }
                    "extensionRemove" => {
                        let id = arg_req_str(&raw, &["id"], "id")?;
                        let removed = run_blocking(move || extensions::extension_remove(&id))
                            .await
                            .map_err(to_ngc_err)?;
                        json!({ "removed": removed })
                    }
                    "extensionRunAction" => {
                        let id = arg_req_str(&raw, &["id", "extensionId", "extension_id"], "id")?;
                        let action_id =
                            arg_req_str(&raw, &["actionId", "action_id", "action"], "actionId")?;
                        let input_override = raw
                            .get("actionInput")
                            .or_else(|| raw.get("action_input"))
                            .or_else(|| {
                                raw.get("input")
                                    .and_then(|v| v.get("actionInput").or_else(|| v.get("action_input")))
                            })
                            .cloned();
                        let dry_run = arg_bool(&raw, &["dryRun", "dry_run"], false);
                        let res = extensions::extension_run_action(
                            &id,
                            &action_id,
                            input_override,
                            dry_run,
                        )
                        .await
                        .map_err(to_ngc_err)?;
                        serde_json::to_value(res).map_err(to_ngc_err)?
                    }
                    other => {
                        return Err(NgcErrorInfo::new(
                            NgcErrorCode::NotFound,
                            format!("Unknown system mutation operation: {other}"),
                        ));
                    }
                };
                payload_map(data)
            })
            .await
    }

    async fn subscribe(&self, req: SubscribeRequest, scope: CallScope) -> NgcResult<BoxStream<Event>> {
        if normalize_branch_op("system", &req.operation) != "uiEvents" {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::NotFound,
                format!("Unknown system subscription: {}", req.operation),
            ));
        }
        let topics = resolve_topics(
            req.arguments.as_ref(),
            &["ui-navigate", "agent-external-chat-turn"],
        );
        Ok(subscribe_sse_topics(topics, scope.cancel, None))
    }
}
