//! Kubernetes OpenShift Routes inspection and clean cross-cluster Workload Migration (`Podbag P1`).
//!
//! - `k8s_routes`: inspects `routes.route.openshift.io` and degrades gracefully (`available: false`)
//!   on standard Kubernetes / Colima / K3s / kind clusters where OpenShift CRDs are absent.
//! - `k8s_workload_export` / `k8s_workload_migrate`: validates allowlisted workload kinds, strips
//!   cluster-ephemeral metadata/status/IP fields into clean YAML, detects referenced PVCs/Secrets/ConfigMaps,
//!   and applies strictly via `kubectl ... apply -f -` on stdin.

use std::io::Write;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::commands::k8s_noise::{extract_json_payload, strip_kubectl_noise};
use crate::redact::redact;
use crate::validation::is_valid_k8s_name;

const MIGRATABLE_KINDS: &[&str] = &[
    "deployment",
    "deployments",
    "statefulset",
    "statefulsets",
    "daemonset",
    "daemonsets",
    "job",
    "jobs",
    "cronjob",
    "cronjobs",
    "service",
    "services",
    "configmap",
    "configmaps",
    "route",
    "routes",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct K8sRouteInfo {
    pub name: String,
    pub namespace: String,
    pub host: String,
    pub path: String,
    pub service_name: String,
    pub target_port: String,
    pub tls_termination: String,
    pub admitted: bool,
    pub age: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct K8sRoutesReport {
    pub available: bool,
    pub routes: Vec<K8sRouteInfo>,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkloadMigrationPlan {
    pub kind: String,
    pub source_name: String,
    pub source_namespace: String,
    pub target_name: String,
    pub target_namespace: String,
    pub target_context: Option<String>,
    pub stripped_fields: Vec<String>,
    pub warnings: Vec<String>,
    pub clean_yaml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkloadMigrationResult {
    pub plan: WorkloadMigrationPlan,
    pub dry_run: bool,
    pub applied: bool,
    pub output: String,
}

pub fn normalize_migratable_kind(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    if !MIGRATABLE_KINDS.contains(&lower.as_str()) {
        return Err(format!(
            "Resource kind {:?} is not in the workload migration allowlist",
            raw
        ));
    }
    let singular = match lower.as_str() {
        "deployments" => "deployment",
        "statefulsets" => "statefulset",
        "daemonsets" => "daemonset",
        "jobs" => "job",
        "cronjobs" => "cronjob",
        "services" => "service",
        "configmaps" => "configmap",
        "routes" => "route",
        other => other,
    };
    Ok(singular.to_owned())
}

pub fn validate_optional_context(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(ctx) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if ctx.len() > 253
        || ctx.starts_with('-')
        || ctx.contains("..")
        || ctx.chars().any(|c| c.is_control() || c.is_whitespace())
        || !ctx
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/' | '@'))
    {
        return Err(format!("Invalid kubeconfig target context: {:?}", raw));
    }
    Ok(Some(ctx.to_owned()))
}

fn ensure_optional_ns(raw: &str) -> Result<(), String> {
    if raw.is_empty() || raw == "all" {
        return Ok(());
    }
    if !is_valid_k8s_name(raw) {
        return Err(format!("Invalid Kubernetes namespace: {:?}", raw));
    }
    Ok(())
}

/// Parse OpenShift `routes.route.openshift.io` list JSON into structured [`K8sRouteInfo`] items.
pub fn parse_openshift_routes_json(raw: &str) -> Result<Vec<K8sRouteInfo>, String> {
    let json_slice = extract_json_payload(raw);
    let parsed: Value = serde_json::from_str(json_slice)
        .map_err(|e| format!("Failed parsing OpenShift Routes JSON: {e}"))?;
    let empty = Vec::new();
    let items = parsed["items"].as_array().unwrap_or(&empty);
    let mut out = Vec::with_capacity(items.len());

    for item in items {
        let meta = &item["metadata"];
        let spec = &item["spec"];
        let status = &item["status"];

        let target_port = spec["port"]["targetPort"]
            .as_str()
            .map_or_else(
                || {
                    spec["port"]["targetPort"]
                        .as_i64()
                        .map_or_else(String::new, |p| p.to_string())
                },
                str::to_owned,
            );

        let admitted = status["ingress"]
            .as_array()
            .is_some_and(|ings| {
                ings.iter().any(|ing| {
                    ing["conditions"]
                        .as_array()
                        .is_some_and(|conds| {
                            conds.iter().any(|c| {
                                c["type"].as_str() == Some("Admitted")
                                    && c["status"].as_str() == Some("True")
                            })
                        })
                })
            });

        out.push(K8sRouteInfo {
            name: meta["name"].as_str().unwrap_or("").to_owned(),
            namespace: meta["namespace"].as_str().unwrap_or("").to_owned(),
            host: spec["host"].as_str().unwrap_or("").to_owned(),
            path: spec["path"].as_str().unwrap_or("/").to_owned(),
            service_name: spec["to"]["name"].as_str().unwrap_or("").to_owned(),
            target_port,
            tls_termination: spec["tls"]["termination"]
                .as_str()
                .unwrap_or("none")
                .to_owned(),
            admitted,
            age: meta["creationTimestamp"].as_str().unwrap_or("").to_owned(),
        });
    }

    Ok(out)
}

/// Inspect OpenShift Routes if the `route.openshift.io` API is installed, otherwise report `available: false`.
pub async fn k8s_routes(namespace: String) -> Result<K8sRoutesReport, String> {
    ensure_optional_ns(&namespace)?;
    let all_ns = namespace.is_empty() || namespace == "all";
    crate::helpers::run_blocking(move || {
        let mut args = vec!["get", "routes.route.openshift.io", "-o", "json"];
        if all_ns {
            args.push("--all-namespaces");
        } else {
            args.push("-n");
            args.push(&namespace);
        }

        let mut cmd = Command::new(crate::path_util::resolve_binary("kubectl"));
        crate::path_util::apply_path_to_cmd(&mut cmd);
        let output = cmd
            .args(&args)
            .output()
            .map_err(|e| crate::helpers::describe_exec_error("kubectl", &e))?;

        if !output.status.success() {
            let clean_err = strip_kubectl_noise(&String::from_utf8_lossy(&output.stderr));
            let lower = clean_err.to_ascii_lowercase();
            if lower.contains("doesn't have a resource type")
                || lower.contains("could not find the requested resource")
                || lower.contains("notfound")
                || lower.contains("no matches for kind \"route\"")
            {
                return Ok(K8sRoutesReport {
                    available: false,
                    routes: Vec::new(),
                    hint: Some(
                        "OpenShift Route API (route.openshift.io) is not installed on this cluster."
                            .to_owned(),
                    ),
                });
            }
            return Err(format!("kubectl get routes failed: {}", redact(&clean_err)));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let routes = parse_openshift_routes_json(&stdout)?;
        Ok(K8sRoutesReport {
            available: true,
            routes,
            hint: None,
        })
    })
    .await
}

fn collect_pod_spec_dependency_warnings(pod_spec: &Value, warnings: &mut Vec<String>) {
    if let Some(vols) = pod_spec.get("volumes").and_then(Value::as_array) {
        for v in vols {
            if let Some(pvc) = v
                .get("persistentVolumeClaim")
                .and_then(|p| p.get("claimName"))
                .and_then(Value::as_str)
            {
                warnings.push(format!(
                    "References PersistentVolumeClaim '{pvc}' (ensure PVC exists in target cluster/namespace)"
                ));
            }
            if let Some(sec) = v
                .get("secret")
                .and_then(|s| s.get("secretName"))
                .and_then(Value::as_str)
            {
                warnings.push(format!(
                    "Mounts Secret '{sec}' (secrets are excluded from automated migration)"
                ));
            }
            if let Some(cm) = v
                .get("configMap")
                .and_then(|c| c.get("name"))
                .and_then(Value::as_str)
            {
                warnings.push(format!("Mounts ConfigMap '{cm}'"));
            }
        }
    }

    if let Some(containers) = pod_spec.get("containers").and_then(Value::as_array) {
        for c in containers {
            if let Some(env_from) = c.get("envFrom").and_then(Value::as_array) {
                for item in env_from {
                    if let Some(sec) = item
                        .get("secretRef")
                        .and_then(|s| s.get("name"))
                        .and_then(Value::as_str)
                    {
                        warnings.push(format!(
                            "Container references Secret envFrom '{sec}' (migrate Secrets separately)"
                        ));
                    }
                    if let Some(cm) = item
                        .get("configMapRef")
                        .and_then(|c2| c2.get("name"))
                        .and_then(Value::as_str)
                    {
                        warnings.push(format!("Container references ConfigMap envFrom '{cm}'"));
                    }
                }
            }
        }
    }
}

/// Sanitize a raw Kubernetes JSON/YAML manifest by stripping cluster-ephemeral fields
/// and returning a clean YAML migration plan with dependency warnings.
pub fn sanitize_workload_manifest(
    raw_json_or_yaml: &str,
    target_namespace: Option<&str>,
    new_name: Option<&str>,
    strip_node_affinity: bool,
) -> Result<WorkloadMigrationPlan, String> {
    if let Some(ns) = target_namespace.map(str::trim).filter(|s| !s.is_empty()) {
        if !is_valid_k8s_name(ns) {
            return Err(format!("Invalid target namespace: {:?}", ns));
        }
    }
    if let Some(nn) = new_name.map(str::trim).filter(|s| !s.is_empty()) {
        if !is_valid_k8s_name(nn) {
            return Err(format!("Invalid target workload name: {:?}", nn));
        }
    }

    let trimmed = raw_json_or_yaml.trim();
    let json_candidate = extract_json_payload(trimmed);
    let mut doc: Value = if json_candidate.starts_with('{') {
        serde_json::from_str(json_candidate)
            .map_err(|e| format!("Failed parsing workload JSON manifest: {e}"))?
    } else {
        serde_norway::from_str(trimmed)
            .map_err(|e| format!("Failed parsing workload YAML manifest: {e}"))?
    };

    let kind = doc["kind"].as_str().unwrap_or("Resource").to_owned();
    let source_name = doc["metadata"]["name"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let source_namespace = doc["metadata"]["namespace"]
        .as_str()
        .unwrap_or("default")
        .to_owned();

    let mut stripped_fields = Vec::new();
    let mut warnings = Vec::new();

    if let Some(root) = doc.as_object_mut() {
        if root.remove("status").is_some() {
            stripped_fields.push("status".to_owned());
        }

        if let Some(meta) = root.get_mut("metadata").and_then(Value::as_object_mut) {
            for key in [
                "uid",
                "resourceVersion",
                "generation",
                "creationTimestamp",
                "managedFields",
                "selfLink",
                "ownerReferences",
            ] {
                if meta.remove(key).is_some() {
                    stripped_fields.push(format!("metadata.{key}"));
                }
            }
            if let Some(anns) = meta.get_mut("annotations").and_then(Value::as_object_mut) {
                for ann in [
                    "kubectl.kubernetes.io/last-applied-configuration",
                    "deployment.kubernetes.io/revision",
                ] {
                    if anns.remove(ann).is_some() {
                        stripped_fields.push(format!("metadata.annotations[{ann}]"));
                    }
                }
                if anns.is_empty() {
                    meta.remove("annotations");
                }
            }

            if let Some(ns) = target_namespace.map(str::trim).filter(|s| !s.is_empty()) {
                meta.insert("namespace".to_owned(), Value::String(ns.to_owned()));
            }
            if let Some(nn) = new_name.map(str::trim).filter(|s| !s.is_empty()) {
                meta.insert("name".to_owned(), Value::String(nn.to_owned()));
            }
        }

        if let Some(spec) = root.get_mut("spec").and_then(Value::as_object_mut) {
            for svc_field in [
                "clusterIP",
                "clusterIPs",
                "ipFamilies",
                "ipFamilyPolicy",
                "internalTrafficPolicy",
            ] {
                if spec.remove(svc_field).is_some() {
                    stripped_fields.push(format!("spec.{svc_field}"));
                }
            }

            if strip_node_affinity {
                if let Some(tpl_spec) = spec
                    .get_mut("template")
                    .and_then(|t| t.get_mut("spec"))
                    .and_then(Value::as_object_mut)
                {
                    for node_field in ["nodeName", "nodeSelector", "affinity"] {
                        if tpl_spec.remove(node_field).is_some() {
                            stripped_fields.push(format!("spec.template.spec.{node_field}"));
                        }
                    }
                }
            }

            // Collect dependency warnings from Deployment/StatefulSet/DaemonSet/Job templates or CronJob jobTemplate.
            if let Some(tpl_spec) = spec.get("template").and_then(|t| t.get("spec")) {
                collect_pod_spec_dependency_warnings(tpl_spec, &mut warnings);
            } else if let Some(cj_spec) = spec
                .get("jobTemplate")
                .and_then(|jt| jt.get("spec"))
                .and_then(|s| s.get("template"))
                .and_then(|t| t.get("spec"))
            {
                collect_pod_spec_dependency_warnings(cj_spec, &mut warnings);
            }
        }
    }

    let target_name = doc["metadata"]["name"]
        .as_str()
        .unwrap_or(&source_name)
        .to_owned();
    let effective_target_ns = doc["metadata"]["namespace"]
        .as_str()
        .unwrap_or(&source_namespace)
        .to_owned();

    let clean_yaml = serde_norway::to_string(&doc)
        .map_err(|e| format!("Failed serializing clean workload YAML: {e}"))?;

    Ok(WorkloadMigrationPlan {
        kind,
        source_name,
        source_namespace,
        target_name,
        target_namespace: effective_target_ns,
        target_context: None,
        stripped_fields,
        warnings,
        clean_yaml,
    })
}

/// Export an allowlisted Kubernetes workload as cleaned portable YAML (`k8sWorkloadExport`).
pub async fn k8s_workload_export(
    kind: String,
    namespace: String,
    name: String,
    target_namespace: Option<String>,
    new_name: Option<String>,
    strip_node_affinity: bool,
) -> Result<WorkloadMigrationPlan, String> {
    let clean_kind = normalize_migratable_kind(&kind)?;
    if !is_valid_k8s_name(&namespace) {
        return Err(format!("Invalid source namespace: {:?}", namespace));
    }
    if !is_valid_k8s_name(&name) {
        return Err(format!("Invalid workload name: {:?}", name));
    }

    crate::helpers::run_blocking(move || {
        let mut cmd = Command::new(crate::path_util::resolve_binary("kubectl"));
        crate::path_util::apply_path_to_cmd(&mut cmd);
        let output = cmd
            .args(["get", &clean_kind, &name, "-n", &namespace, "-o", "json"])
            .output()
            .map_err(|e| crate::helpers::describe_exec_error("kubectl", &e))?;

        if !output.status.success() {
            let clean_err = strip_kubectl_noise(&String::from_utf8_lossy(&output.stderr));
            return Err(format!(
                "kubectl get {clean_kind}/{name} failed: {}",
                redact(&clean_err)
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        sanitize_workload_manifest(
            &stdout,
            target_namespace.as_deref(),
            new_name.as_deref(),
            strip_node_affinity,
        )
    })
    .await
}

/// Export clean workload YAML and apply (or client dry-run) onto target namespace/context (`k8sWorkloadMigrate`).
#[allow(clippy::too_many_arguments)]
pub async fn k8s_workload_migrate(
    kind: String,
    source_namespace: String,
    name: String,
    target_context: Option<String>,
    target_namespace: Option<String>,
    new_name: Option<String>,
    strip_node_affinity: bool,
    dry_run: bool,
) -> Result<WorkloadMigrationResult, String> {
    let valid_ctx = validate_optional_context(target_context.as_deref())?;
    let mut plan = k8s_workload_export(
        kind,
        source_namespace,
        name,
        target_namespace,
        new_name,
        strip_node_affinity,
    )
    .await?;
    plan.target_context = valid_ctx.clone();

    let yaml_payload = plan.clean_yaml.clone();
    let target_ns = plan.target_namespace.clone();

    let apply_output = crate::helpers::run_blocking(move || {
        let mut args: Vec<String> = Vec::new();
        if let Some(ref ctx) = valid_ctx {
            args.push("--context".to_owned());
            args.push(ctx.clone());
        }
        args.push("apply".to_owned());
        if dry_run {
            args.push("--dry-run=client".to_owned());
        }
        args.push("-f".to_owned());
        args.push("-".to_owned());
        if !target_ns.is_empty() && target_ns != "all" {
            args.push("-n".to_owned());
            args.push(target_ns);
        }

        let mut cmd = Command::new(crate::path_util::resolve_binary("kubectl"));
        crate::path_util::apply_path_to_cmd(&mut cmd);
        let mut child = cmd
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| crate::helpers::describe_exec_error("kubectl", &e))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(yaml_payload.as_bytes())
                .map_err(|e| format!("Failed writing workload YAML to kubectl stdin: {e}"))?;
        }

        let output = child
            .wait_with_output()
            .map_err(|e| format!("Failed waiting for kubectl apply: {e}"))?;

        if output.status.success() {
            Ok(strip_kubectl_noise(&String::from_utf8_lossy(&output.stdout)))
        } else {
            let clean_err = strip_kubectl_noise(&String::from_utf8_lossy(&output.stderr));
            Err(format!("kubectl apply failed: {}", redact(&clean_err)))
        }
    })
    .await?;

    Ok(WorkloadMigrationResult {
        plan,
        dry_run,
        applied: !dry_run,
        output: apply_output,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_openshift_routes_json_cleanly() {
        let raw = r#"WARNING: insecure cluster
{
  "apiVersion": "route.openshift.io/v1",
  "kind": "RouteList",
  "items": [
    {
      "metadata": { "name": "web-edge", "namespace": "apps", "creationTimestamp": "2026-12-10T00:00:00Z" },
      "spec": {
        "host": "web.apps.example.local",
        "path": "/api",
        "to": { "kind": "Service", "name": "web-svc" },
        "port": { "targetPort": 8080 },
        "tls": { "termination": "edge" }
      },
      "status": {
        "ingress": [
          { "conditions": [{ "type": "Admitted", "status": "True" }] }
        ]
      }
    }
  ]
}"#;
        let routes = parse_openshift_routes_json(raw).expect("parse routes");
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].name, "web-edge");
        assert_eq!(routes[0].host, "web.apps.example.local");
        assert_eq!(routes[0].path, "/api");
        assert_eq!(routes[0].service_name, "web-svc");
        assert_eq!(routes[0].target_port, "8080");
        assert_eq!(routes[0].tls_termination, "edge");
        assert!(routes[0].admitted);
    }

    #[test]
    fn sanitize_workload_strips_ephemeral_fields_and_detects_dependencies() {
        let deployment_json = r#"{
  "apiVersion": "apps/v1",
  "kind": "Deployment",
  "metadata": {
    "name": "api-v1",
    "namespace": "staging",
    "uid": "1234-5678",
    "resourceVersion": "99",
    "generation": 4,
    "creationTimestamp": "2026-12-01T00:00:00Z",
    "managedFields": [{"manager": "kubectl"}],
    "annotations": {
      "kubectl.kubernetes.io/last-applied-configuration": "{}",
      "deployment.kubernetes.io/revision": "2",
      "app.kubernetes.io/version": "1.0"
    }
  },
  "spec": {
    "replicas": 2,
    "template": {
      "spec": {
        "nodeName": "worker-1",
        "nodeSelector": { "disktype": "ssd" },
        "affinity": {},
        "containers": [{
          "name": "api",
          "image": "ghcr.io/org/api:1.0",
          "envFrom": [{ "secretRef": { "name": "db-creds" } }]
        }],
        "volumes": [{ "name": "data", "persistentVolumeClaim": { "claimName": "api-pvc" } }]
      }
    }
  },
  "status": { "availableReplicas": 2 }
}"#;

        let plan = sanitize_workload_manifest(
            deployment_json,
            Some("prod"),
            Some("api-v2"),
            true,
        )
        .expect("sanitize deployment");

        assert_eq!(plan.kind, "Deployment");
        assert_eq!(plan.source_name, "api-v1");
        assert_eq!(plan.source_namespace, "staging");
        assert_eq!(plan.target_name, "api-v2");
        assert_eq!(plan.target_namespace, "prod");
        assert!(plan.stripped_fields.contains(&"status".to_owned()));
        assert!(plan.stripped_fields.contains(&"metadata.uid".to_owned()));
        assert!(plan.stripped_fields.contains(&"spec.template.spec.nodeName".to_owned()));
        assert!(plan.warnings.iter().any(|w| w.contains("api-pvc")));
        assert!(plan.warnings.iter().any(|w| w.contains("db-creds")));
        assert!(!plan.clean_yaml.contains("resourceVersion"));
        assert!(!plan.clean_yaml.contains("worker-1"));
        assert!(plan.clean_yaml.contains("name: api-v2"));
        assert!(plan.clean_yaml.contains("namespace: prod"));
        assert!(plan.clean_yaml.contains("app.kubernetes.io/version"));
    }

    #[test]
    fn migration_rejects_disallowed_kinds_and_flag_contexts() {
        assert!(normalize_migratable_kind("deployment").is_ok());
        assert!(normalize_migratable_kind("routes").is_ok());
        assert!(normalize_migratable_kind("secret").is_err());
        assert!(normalize_migratable_kind("clusterrole").is_err());

        assert!(validate_optional_context(Some("colima-k8s")).is_ok());
        assert!(validate_optional_context(Some("--kubeconfig=/etc/passwd")).is_err());
        assert!(validate_optional_context(Some("bad context")).is_err());
        assert!(validate_optional_context(Some("../evil")).is_err());
    }
}
