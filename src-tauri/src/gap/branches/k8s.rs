//! `k8s` NGC branch (`TrustTier::T1`): Kubernetes pods, namespaces, services,
//! deployments, CRDs, kind clusters, port-forwards, cluster health/benchmark,
//! and cancellable live pod-log streaming over `/graphql/stream`.

use std::process::Command;

use async_stream::stream;
use gap_core::error::{NgcErrorCode, NgcErrorInfo};
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_ngc_sdk::error::json_map_to_prost_struct;
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, Event, MutateRequest, MutateResponse, QueryRequest,
    QueryResponse, SideEffectHint, SubscribeRequest,
};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};

use super::{
    BranchOpSpec, MutationCache, arg_bool, arg_opt_str, arg_req_str, arg_str, arg_u16, arg_u32,
    build_describe_response, extract_raw_map, normalize_branch_op, payload_map, query_one,
    to_ngc_err,
};
use crate::commands::{k8s_cluster, k8s_migration, k8s_resources, kind, kubernetes};
use crate::validation::is_valid_k8s_name;

pub(crate) const TYPES_SDL: &str = r#"
type K8sPayload {
  ok: Boolean!
  data: JSON
}

type K8sEvent {
  topic: String!
  data: JSON
}
"#;

pub(crate) const OPS: &[BranchOpSpec] = &[
    BranchOpSpec::query("k8sCheck", "K8sPayload!", "Check kubectl cluster connectivity."),
    BranchOpSpec::query("k8sNamespaces", "K8sPayload!", "List Kubernetes namespaces."),
    BranchOpSpec::query("k8sPods", "K8sPayload!", "List pods in a namespace (or all)."),
    BranchOpSpec::query("k8sServices", "K8sPayload!", "List services in a namespace (or all)."),
    BranchOpSpec::query("k8sDeployments", "K8sPayload!", "List deployments in a namespace (or all)."),
    BranchOpSpec::query("k8sPodLogs", "K8sPayload!", "Fetch trailing logs for a pod."),
    BranchOpSpec::query("k8sDescribe", "K8sPayload!", "Run kubectl describe on a resource."),
    BranchOpSpec::query("k8sNodes", "K8sPayload!", "List Kubernetes cluster nodes (wide table)."),
    BranchOpSpec::query("k8sNodesJson", "K8sPayload!", "List Kubernetes cluster nodes as JSON."),
    BranchOpSpec::query("k8sEvents", "K8sPayload!", "List Kubernetes events sorted by timestamp."),
    BranchOpSpec::query("k8sEventsJson", "K8sPayload!", "List Kubernetes events as JSON."),
    BranchOpSpec::query("k8sResources", "K8sPayload!", "List arbitrary allowlisted Kubernetes resource kinds.")
        .with_schema(r#"{"type":"object","properties":{"kind":{"type":"string"},"namespace":{"type":"string"}},"required":["kind"]}"#)
        .with_example("List Deployments in default namespace", "{ k8sResources(input: { kind: \"deployments\", namespace: \"default\" }) { ok data } }"),
    BranchOpSpec::query("k8sYaml", "K8sPayload!", "Fetch live YAML manifest for a Kubernetes resource."),
    BranchOpSpec::query("k8sContexts", "K8sPayload!", "List available kubeconfig contexts."),
    BranchOpSpec::query("k8sCurrentContext", "K8sPayload!", "Get the active kubeconfig context."),
    BranchOpSpec::query("k8sPfList", "K8sPayload!", "List active managed kubectl port-forwards."),
    BranchOpSpec::query("k8sPodContainers", "K8sPayload!", "List container names inside a pod."),
    BranchOpSpec::query("k8sContainerLogs", "K8sPayload!", "Fetch logs for a specific container inside a pod."),
    BranchOpSpec::query("k8sClusterHealth", "K8sPayload!", "Analyze node, control-plane, and workload health."),
    BranchOpSpec::query("k8sCrds", "K8sPayload!", "List installed Custom Resource Definitions."),
    BranchOpSpec::query("k8sCrdResources", "K8sPayload!", "List instances of a Custom Resource Definition."),
    BranchOpSpec::query("k8sBenchmark", "K8sPayload!", "Run HTTP throughput/latency benchmark against a service endpoint."),
    BranchOpSpec::query("kindList", "K8sPayload!", "List local kind Kubernetes clusters."),
    BranchOpSpec::query("k8sRoutes", "K8sPayload!", "Inspect OpenShift Routes (degrades cleanly when route.openshift.io is absent)."),
    BranchOpSpec::query("k8sWorkloadExport", "K8sPayload!", "Export sanitized portable YAML for an allowlisted Kubernetes workload."),
    // Mutations
    BranchOpSpec::mutation("k8sDeletePod", SideEffectHint::SeIrreversible, "K8sPayload!", "Delete a Kubernetes pod.")
        .with_schema(r#"{"type":"object","properties":{"namespace":{"type":"string"},"name":{"type":"string"}},"required":["namespace","name"]}"#),
    BranchOpSpec::mutation("k8sScale", SideEffectHint::SeNone, "K8sPayload!", "Scale a Kubernetes deployment replica count.")
        .with_schema(r#"{"type":"object","properties":{"namespace":{"type":"string"},"name":{"type":"string"},"replicas":{"type":"integer","minimum":0}},"required":["namespace","name","replicas"]}"#)
        .with_example("Scale deployment to 3 replicas", "mutation { k8sScale(input: { namespace: \"default\", name: \"web\", replicas: 3 }) { ok data } }"),
    BranchOpSpec::mutation("k8sGenericScale", SideEffectHint::SeNone, "K8sPayload!", "Scale any scalable Kubernetes workload resource."),
    BranchOpSpec::mutation("k8sNodeAction", SideEffectHint::SeNone, "K8sPayload!", "Cordon, uncordon, or drain a Kubernetes node.")
        .with_schema(r#"{"type":"object","properties":{"node":{"type":"string"},"action":{"type":"string","enum":["cordon","uncordon","drain"]}},"required":["node","action"]}"#)
        .with_example("Cordon a Kubernetes node", "mutation { k8sNodeAction(input: { node: \"colima\", action: \"cordon\" }) { ok data } }"),
    BranchOpSpec::mutation("k8sDeleteResource", SideEffectHint::SeIrreversible, "K8sPayload!", "Delete an allowlisted Kubernetes resource."),
    BranchOpSpec::mutation("k8sRestart", SideEffectHint::SeNone, "K8sPayload!", "Rollout-restart a Kubernetes workload."),
    BranchOpSpec::mutation("k8sSetContext", SideEffectHint::SeNone, "K8sPayload!", "Switch active kubeconfig context.")
        .with_schema(r#"{"type":"object","properties":{"context":{"type":"string"}},"required":["context"]}"#),
    BranchOpSpec::mutation("k8sApply", SideEffectHint::SeNone, "K8sPayload!", "Apply a Kubernetes YAML manifest."),
    BranchOpSpec::mutation_reversible("k8sPfStart", "k8sPfStop", "K8sPayload!", "Start a managed kubectl port-forward."),
    BranchOpSpec::mutation("k8sPfStop", SideEffectHint::SeNone, "K8sPayload!", "Stop a managed kubectl port-forward by local port."),
    BranchOpSpec::mutation("k8sExec", SideEffectHint::SeNone, "K8sPayload!", "Open or run exec shell on a pod."),
    BranchOpSpec::mutation("kindCreate", SideEffectHint::SeNone, "K8sPayload!", "Create a local kind cluster."),
    BranchOpSpec::mutation("kindDelete", SideEffectHint::SeIrreversible, "K8sPayload!", "Permanently delete a local kind cluster."),
    BranchOpSpec::mutation("k8sWorkloadMigrate", SideEffectHint::SeNone, "K8sPayload!", "Clean and apply (or dry-run) a Kubernetes workload manifest across namespaces or contexts.")
        .with_schema(r#"{"type":"object","properties":{"yaml":{"type":"string"},"targetNamespace":{"type":"string"},"targetContext":{"type":"string"},"dryRun":{"type":"boolean"}},"required":["yaml"]}"#),
    // Subscription
    BranchOpSpec::subscription(
        "k8sPodLogStream",
        "(namespace: String!, pod: String!, container: String, tail: Int)",
        "K8sEvent!",
        "Stream live Kubernetes pod log lines over GraphQL SSE.",
    ),
];

#[derive(Debug, Default)]
pub struct K8sConnector {
    cache: MutationCache,
}

impl K8sConnector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Connector for K8sConnector {
    async fn describe(&self, req: DescribeRequest, _scope: CallScope) -> NgcResult<DescribeResponse> {
        Ok(build_describe_response(
            &req,
            "k8s",
            TYPES_SDL,
            OPS,
            &["Namespace", "Pod", "Service", "Deployment", "Node", "CRD", "KindCluster"],
            &["IN_NAMESPACE", "SELECTS_POD", "RUNS_ON_NODE"],
            "Kubernetes cluster workloads, CRDs, kind clusters & live pod log stream",
        ))
    }

    async fn query(&self, req: QueryRequest, _scope: CallScope) -> NgcResult<BoxStream<QueryResponse>> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let op = normalize_branch_op("k8s", &req.operation);
        let data: Value = match op {
            "k8sCheck" => Value::String(kubernetes::k8s_check().await.map_err(to_ngc_err)?),
            "k8sNamespaces" => {
                serde_json::to_value(kubernetes::k8s_namespaces().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "k8sPods" => {
                let ns = arg_str(&raw, &["namespace"], "all");
                serde_json::to_value(kubernetes::k8s_pods(ns).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "k8sServices" => {
                let ns = arg_str(&raw, &["namespace"], "all");
                serde_json::to_value(kubernetes::k8s_services(ns).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "k8sDeployments" => {
                let ns = arg_str(&raw, &["namespace"], "all");
                serde_json::to_value(kubernetes::k8s_deployments(ns).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "k8sPodLogs" => {
                let ns = arg_str(&raw, &["namespace"], "default");
                let pod = arg_req_str(&raw, &["pod"], "pod")?;
                let lines = arg_u32(&raw, &["lines", "tail"]).unwrap_or(200);
                Value::String(
                    kubernetes::k8s_pod_logs(ns, pod, lines)
                        .await
                        .map_err(to_ngc_err)?,
                )
            }
            "k8sDescribe" => {
                let ns = arg_str(&raw, &["namespace"], "default");
                let rt = arg_req_str(&raw, &["resourceType", "resource_type"], "resourceType")?;
                let name = arg_req_str(&raw, &["name"], "name")?;
                Value::String(
                    kubernetes::k8s_describe(ns, rt, name)
                        .await
                        .map_err(to_ngc_err)?,
                )
            }
            "k8sNodes" => Value::String(kubernetes::k8s_nodes().await.map_err(to_ngc_err)?),
            "k8sNodesJson" => Value::String(k8s_cluster::k8s_nodes_json().await.map_err(to_ngc_err)?),
            "k8sEvents" => {
                let ns = arg_str(&raw, &["namespace"], "all");
                Value::String(kubernetes::k8s_events(ns).await.map_err(to_ngc_err)?)
            }
            "k8sEventsJson" => {
                let ns = arg_str(&raw, &["namespace"], "all");
                Value::String(k8s_cluster::k8s_events_json(ns).await.map_err(to_ngc_err)?)
            }
            "k8sResources" => {
                let resource = arg_req_str(&raw, &["resource", "resourceType", "resource_type"], "resource")?;
                let ns = arg_str(&raw, &["namespace"], "all");
                Value::String(
                    kubernetes::k8s_resources(resource, ns)
                        .await
                        .map_err(to_ngc_err)?,
                )
            }
            "k8sYaml" => {
                let rt = arg_req_str(&raw, &["resourceType", "resource_type"], "resourceType")?;
                let ns = arg_str(&raw, &["namespace"], "default");
                let name = arg_req_str(&raw, &["name"], "name")?;
                Value::String(k8s_resources::k8s_yaml(rt, ns, name).await.map_err(to_ngc_err)?)
            }
            "k8sContexts" => Value::String(k8s_cluster::k8s_contexts().await.map_err(to_ngc_err)?),
            "k8sCurrentContext" => {
                Value::String(k8s_cluster::k8s_current_context().await.map_err(to_ngc_err)?)
            }
            "k8sPfList" => Value::String(k8s_cluster::k8s_pf_list().await.map_err(to_ngc_err)?),
            "k8sPodContainers" => {
                let ns = arg_str(&raw, &["namespace"], "default");
                let pod = arg_req_str(&raw, &["pod"], "pod")?;
                Value::String(
                    k8s_resources::k8s_pod_containers(ns, pod)
                        .await
                        .map_err(to_ngc_err)?,
                )
            }
            "k8sContainerLogs" => {
                let ns = arg_str(&raw, &["namespace"], "default");
                let pod = arg_req_str(&raw, &["pod"], "pod")?;
                let container = arg_str(&raw, &["container"], "");
                let lines = arg_u32(&raw, &["lines", "tail"]).unwrap_or(200);
                let previous = arg_bool(&raw, &["previous"], false);
                Value::String(
                    k8s_resources::k8s_container_logs(ns, pod, container, lines, previous)
                        .await
                        .map_err(to_ngc_err)?,
                )
            }
            "k8sClusterHealth" => {
                Value::String(k8s_cluster::k8s_cluster_health().await.map_err(to_ngc_err)?)
            }
            "k8sCrds" => Value::String(k8s_resources::k8s_crds().await.map_err(to_ngc_err)?),
            "k8sCrdResources" => {
                let resource = arg_req_str(&raw, &["resource"], "resource")?;
                let ns = arg_str(&raw, &["namespace"], "all");
                Value::String(
                    k8s_resources::k8s_crd_resources(resource, ns)
                        .await
                        .map_err(to_ngc_err)?,
                )
            }
            "k8sBenchmark" => {
                let url = arg_req_str(&raw, &["url"], "url")?;
                let concurrency = arg_u32(&raw, &["concurrency"]).unwrap_or(4);
                let requests = arg_u32(&raw, &["requests"]).unwrap_or(40);
                let method = arg_str(&raw, &["method"], "GET");
                Value::String(
                    k8s_cluster::k8s_benchmark(url, concurrency, requests, method)
                        .await
                        .map_err(to_ngc_err)?,
                )
            }
            "kindList" => Value::String(kind::kind_list().await.map_err(to_ngc_err)?),
            "k8sRoutes" => {
                let ns = arg_str(&raw, &["namespace"], "all");
                serde_json::to_value(k8s_migration::k8s_routes(ns).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "k8sWorkloadExport" => {
                let kind_arg = arg_req_str(&raw, &["kind", "resourceType", "resource_type"], "kind")?;
                let ns = arg_str(&raw, &["namespace"], "default");
                let name = arg_req_str(&raw, &["name"], "name")?;
                let target_ns = arg_opt_str(&raw, &["targetNamespace", "target_namespace"]).map(str::to_owned);
                let new_name = arg_opt_str(&raw, &["newName", "new_name"]).map(str::to_owned);
                let strip_node = arg_bool(&raw, &["stripNodeAffinity", "strip_node_affinity"], true);
                serde_json::to_value(
                    k8s_migration::k8s_workload_export(
                        kind_arg,
                        ns,
                        name,
                        target_ns,
                        new_name,
                        strip_node,
                    )
                    .await
                    .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            other => {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("Unknown k8s query operation: {other}"),
                ));
            }
        };
        Ok(query_one(payload_map(data)?))
    }

    async fn mutate(&self, req: MutateRequest, _scope: CallScope) -> NgcResult<MutateResponse> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let raw_owned = raw.clone();
        let op = normalize_branch_op("k8s", &req.operation).to_owned();

        self.cache
            .run_idempotent("k8s", &req, &raw, move || async move {
                let raw = raw_owned;
                let data: Value = match op.as_str() {
                    "k8sDeletePod" => {
                        let ns = arg_str(&raw, &["namespace"], "default");
                        let pod = arg_req_str(&raw, &["pod"], "pod")?;
                        Value::String(kubernetes::k8s_delete_pod(ns, pod).await.map_err(to_ngc_err)?)
                    }
                    "k8sScale" => {
                        let ns = arg_str(&raw, &["namespace"], "default");
                        let dep = arg_req_str(&raw, &["deployment", "name"], "deployment")?;
                        let replicas = arg_u32(&raw, &["replicas"]).unwrap_or(1);
                        Value::String(
                            kubernetes::k8s_scale(ns, dep, replicas)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "k8sGenericScale" => {
                        let rt = arg_req_str(&raw, &["resourceType", "resource_type"], "resourceType")?;
                        let ns = arg_str(&raw, &["namespace"], "default");
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        let replicas = arg_u32(&raw, &["replicas"]).unwrap_or(1);
                        Value::String(
                            k8s_resources::k8s_generic_scale(rt, ns, name, replicas)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "k8sNodeAction" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        let action = arg_req_str(&raw, &["action"], "action")?;
                        Value::String(
                            k8s_cluster::k8s_node_action(name, action)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "k8sDeleteResource" => {
                        let rt = arg_req_str(&raw, &["resourceType", "resource_type"], "resourceType")?;
                        let ns = arg_str(&raw, &["namespace"], "default");
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        Value::String(
                            k8s_resources::k8s_delete_resource(rt, ns, name)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "k8sRestart" => {
                        let rt = arg_req_str(&raw, &["resourceType", "resource_type"], "resourceType")?;
                        let ns = arg_str(&raw, &["namespace"], "default");
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        Value::String(
                            k8s_resources::k8s_restart(rt, ns, name)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "k8sSetContext" => {
                        let context = arg_req_str(&raw, &["context"], "context")?;
                        Value::String(
                            k8s_cluster::k8s_set_context(context)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "k8sApply" => {
                        let yaml = arg_req_str(&raw, &["yaml"], "yaml")?;
                        let ns = arg_str(&raw, &["namespace"], "default");
                        Value::String(k8s_resources::k8s_apply(yaml, ns).await.map_err(to_ngc_err)?)
                    }
                    "k8sPfStart" => {
                        let ns = arg_str(&raw, &["namespace"], "default");
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        let local_port = arg_u16(&raw, &["localPort", "local_port"]).unwrap_or(0);
                        let remote_port = arg_u16(&raw, &["remotePort", "remote_port"]).unwrap_or(0);
                        let rt = arg_str(&raw, &["resourceType", "resource_type"], "pod");
                        Value::String(
                            k8s_cluster::k8s_pf_start(
                                ns,
                                name,
                                u32::from(local_port),
                                u32::from(remote_port),
                                rt,
                            )
                            .await
                            .map_err(to_ngc_err)?,
                        )
                    }
                    "k8sPfStop" => {
                        let local_port = arg_u16(&raw, &["localPort", "local_port"]).unwrap_or(0);
                        Value::String(
                            k8s_cluster::k8s_pf_stop(u32::from(local_port))
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "k8sExec" => {
                        let ns = arg_str(&raw, &["namespace"], "default");
                        let pod = arg_req_str(&raw, &["pod"], "pod")?;
                        let container = arg_str(&raw, &["container"], "");
                        Value::String(
                            kubernetes::k8s_exec(ns, pod, container)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "kindCreate" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        let image = arg_str(&raw, &["image"], "");
                        Value::String(kind::kind_create(name, image).await.map_err(to_ngc_err)?)
                    }
                    "kindDelete" => {
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        Value::String(kind::kind_delete(name).await.map_err(to_ngc_err)?)
                    }
                    "k8sWorkloadMigrate" => {
                        let kind_arg = arg_req_str(&raw, &["kind", "resourceType", "resource_type"], "kind")?;
                        let source_ns = arg_str(&raw, &["sourceNamespace", "source_namespace", "namespace"], "default");
                        let name = arg_req_str(&raw, &["name"], "name")?;
                        let target_ctx = arg_opt_str(&raw, &["targetContext", "target_context"]).map(str::to_owned);
                        let target_ns = arg_opt_str(&raw, &["targetNamespace", "target_namespace"]).map(str::to_owned);
                        let new_name = arg_opt_str(&raw, &["newName", "new_name"]).map(str::to_owned);
                        let strip_node = arg_bool(&raw, &["stripNodeAffinity", "strip_node_affinity"], true);
                        let dry_run = arg_bool(&raw, &["dryRun", "dry_run"], true);
                        serde_json::to_value(
                            k8s_migration::k8s_workload_migrate(
                                kind_arg,
                                source_ns,
                                name,
                                target_ctx,
                                target_ns,
                                new_name,
                                strip_node,
                                dry_run,
                            )
                            .await
                            .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    other => {
                        return Err(NgcErrorInfo::new(
                            NgcErrorCode::NotFound,
                            format!("Unknown k8s mutation operation: {other}"),
                        ));
                    }
                };
                payload_map(data)
            })
            .await
    }

    async fn subscribe(&self, req: SubscribeRequest, scope: CallScope) -> NgcResult<BoxStream<Event>> {
        if normalize_branch_op("k8s", &req.operation) != "k8sPodLogStream" {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::NotFound,
                format!("Unknown k8s subscription: {}", req.operation),
            ));
        }
        let raw = extract_raw_map(req.arguments.as_ref());
        let ns = arg_str(&raw, &["namespace"], "default");
        let pod = arg_req_str(&raw, &["pod"], "pod")?;
        let container = arg_str(&raw, &["container"], "");
        let tail = arg_u32(&raw, &["tail", "lines"]).unwrap_or(100);

        if !is_valid_k8s_name(&ns)
            || !is_valid_k8s_name(&pod)
            || (!container.is_empty() && !is_valid_k8s_name(&container))
        {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::InvalidArgument,
                "Invalid Kubernetes namespace, pod, or container name",
            ));
        }

        let mut args = vec![
            "logs".to_owned(),
            "-f".to_owned(),
            "-n".to_owned(),
            ns,
            pod,
            "--tail".to_owned(),
            tail.to_string(),
            "--timestamps".to_owned(),
        ];
        if !container.is_empty() {
            args.push("-c".to_owned());
            args.push(container);
        }

        let cancel = scope.cancel;
        Ok(Box::pin(stream! {
            let mut std_cmd = Command::new(crate::path_util::resolve_binary("kubectl"));
            crate::path_util::apply_path_to_cmd(&mut std_cmd);
            let mut cmd = tokio::process::Command::from(std_cmd);
            cmd.args(&args)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);

            let Ok(mut child) = cmd.spawn() else {
                let mut m = Map::new();
                m.insert("topic".to_owned(), Value::String("k8s-pod-log".to_owned()));
                m.insert("data".to_owned(), json!({ "line": "[error] Failed to start kubectl" }));
                yield Ok(Event {
                    id: "k8s-err-1".to_owned(),
                    at: None,
                    payload: Some(json_map_to_prost_struct(&m)),
                    resume_token: "1".to_owned(),
                });
                return;
            };

            if let Some(stdout) = child.stdout.take() {
                let reader = BufReader::new(stdout);
                let mut lines = reader.lines();
                let mut seq: u64 = 0;
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => {
                            let _ = child.kill().await;
                            break;
                        }
                        line_res = lines.next_line() => {
                            match line_res {
                                Ok(Some(line)) => {
                                    seq = seq.saturating_add(1);
                                    let mut m = Map::new();
                                    m.insert("topic".to_owned(), Value::String("k8s-pod-log".to_owned()));
                                    m.insert("data".to_owned(), json!({ "line": line }));
                                    yield Ok(Event {
                                        id: format!("k8s-log-{seq}"),
                                        at: None,
                                        payload: Some(json_map_to_prost_struct(&m)),
                                        resume_token: seq.to_string(),
                                    });
                                }
                                _ => break,
                            }
                        }
                    }
                }
            }
            let _ = child.kill().await;
        }))
    }
}
