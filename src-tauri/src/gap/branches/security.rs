//! `security` NGC branch (`TrustTier::T1`): Trivy image scanning, SBOM export,
//! deterministic security rules & triage, scheduled security watch, Falco runtime events,
//! disposable detonation sandbox, and live security subscriptions.

use std::path::Path;

use gap_core::error::{NgcErrorCode, NgcErrorInfo};
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, Event, MutateRequest, MutateResponse, QueryRequest,
    QueryResponse, SideEffectHint, SubscribeRequest,
};
use serde_json::Value;

use super::{
    BranchOpSpec, MutationCache, arg_bool, arg_i64, arg_opt_str, arg_req_str, arg_str,
    build_describe_response, deserialize_input, extract_raw_map, normalize_branch_op, payload_map,
    query_one, resolve_topics, subscribe_sse_topics, to_ngc_err,
};
use crate::commands::{
    detonation::{self, DetonationConfig},
    falco_bridge, falco_triage, security_catalog, security_history, security_policy,
    security_rules::{self, Level},
    security_scan::{self, SbomFormat, SecurityAudit},
    security_triage, security_watch,
};
use crate::helpers::run_blocking;

pub(crate) const TYPES_SDL: &str = r#"
type SecurityPayload {
  ok: Boolean!
  data: JSON
}

type SecurityEvent {
  topic: String!
  data: JSON
}
"#;

