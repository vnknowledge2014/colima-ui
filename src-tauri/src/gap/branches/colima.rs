//! `colima` NGC branch (`TrustTier::T0`): Colima VMs, `colima.yaml` SSOT,
//! Lima Linux VMs, external engine migration, and live instance subscriptions.

use gap_core::error::{NgcErrorCode, NgcErrorInfo};
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, Event, MutateRequest, MutateResponse, QueryRequest,
    QueryResponse, SideEffectHint, SubscribeRequest,
};
use serde_json::{Value, json};

use super::{
    BranchOpSpec, MutationCache, arg_bool, arg_opt_str, arg_req_str, arg_str, arg_u32,
    build_describe_response, deserialize_input, extract_raw_map, normalize_branch_op, payload_map,
    query_one, resolve_topics, subscribe_sse_topics_async, to_ngc_err,
};
use crate::commands::{colima, colima_config, engine_migration, lima};
use crate::instance_reader;

pub(crate) const TYPES_SDL: &str = r#"
type ColimaPayload {
  ok: Boolean!
  data: JSON
}

type ColimaEvent {
  topic: String!
  data: JSON
}
"#;

pub(crate) const OPS: &[BranchOpSpec] = &[
    BranchOpSpec::query("instances", "ColimaPayload!", "List Colima VM instances with fast status & config."),
    BranchOpSpec::query("instanceStatus", "ColimaPayload!", "Get extended live status for a Colima instance."),
    BranchOpSpec::query("sshCommand", "ColimaPayload!", "Get SSH invocation argv for a Colima profile."),
    BranchOpSpec::query("colimaConfig", "ColimaPayload!", "Read colima.yaml as single source of truth."),
    BranchOpSpec::query("limaList", "ColimaPayload!", "List all Lima VMs."),
    BranchOpSpec::query("limaInfo", "ColimaPayload!", "Inspect Lima info and capabilities."),
    BranchOpSpec::query("limaTemplates", "ColimaPayload!", "List available Lima VM templates."),
    BranchOpSpec::query("migrationEngines", "ColimaPayload!", "Detect external container engines for migration."),
    BranchOpSpec::query("migrationInspect", "ColimaPayload!", "Inspect images/volumes on an external engine socket."),
    BranchOpSpec::mutation_reversible("startInstance", "stopInstance", "ColimaPayload!", "Start a Colima VM instance.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"},"cpus":{"type":"integer","minimum":1},"memory":{"type":"integer","minimum":1},"disk":{"type":"integer","minimum":10},"runtime":{"type":"string","enum":["docker","containerd","incus"]},"vmType":{"type":"string","enum":["qemu","vz"]},"kubernetes":{"type":"boolean"}}}"#)
        .with_example("Start default Colima VM", "mutation { startInstance(input: { profile: \"default\", cpus: 4, memory: 8, runtime: \"docker\" }) { ok data } }"),
    BranchOpSpec::mutation("stopInstance", SideEffectHint::SeNone, "ColimaPayload!", "Stop a Colima VM instance.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"}}}"#)
        .with_example("Stop default Colima VM", "mutation { stopInstance(input: { profile: \"default\" }) { ok data } }"),
    BranchOpSpec::mutation("deleteInstance", SideEffectHint::SeIrreversible, "ColimaPayload!", "Permanently delete a Colima VM instance.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"},"force":{"type":"boolean"}},"required":["profile"]}"#)
        .with_example("Delete a Colima profile", "mutation { deleteInstance(input: { profile: \"dev\" }) { ok data } }"),
    BranchOpSpec::mutation("createWorkerNode", SideEffectHint::SeNone, "ColimaPayload!", "Create and join a Kubernetes worker node VM."),
    BranchOpSpec::mutation("k8sAction", SideEffectHint::SeNone, "ColimaPayload!", "Start, stop, reset, or delete Colima Kubernetes control plane.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"},"action":{"type":"string","enum":["start","stop","reset","delete"]}},"required":["action"]}"#)
        .with_example("Start Colima Kubernetes", "mutation { k8sAction(input: { profile: \"default\", action: \"start\" }) { ok data } }"),
    BranchOpSpec::mutation("previewColimaConfig", SideEffectHint::SeNone, "ColimaPayload!", "Validate and diff proposed colima.yaml changes without writing.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"},"changes":{"type":"object"}},"required":["changes"]}"#),
    BranchOpSpec::mutation("applyColimaConfig", SideEffectHint::SeNone, "ColimaPayload!", "Atomically apply colima.yaml changes with optimistic mtime guard.")
        .with_schema(r#"{"type":"object","properties":{"profile":{"type":"string"},"changes":{"type":"object"},"expectedMtime":{"type":"integer"}},"required":["changes","expectedMtime"]}"#),
    BranchOpSpec::mutation("limaCreate", SideEffectHint::SeNone, "ColimaPayload!", "Create a new Lima Linux VM."),
    BranchOpSpec::mutation_reversible("limaStart", "limaStop", "ColimaPayload!", "Start a Lima VM."),
    BranchOpSpec::mutation("limaStop", SideEffectHint::SeNone, "ColimaPayload!", "Stop a Lima VM."),
    BranchOpSpec::mutation("limaDelete", SideEffectHint::SeIrreversible, "ColimaPayload!", "Permanently delete a Lima VM."),
    BranchOpSpec::mutation("limaShell", SideEffectHint::SeNone, "ColimaPayload!", "Open or run safe shell action in a Lima VM."),
    BranchOpSpec::mutation("migrationExecute", SideEffectHint::SeNone, "ColimaPayload!", "Migrate images and volumes from external container engine."),
    BranchOpSpec::subscription("instanceEvents", "(topics: [String!])", "ColimaEvent!", "Stream real-time Colima VM state changes."),
];

#[derive(Debug, Default)]
pub struct ColimaConnector {
    cache: MutationCache,
}

impl ColimaConnector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Connector for ColimaConnector {
    async fn describe(&self, req: DescribeRequest, _scope: CallScope) -> NgcResult<DescribeResponse> {
        Ok(build_describe_response(
            &req,
            "colima",
            TYPES_SDL,
            OPS,
            &["ColimaInstance", "LimaVM", "ColimaConfig", "MigrationSource"],
            &["RUNS", "CONFIGURED_BY", "MIGRATES_FROM"],
            "Colima & Lima VM lifecycle, colima.yaml SSOT, and engine migration",
        ))
    }

    async fn query(&self, req: QueryRequest, _scope: CallScope) -> NgcResult<BoxStream<QueryResponse>> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let op = normalize_branch_op("colima", &req.operation);
        let data: Value = match op {
            "instances" => {
                let instances = crate::helpers::run_blocking(|| Ok(instance_reader::list_instances_fast()))
                    .await
                    .map_err(to_ngc_err)?;
                serde_json::to_value(instances).map_err(to_ngc_err)?
            }
            "instanceStatus" => {
                let profile = arg_str(&raw, &["profile"], "default");
                let status = colima::instance_status(profile).await.map_err(to_ngc_err)?;
                serde_json::to_value(status).map_err(to_ngc_err)?
            }
            "sshCommand" => {
                let profile = arg_str(&raw, &["profile"], "default");
                let args = colima::get_ssh_command(profile).await.map_err(to_ngc_err)?;
                serde_json::to_value(args).map_err(to_ngc_err)?
            }
            "colimaConfig" => {
                let profile = arg_str(&raw, &["profile"], "default");
                let snap = colima_config::get_colima_config(profile).await.map_err(to_ngc_err)?;
                serde_json::to_value(snap).map_err(to_ngc_err)?
            }
            "limaList" => serde_json::to_value(lima::lima_list().await.map_err(to_ngc_err)?).map_err(to_ngc_err)?,
            "limaInfo" => {
                let name = arg_str(&raw, &["name"], "");
                Value::String(lima::lima_info(name).await.map_err(to_ngc_err)?)
            }
            "limaTemplates" => Value::String(lima::lima_templates().await.map_err(to_ngc_err)?),
            "migrationEngines" => serde_json::to_value(
                engine_migration::detect_external_engines().await.map_err(to_ngc_err)?,
            )
            .map_err(to_ngc_err)?,
            "migrationInspect" => {
                let socket_path = arg_req_str(&raw, &["socketPath", "socket_path"], "socketPath")?;
                serde_json::to_value(
                    engine_migration::inspect_engine_migration_source(socket_path)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            other => {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("Unknown colima query operation: {other}"),
                ));
            }
        };
        Ok(query_one(payload_map(data)?))
    }

    async fn mutate(&self, req: MutateRequest, _scope: CallScope) -> NgcResult<MutateResponse> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let raw_owned = raw.clone();
        let op = normalize_branch_op("colima", &req.operation).to_owned();

        self.cache
            .run_idempotent("colima", &req, &raw, move || async move {
                let raw = raw_owned;
                let data: Value = match op.as_str() {
                    "startInstance" => {
                        let config: colima::StartConfig = if let Some(cfg_val) = raw
                            .get("config")
                            .or_else(|| raw.get("input").and_then(|i| i.get("config")))
                        {
                            serde_json::from_value(cfg_val.clone()).map_err(to_ngc_err)?
                        } else {
                            deserialize_input(&raw)?
                        };
                        Value::String(colima::start_instance(config).await.map_err(to_ngc_err)?)
                    }
                    "stopInstance" => {
                        let profile = arg_str(&raw, &["profile"], "default");
                        let force = arg_bool(&raw, &["force"], false);
                        Value::String(colima::stop_instance_inner(profile, force).await.map_err(to_ngc_err)?)
                    }
                    "deleteInstance" => {
                        let profile = arg_str(&raw, &["profile"], "default");
                        let force = arg_bool(&raw, &["force"], false);
                        Value::String(colima::delete_instance_inner(profile, force).await.map_err(to_ngc_err)?)
                    }
                    "createWorkerNode" => {
                        let master = arg_req_str(&raw, &["masterProfile", "master_profile"], "masterProfile")?;
                        let worker = arg_req_str(&raw, &["workerProfile", "worker_profile"], "workerProfile")?;
                        let cpus = arg_u32(&raw, &["cpus", "cpu"]).unwrap_or(2);
                        let memory = arg_u32(&raw, &["memory"]).unwrap_or(4);
                        Value::String(
                            colima::create_worker_node(master, worker, cpus, memory)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "k8sAction" => {
                        let profile = arg_str(&raw, &["profile"], "default");
                        let action = arg_req_str(&raw, &["action"], "action")?;
                        Value::String(colima::kubernetes_action(profile, action).await.map_err(to_ngc_err)?)
                    }
                    "previewColimaConfig" => {
                        #[derive(serde::Deserialize)]
                        #[serde(rename_all = "camelCase")]
                        struct PreviewArgs {
                            #[serde(default = "default_profile")]
                            profile: String,
                            changes: colima_config::ConfigChanges,
                        }
                        let args: PreviewArgs = deserialize_input(&raw)?;
                        serde_json::to_value(
                            colima_config::preview_colima_config(args.profile, args.changes)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "applyColimaConfig" => {
                        #[derive(serde::Deserialize)]
                        #[serde(rename_all = "camelCase")]
                        struct ApplyArgs {
                            #[serde(default = "default_profile")]
                            profile: String,
                            changes: colima_config::ConfigChanges,
                            #[serde(alias = "expected_mtime")]
                            expected_mtime: i64,
                        }
                        let args: ApplyArgs = deserialize_input(&raw)?;
                        serde_json::to_value(
                            colima_config::apply_colima_config(args.profile, args.changes, args.expected_mtime)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "limaCreate" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        let template = arg_str(&raw, &["template"], "default");
                        let cpus = arg_u32(&raw, &["cpus", "cpu"]).unwrap_or(2);
                        let memory = arg_u32(&raw, &["memory"]).unwrap_or(2);
                        let disk = arg_u32(&raw, &["disk"]).unwrap_or(20);
                        Value::String(
                            lima::lima_create(name, template, cpus, memory, disk)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "limaStart" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        Value::String(lima::lima_start(name).await.map_err(to_ngc_err)?)
                    }
                    "limaStop" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        Value::String(lima::lima_stop(name).await.map_err(to_ngc_err)?)
                    }
                    "limaDelete" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        let force = arg_bool(&raw, &["force"], false);
                        Value::String(lima::lima_delete(name, force).await.map_err(to_ngc_err)?)
                    }
                    "limaShell" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        let command = arg_opt_str(&raw, &["command"]).unwrap_or("").to_owned();
                        Value::String(lima::lima_shell(name, command).await.map_err(to_ngc_err)?)
                    }
                    "migrationExecute" => {
                        let plan: engine_migration::MigrationPlan = deserialize_input(&raw)?;
                        serde_json::to_value(
                            engine_migration::migrate_from_external_engine(plan)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    other => {
                        return Err(NgcErrorInfo::new(
                            NgcErrorCode::NotFound,
                            format!("Unknown colima mutation operation: {other}"),
                        ));
                    }
                };
                payload_map(data)
            })
            .await
    }

    async fn subscribe(&self, req: SubscribeRequest, scope: CallScope) -> NgcResult<BoxStream<Event>> {
        if normalize_branch_op("colima", &req.operation) != "instanceEvents" {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::NotFound,
                format!("Unknown colima subscription: {}", req.operation),
            ));
        }
        let topics = resolve_topics(req.arguments.as_ref(), &["instances-update"]);
        Ok(subscribe_sse_topics_async(
            topics,
            scope.cancel,
            Some(async {
                crate::helpers::run_blocking(|| Ok(instance_reader::list_instances_fast()))
                    .await
                    .ok()
                    .and_then(|v| serde_json::to_value(v).ok())
                    .map(|v| ("instances-update", json!({ "instances": v })))
            }),
        ))
    }
}

fn default_profile() -> String {
    "default".to_owned()
}