pub(crate) const OPS: &[BranchOpSpec] = &[
    BranchOpSpec::query("securityHistory", "SecurityPayload!", "Query historical image scan score timeline."),
    BranchOpSpec::query("securityPolicyList", "SecurityPayload!", "List configured image security policies."),
    BranchOpSpec::query("securityWatchState", "SecurityPayload!", "Get scheduled image rescan watcher state."),
    BranchOpSpec::query("securityRulePack", "SecurityPayload!", "Return built-in container hardening rule pack."),
    BranchOpSpec::query("securityAlternatives", "SecurityPayload!", "Suggest safer base image alternatives."),
    BranchOpSpec::query("detonationGet", "SecurityPayload!", "Inspect a disposable detonation session."),
    BranchOpSpec::query("detonationList", "SecurityPayload!", "List all disposable detonation sessions."),
    BranchOpSpec::query("falcoState", "SecurityPayload!", "Detect Falco runtime sensor installation and state."),
    BranchOpSpec::query("falcoEvents", "SecurityPayload!", "List recorded Falco runtime security alerts."),
    BranchOpSpec::query("falcoWatching", "SecurityPayload!", "Return whether Falco stream watcher is active."),
    BranchOpSpec::mutation("securityScan", SideEffectHint::SeNone, "SecurityPayload!", "Run Trivy vulnerability scan on a container image.")
        .with_schema(r#"{"type":"object","properties":{"image":{"type":"string"}},"required":["image"]}"#)
        .with_example("Scan nginx:latest for CVEs", "mutation { securityScan(input: { image: \"nginx:latest\" }) { ok data } }"),
    BranchOpSpec::mutation("securityScanCancel", SideEffectHint::SeNone, "SecurityPayload!", "Cancel an active Trivy scan job."),
    BranchOpSpec::mutation("securitySbom", SideEffectHint::SeNone, "SecurityPayload!", "Export CycloneDX/SPDX SBOM for a container image."),
    BranchOpSpec::mutation("securityAudit", SideEffectHint::SeNone, "SecurityPayload!", "Scan, evaluate configuration rules, and score an image."),
    BranchOpSpec::mutation("securityTriage", SideEffectHint::SeNone, "SecurityPayload!", "Re-rank failing security findings by fix impact."),
    BranchOpSpec::mutation("securityAutofixPropose", SideEffectHint::SeNone, "SecurityPayload!", "Propose Dockerfile hardening patches."),
    BranchOpSpec::mutation("securityPolicySave", SideEffectHint::SeNone, "SecurityPayload!", "Create or update an image security policy rule.")
        .with_schema(r#"{"type":"object","properties":{"id":{"type":"string"},"name":{"type":"string"},"minScore":{"type":"integer"},"maxSeverity":{"type":"string","enum":["LOW","MEDIUM","HIGH","CRITICAL"]}}}"#),
    BranchOpSpec::mutation("securityPolicyDelete", SideEffectHint::SeIrreversible, "SecurityPayload!", "Delete an image security policy rule.")
        .with_schema(r#"{"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}"#),
    BranchOpSpec::mutation("securityWatchSet", SideEffectHint::SeNone, "SecurityPayload!", "Configure scheduled image rescan watcher enabled flag and interval."),
    BranchOpSpec::mutation_reversible("detonationStart", "detonationCancel", "SecurityPayload!", "Start an isolated disposable VM detonation session."),
    BranchOpSpec::mutation("detonationCancel", SideEffectHint::SeNone, "SecurityPayload!", "Cancel and tear down a running detonation session."),
    BranchOpSpec::mutation("detonationExport", SideEffectHint::SeNone, "SecurityPayload!", "Export detonation report to a file."),
    BranchOpSpec::mutation("falcoSetWatching", SideEffectHint::SeNone, "SecurityPayload!", "Enable or disable Falco runtime alert watcher."),
    BranchOpSpec::mutation("falcoExplain", SideEffectHint::SeNone, "SecurityPayload!", "Build AI triage prompt payload for selected Falco events."),
    BranchOpSpec::subscription("securityEvents", "(topics: [String!])", "SecurityEvent!", "Stream scan progress, detonation timeline, and Falco events."),
];

#[derive(Debug, Default)]
pub struct SecurityConnector {
    cache: MutationCache,
}

impl SecurityConnector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Connector for SecurityConnector {
    async fn describe(&self, req: DescribeRequest, _scope: CallScope) -> NgcResult<DescribeResponse> {
        Ok(build_describe_response(
            &req,
            "security",
            TYPES_SDL,
            OPS,
            &["Vulnerability", "SecurityPolicy", "DetonationSession", "FalcoAlert"],
            &["HAS_CVE", "VIOLATES", "MITIGATED_BY"],
            "Trivy scans, SBOM, security rules/policies, Falco & detonation sandbox",
        ))
    }

    async fn query(&self, req: QueryRequest, _scope: CallScope) -> NgcResult<BoxStream<QueryResponse>> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let op = normalize_branch_op("security", &req.operation);
        let data: Value = match op {
            "securityHistory" => {
                let runs = if let Some(digest) =
                    arg_opt_str(&raw, &["imageDigest", "image_digest"])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                {
                    security_history::history(digest).map_err(to_ngc_err)?
                } else {
                    let limit = arg_i64(&raw, &["limit"]).unwrap_or(50);
                    security_history::recent(limit).map_err(to_ngc_err)?
                };
                serde_json::to_value(runs).map_err(to_ngc_err)?
            }
            "securityPolicyList" => {
                security_policy::require_entitled().map_err(to_ngc_err)?;
                serde_json::to_value(security_policy::list_rules().map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "securityWatchState" => serde_json::to_value(security_watch::state()).map_err(to_ngc_err)?,
            "securityRulePack" => {
                serde_json::to_value(security_rules::rule_pack()).map_err(to_ngc_err)?
            }
            "securityAlternatives" => {
                let image = arg_req_str(&raw, &["image", "imageRef", "image_ref"], "image")?;
                serde_json::to_value(security_catalog::suggestions_for(&image)).map_err(to_ngc_err)?
            }
            "detonationGet" => {
                let sid = arg_req_str(&raw, &["sessionId", "session_id"], "sessionId")?;
                serde_json::to_value(detonation::get_session(&sid)).map_err(to_ngc_err)?
            }
            "detonationList" => serde_json::to_value(detonation::list_sessions()).map_err(to_ngc_err)?,
            "falcoState" => {
                let st = run_blocking(|| Ok(falco_bridge::detect())).await.map_err(to_ngc_err)?;
                serde_json::to_value(st).map_err(to_ngc_err)?
            }
            "falcoEvents" => {
                let limit = arg_i64(&raw, &["limit"]).unwrap_or(200);
                serde_json::to_value(security_history::falco_events(limit).map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "falcoWatching" => Value::Bool(falco_bridge::is_watching()),
            other => {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("Unknown security query operation: {other}"),
                ));
            }
        };
        Ok(query_one(payload_map(data)?))
    }

    async fn mutate(&self, req: MutateRequest, _scope: CallScope) -> NgcResult<MutateResponse> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let raw_owned = raw.clone();
        let op = normalize_branch_op("security", &req.operation).to_owned();

        self.cache
            .run_idempotent("security", &req, &raw, move || async move {
                let raw = raw_owned;
                let data: Value = match op.as_str() {
                    "securityScan" => {
                        let scan_id = arg_req_str(&raw, &["scanId", "scan_id"], "scanId")?;
                        let image_ref = arg_req_str(&raw, &["imageRef", "image_ref"], "imageRef")?;
                        let refresh = arg_bool(&raw, &["refresh"], false);
                        let res = run_blocking(move || {
                            security_scan::scan_image_blocking(&scan_id, &image_ref, refresh)
                        })
                        .await
                        .map_err(to_ngc_err)?;
                        serde_json::to_value(res).map_err(to_ngc_err)?
                    }
                    "securityScanCancel" => {
                        let scan_id = arg_req_str(&raw, &["scanId", "scan_id"], "scanId")?;
                        Value::Bool(security_scan::cancel(&scan_id).map_err(to_ngc_err)?)
                    }
                    "securitySbom" => {
                        #[derive(serde::Deserialize)]
                        #[serde(rename_all = "camelCase")]
                        struct SbomArgs {
                            #[serde(alias = "image_ref")]
                            image_ref: String,
                            #[serde(alias = "dest_dir")]
                            dest_dir: String,
                            #[serde(alias = "file_name")]
                            file_name: String,
                            format: SbomFormat,
                            #[serde(default)]
                            overwrite: bool,
                        }
                        let args: SbomArgs = deserialize_input(&raw)?;
                        let path = run_blocking(move || {
                            security_scan::export_sbom_blocking(
                                &args.image_ref,
                                &args.dest_dir,
                                &args.file_name,
                                args.format,
                                args.overwrite,
                            )
                        })
                        .await
                        .map_err(to_ngc_err)?;
                        Value::String(path)
                    }
                    "securityAudit" => {
                        #[derive(serde::Deserialize)]
                        #[serde(rename_all = "camelCase")]
                        struct AuditArgs {
                            #[serde(alias = "scan_id")]
                            scan_id: String,
                            #[serde(alias = "image_ref")]
                            image_ref: String,
                            #[serde(default)]
                            level: Level,
                            #[serde(default)]
                            refresh: bool,
                        }
                        let args: AuditArgs = deserialize_input(&raw)?;
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_millis() as i64);
                        let res = run_blocking(move || {
                            security_scan::audit_image_blocking(
                                &args.scan_id,
                                &args.image_ref,
                                args.level,
                                args.refresh,
                                now,
                            )
                        })
                        .await
                        .map_err(to_ngc_err)?;
                        serde_json::to_value(res).map_err(to_ngc_err)?
                    }
                    "securityTriage" => {
                        #[derive(serde::Deserialize)]
                        struct TriageArgs {
                            audit: SecurityAudit,
                            #[serde(default)]
                            level: Option<Level>,
                        }
                        let args: TriageArgs = deserialize_input(&raw)?;
                        serde_json::to_value(security_triage::triage(
                            &args.audit,
                            args.level.unwrap_or_default(),
                        ))
                        .map_err(to_ngc_err)?
                    }
                    "securityAutofixPropose" => {
                        let path = arg_req_str(&raw, &["dockerfilePath", "dockerfile_path"], "dockerfilePath")?;
                        serde_json::to_value(
                            security_triage::security_autofix_propose(path)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "securityPolicySave" => {
                        security_policy::require_entitled().map_err(to_ngc_err)?;
                        let rule: security_policy::PolicyRule = deserialize_input(&raw)?;
                        Value::from(security_policy::upsert_rule(&rule).map_err(to_ngc_err)?)
                    }
                    "securityPolicyDelete" => {
                        security_policy::require_entitled().map_err(to_ngc_err)?;
                        let id = arg_i64(&raw, &["id"])
                            .ok_or_else(|| to_ngc_err("Missing required policy `id`"))?;
                        security_policy::delete_rule(id).map_err(to_ngc_err)?;
                        Value::Bool(true)
                    }
                    "securityWatchSet" => {
                        if let Some(hours) = arg_i64(&raw, &["intervalHours", "interval_hours"]) {
                            security_watch::set_interval_hours(hours).map_err(to_ngc_err)?;
                        }
                        let enabled_opt = raw
                            .get("enabled")
                            .or_else(|| raw.get("input").and_then(|i| i.get("enabled")))
                            .and_then(Value::as_bool);
                        let st = match enabled_opt {
                            Some(on) => security_watch::set_enabled(on).map_err(to_ngc_err)?,
                            None => security_watch::state(),
                        };
                        serde_json::to_value(st).map_err(to_ngc_err)?
                    }
                    "detonationStart" => {
                        let cfg: DetonationConfig = deserialize_input(&raw)?;
                        Value::String(detonation::start(cfg).map_err(to_ngc_err)?)
                    }
                    "detonationCancel" => {
                        let sid = arg_req_str(&raw, &["sessionId", "session_id"], "sessionId")?;
                        Value::Bool(detonation::cancel(&sid))
                    }
                    "detonationExport" => {
                        let sid = arg_req_str(&raw, &["sessionId", "session_id"], "sessionId")?;
                        let dir = arg_req_str(&raw, &["dir", "destDir", "dest_dir"], "dir")?;
                        let filename = arg_req_str(&raw, &["filename", "fileName", "file_name"], "filename")?;
                        Value::String(
                            detonation::export_session(&sid, Path::new(&dir), &filename)
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "falcoSetWatching" => {
                        let enabled = arg_bool(&raw, &["enabled"], true);
                        Value::Bool(falco_bridge::set_watching(enabled).map_err(to_ngc_err)?)
                    }
                    "falcoExplain" => {
                        let ids: Vec<i64> = raw
                            .get("eventIds")
                            .or_else(|| raw.get("event_ids"))
                            .or_else(|| raw.get("input").and_then(|i| i.get("eventIds").or_else(|| i.get("event_ids"))))
                            .and_then(Value::as_array)
                            .map_or_default(|a| a.iter().filter_map(Value::as_i64).collect());
                        let stored = security_history::falco_events(500).map_err(to_ngc_err)?;
                        let selected: Vec<_> = if ids.is_empty() {
                            stored.into_iter().take(20).collect()
                        } else {
                            stored.into_iter().filter(|e| ids.contains(&e.id)).collect()
                        };
                        serde_json::to_value(falco_triage::build_explain_payload(&selected))
                            .map_err(to_ngc_err)?
                    }
                    other => {
                        let _ = arg_str(&raw, &["_"], "");
                        return Err(NgcErrorInfo::new(
                            NgcErrorCode::NotFound,
                            format!("Unknown security mutation operation: {other}"),
                        ));
                    }
                };
                payload_map(data)
            })
            .await
    }

    async fn subscribe(&self, req: SubscribeRequest, scope: CallScope) -> NgcResult<BoxStream<Event>> {
        if normalize_branch_op("security", &req.operation) != "securityEvents" {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::NotFound,
                format!("Unknown security subscription: {}", req.operation),
            ));
        }
        let topics = resolve_topics(
            req.arguments.as_ref(),
            &[
                "security-scan-progress",
                "detonation.event",
                "detonation.status",
                "falco.event",
            ],
        );
        Ok(subscribe_sse_topics(topics, scope.cancel, None))
    }
}
