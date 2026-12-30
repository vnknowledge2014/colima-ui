//! Interactive Offline Labs (`Podbag P2`).
//!
//! Guided multi-step labs shipped inside the binary. Every step is verified purely
//! by closed-allowlist, read-only internal Rust probes (system checks, Colima/Docker/
//! Buildx/K8s/Sandbox helpers, and active GraphProtocol gateway inspection) — NEVER by
//! executing arbitrary shell strings. Progress is saved privately (`0600`) under
//! `<app_data_dir>/labs_progress.json`.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::commands::{
    buildx, colima, containers, engine_resources, k8s_cluster, k8s_migration, kubernetes, sandbox,
    shell_sandbox, system,
};
use crate::gap::{ColimaGapGateway, active_gateway};
use crate::helpers::run_blocking;
use crate::path_util::{
    app_data_dir, apply_path_to_cmd, ensure_private_dir, is_test_environment, resolve_binary,
    write_private_file,
};
use crate::validation::assert_path_within;

const PROGRESS_FILE_NAME: &str = "labs_progress.json";

#[derive(Debug, Clone)]
struct LabStepDef {
    id: &'static str,
    title: &'static str,
    instruction: &'static str,
    cli_hint: &'static str,
    ui_page: &'static str,
    verifier_id: &'static str,
}

#[derive(Debug, Clone)]
struct LabDef {
    id: &'static str,
    title: &'static str,
    summary: &'static str,
    difficulty: &'static str,
    estimated_minutes: u32,
    category: &'static str,
    steps: &'static [LabStepDef],
}

const LABS_CATALOG: &[LabDef] = &[
    LabDef {
        id: "lab-colima-basics",
        title: "Colima VM & Runtime Basics",
        summary: "Verify host virtualization binaries, running VM profiles, and live container engine capacity.",
        difficulty: "beginner",
        estimated_minutes: 5,
        category: "vm",
        steps: &[
            LabStepDef {
                id: "check-binaries",
                title: "Verify Colima & Docker Binaries",
                instruction: "Confirm Colima, Docker, or Lima CLI tooling is installed and resolvable on PATH.",
                cli_hint: "cui doctor",
                ui_page: "environment",
                verifier_id: "check-binaries",
            },
            LabStepDef {
                id: "check-vm-profile",
                title: "Ensure a Running VM Profile",
                instruction: "List Colima instances and verify at least one VM profile is currently Running.",
                cli_hint: "cui vm ls",
                ui_page: "instances",
                verifier_id: "check-vm-profile",
            },
            LabStepDef {
                id: "check-engine-resources",
                title: "Inspect Live Engine Capacity",
                instruction: "Query live container engine CPU cores, memory, and disk telemetry.",
                cli_hint: "cui system specs",
                ui_page: "dashboard",
                verifier_id: "check-engine-resources",
            },
        ],
    },
    LabDef {
        id: "lab-container-lifecycle",
        title: "Containers, Image Layers & Buildx",
        summary: "Inspect container daemon connectivity, pulled OCI images, and multi-architecture Buildx builders.",
        difficulty: "beginner",
        estimated_minutes: 8,
        category: "docker",
        steps: &[
            LabStepDef {
                id: "list-containers",
                title: "Reach Docker Containers API",
                instruction: "Connect to the active Docker socket and enumerate containers via GraphProtocol.",
                cli_hint: "cui container ls --all",
                ui_page: "containers",
                verifier_id: "list-containers",
            },
            LabStepDef {
                id: "list-images",
                title: "Enumerate Pulled OCI Images",
                instruction: "Verify local image inventory and open the Image Inspector Drawer for layer details.",
                cli_hint: "cui image ls",
                ui_page: "images",
                verifier_id: "list-images",
            },
            LabStepDef {
                id: "check-buildx",
                title: "Probe Buildx Multi-Platform Builders",
                instruction: "List configured Docker Buildx builders and inspect supported target architectures.",
                cli_hint: "cui buildx ls",
                ui_page: "images",
                verifier_id: "check-buildx",
            },
        ],
    },
    LabDef {
        id: "lab-k8s-workloads",
        title: "Kubernetes Cluster & OpenShift Routes",
        summary: "Discover kubeconfig contexts, cluster namespaces, and OpenShift Route CRD support cleanly.",
        difficulty: "intermediate",
        estimated_minutes: 10,
        category: "kubernetes",
        steps: &[
            LabStepDef {
                id: "check-k8s-contexts",
                title: "Discover Kubeconfig Contexts",
                instruction: "Verify available Kubernetes contexts in kubeconfig.",
                cli_hint: "cui k8s contexts",
                ui_page: "kubernetes",
                verifier_id: "check-k8s-contexts",
            },
            LabStepDef {
                id: "check-k8s-namespaces",
                title: "List Cluster Namespaces",
                instruction: "Reach the Kubernetes API server (with noise filtering enabled) and list namespaces.",
                cli_hint: "cui k8s namespaces",
                ui_page: "kubernetes",
                verifier_id: "check-k8s-namespaces",
            },
            LabStepDef {
                id: "check-k8s-routes-probe",
                title: "Probe OpenShift Route API",
                instruction: "Check route.openshift.io CRD availability cleanly without failing on standard K3s clusters.",
                cli_hint: "cui k8s routes",
                ui_page: "kubernetes",
                verifier_id: "check-k8s-routes-probe",
            },
        ],
    },
    LabDef {
        id: "lab-sandbox-workflow",
        title: "Git Worktree Sandboxes & Patch Safety",
        summary: "Verify Git availability, inspect isolated agent sandboxes, and verify dangerous command blocking.",
        difficulty: "intermediate",
        estimated_minutes: 8,
        category: "sandbox",
        steps: &[
            LabStepDef {
                id: "check-git-binary",
                title: "Verify Local Git Binary",
                instruction: "Confirm Git is installed for deterministic snapshot & patch generation.",
                cli_hint: "git --version",
                ui_page: "sandboxes",
                verifier_id: "check-git-binary",
            },
            LabStepDef {
                id: "check-sandbox-list",
                title: "Inspect Sandbox Store",
                instruction: "Query configured Git-backed sandbox workspaces and container status.",
                cli_hint: "cui sandbox ls",
                ui_page: "sandboxes",
                verifier_id: "check-sandbox-list",
            },
            LabStepDef {
                id: "check-sandbox-safety",
                title: "Verify Shell Sandbox Guardrails",
                instruction: "Confirm destructive shell patterns (e.g. 'rm -rf /') are classified as Banned cleanly.",
                cli_hint: "cui sandbox ls --json",
                ui_page: "sandboxes",
                verifier_id: "check-sandbox-safety",
            },
        ],
    },
    LabDef {
        id: "lab-gap-pqc",
        title: "GraphProtocol v2.2.0 & PQC Receipt Verification",
        summary: "Inspect the embedded 8-branch GAP supergraph, hybrid Ed25519 + ML-DSA-65 keys, and active transports.",
        difficulty: "advanced",
        estimated_minutes: 10,
        category: "graphprotocol",
        steps: &[
            LabStepDef {
                id: "check-gap-supergraph",
                title: "Verify Embedded Supergraph Health",
                instruction: "Confirm all 8 NGC branches and >= 300 operations compose cleanly at GAP v2.2.0.",
                cli_hint: "cui gap metagraph",
                ui_page: "settings",
                verifier_id: "check-gap-supergraph",
            },
            LabStepDef {
                id: "check-gap-pqc-keys",
                title: "Inspect Hybrid PQC Keys (Ed25519 + ML-DSA-65)",
                instruction: "Verify W3C VC v2.0 signing keys are initialized and exportable via JWKS.",
                cli_hint: "cui gap receipts ls",
                ui_page: "settings",
                verifier_id: "check-gap-pqc-keys",
            },
            LabStepDef {
                id: "check-gap-transports",
                title: "Inspect GAP Multi-Mode Transports",
                instruction: "Read live status of HTTP loopback, Unix domain socket IPC, and offline LAN listeners.",
                cli_hint: "cui gap status",
                ui_page: "settings",
                verifier_id: "check-gap-transports",
            },
        ],
    },
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabStepView {
    pub id: String,
    pub title: String,
    pub instruction: String,
    pub cli_hint: String,
    pub ui_page: String,
    pub verifier_id: String,
    pub completed: bool,
    pub last_message: Option<String>,
    pub verified_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabView {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub difficulty: String,
    pub estimated_minutes: u32,
    pub category: String,
    pub completed_steps: usize,
    pub total_steps: usize,
    pub steps: Vec<LabStepView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabVerifyResult {
    pub lab_id: String,
    pub step_id: String,
    pub passed: bool,
    pub message: String,
    pub observed_summary: String,
    pub verified_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct StepProgressEntry {
    completed: bool,
    last_message: Option<String>,
    verified_at: Option<String>,
}

type ProgressMap = BTreeMap<String, BTreeMap<String, StepProgressEntry>>;

pub(crate) fn default_labs_dir() -> PathBuf {
    if is_test_environment() {
        std::env::temp_dir().join(format!("cui-test-labs-{}", std::process::id()))
    } else {
        app_data_dir()
    }
}

fn progress_file_path(base_dir: &Path) -> Result<PathBuf, String> {
    let path = base_dir.join(PROGRESS_FILE_NAME);
    assert_path_within(base_dir, &path)?;
    Ok(path)
}

fn load_progress(base_dir: &Path) -> ProgressMap {
    let Ok(path) = progress_file_path(base_dir) else {
        return BTreeMap::new();
    };
    let Ok(bytes) = fs::read(path) else {
        return BTreeMap::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_progress(base_dir: &Path, map: &ProgressMap) -> Result<(), String> {
    ensure_private_dir(base_dir).map_err(|e| format!("Failed preparing labs dir: {e}"))?;
    let path = progress_file_path(base_dir)?;
    let encoded =
        serde_json::to_vec_pretty(map).map_err(|e| format!("Failed encoding labs progress: {e}"))?;
    write_private_file(&path, &encoded).map_err(|e| format!("Failed writing labs progress: {e}"))
}

fn build_lab_view(def: &LabDef, progress: &ProgressMap) -> LabView {
    let lab_prog = progress.get(def.id);
    let mut completed_steps = 0usize;
    let steps = def
        .steps
        .iter()
        .map(|step| {
            let entry = lab_prog.and_then(|m| m.get(step.id));
            let completed = entry.is_some_and(|e| e.completed);
            if completed {
                completed_steps += 1;
            }
            LabStepView {
                id: step.id.to_owned(),
                title: step.title.to_owned(),
                instruction: step.instruction.to_owned(),
                cli_hint: step.cli_hint.to_owned(),
                ui_page: step.ui_page.to_owned(),
                verifier_id: step.verifier_id.to_owned(),
                completed,
                last_message: entry.and_then(|e| e.last_message.clone()),
                verified_at: entry.and_then(|e| e.verified_at.clone()),
            }
        })
        .collect::<Vec<_>>();

    LabView {
        id: def.id.to_owned(),
        title: def.title.to_owned(),
        summary: def.summary.to_owned(),
        difficulty: def.difficulty.to_owned(),
        estimated_minutes: def.estimated_minutes,
        category: def.category.to_owned(),
        completed_steps,
        total_steps: steps.len(),
        steps,
    }
}

pub fn labs_list_in_dir(base_dir: &Path) -> Vec<LabView> {
    let progress = load_progress(base_dir);
    LABS_CATALOG
        .iter()
        .map(|def| build_lab_view(def, &progress))
        .collect()
}

pub fn lab_get_in_dir(base_dir: &Path, id: &str) -> Result<LabView, String> {
    let def = LABS_CATALOG
        .iter()
        .find(|l| l.id == id.trim())
        .ok_or_else(|| format!("Unknown lab '{id}'."))?;
    let progress = load_progress(base_dir);
    Ok(build_lab_view(def, &progress))
}

pub fn lab_reset_in_dir(base_dir: &Path, lab_id: &str) -> Result<LabView, String> {
    let def = LABS_CATALOG
        .iter()
        .find(|l| l.id == lab_id.trim())
        .ok_or_else(|| format!("Unknown lab '{lab_id}'."))?;
    let mut progress = load_progress(base_dir);
    progress.remove(def.id);
    save_progress(base_dir, &progress)?;
    Ok(build_lab_view(def, &progress))
}

async fn run_verifier(
    verifier_id: &str,
    gateway_override: Option<Arc<ColimaGapGateway>>,
) -> (bool, String, String) {
    match verifier_id {
        "check-binaries" => match system::check_system().await {
            Ok(info) => {
                let any = info.colima_installed || info.docker_installed || info.lima_installed;
                let summary = format!(
                    "colima={}, docker={}, lima={}",
                    info.colima_installed, info.docker_installed, info.lima_installed
                );
                if any {
                    (true, "Detected container virtualization tooling on host.".to_owned(), summary)
                } else {
                    (false, "Colima/Docker/Lima binaries were not detected.".to_owned(), summary)
                }
            }
            Err(e) => (false, format!("System binary check failed: {e}"), e.to_string()),
        },
        "check-vm-profile" => match colima::list_instances().await {
            Ok(list) => {
                let running: Vec<&str> = list
                    .iter()
                    .filter(|i| i.status.eq_ignore_ascii_case("running"))
                    .map(|i| i.name.as_str())
                    .collect();
                let summary = format!("{} total profiles, running={running:?}", list.len());
                if !running.is_empty() {
                    (true, format!("Running Colima profile(s): {}", running.join(", ")), summary)
                } else {
                    (false, "No Running Colima VM found. Start one on the Instances page.".to_owned(), summary)
                }
            }
            Err(e) => (false, format!("Failed listing Colima VMs: {e}"), e.to_string()),
        },
        "check-engine-resources" => match engine_resources::engine_resources().await {
            Ok(res) if res.available => {
                let summary = format!(
                    "engine={}, cpuCores={}, running={}",
                    res.engine_name, res.cpu_cores, res.containers_running
                );
                (true, "Container engine telemetry is live.".to_owned(), summary)
            }
            Ok(res) => (
                false,
                "Container engine telemetry unavailable (start VM or Docker first).".to_owned(),
                format!("available={}", res.available),
            ),
            Err(e) => (false, format!("Engine resources check failed: {e}"), e.to_string()),
        },
        "list-containers" => match containers::list_containers_inner(true).await {
            Ok(list) => {
                let summary = format!("{} containers returned by Docker engine", list.len());
                (true, "Docker container listing succeeded.".to_owned(), summary)
            }
            Err(e) => (false, format!("Docker containers unreachable: {e}"), e.to_string()),
        },
        "list-images" => match containers::list_images_inner().await {
            Ok(list) => {
                let summary = format!("{} OCI images present locally", list.len());
                (true, "OCI image listing succeeded.".to_owned(), summary)
            }
            Err(e) => (false, format!("Docker images unreachable: {e}"), e.to_string()),
        },
        "check-buildx" => match buildx::buildx_list().await {
            Ok(builders) => {
                let names: Vec<&str> = builders.iter().map(|b| b.name.as_str()).collect();
                let summary = format!("builders={names:?}");
                if !builders.is_empty() {
                    (true, format!("Found {} Buildx builder(s).", builders.len()), summary)
                } else {
                    (false, "No Buildx builders configured.".to_owned(), summary)
                }
            }
            Err(e) => (false, format!("Buildx check failed: {e}"), e),
        },
        "check-k8s-contexts" => match k8s_cluster::k8s_contexts().await {
            Ok(raw) => {
                let count = raw.lines().filter(|l| !l.trim().is_empty()).count();
                let summary = format!("{count} kubeconfig context(s)");
                if count > 0 {
                    (true, "Kubeconfig contexts discovered.".to_owned(), summary)
                } else {
                    (false, "No kubeconfig contexts found.".to_owned(), summary)
                }
            }
            Err(e) => (false, format!("Kubeconfig contexts check failed: {e}"), e.to_string()),
        },
        "check-k8s-namespaces" => match kubernetes::k8s_namespaces().await {
            Ok(list) => {
                let summary = format!("{} namespaces accessible", list.len());
                (true, "Kubernetes API server responded cleanly.".to_owned(), summary)
            }
            Err(e) => (false, format!("Kubernetes API unreachable: {e}"), e.to_string()),
        },
        "check-k8s-routes-probe" => match k8s_migration::k8s_routes("all".to_owned()).await {
            Ok(rep) => {
                let summary = format!(
                    "available={}, routesCount={}",
                    rep.available,
                    rep.routes.len()
                );
                let msg = rep.hint.unwrap_or_else(|| {
                    format!("OpenShift Route API active ({} routes).", rep.routes.len())
                });
                (true, msg, summary)
            }
            Err(e) => (false, format!("OpenShift route probe failed: {e}"), e),
        },
        "check-git-binary" => {
            let res = run_blocking(|| {
                let git = resolve_binary("git");
                let mut cmd = Command::new(git);
                cmd.arg("--version");
                apply_path_to_cmd(&mut cmd);
                let out = cmd
                    .output()
                    .map_err(|e| format!("Failed invoking git: {e}"))?;
                if !out.status.success() {
                    return Err("git --version returned non-zero".to_owned());
                }
                Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
            })
            .await;
            match res {
                Ok(ver) => (true, "Git binary is ready for sandbox worktrees.".to_owned(), ver),
                Err(e) => (false, e.clone(), e),
            }
        }
        "check-sandbox-list" => match sandbox::sandbox_list().await {
            Ok(items) => {
                let summary = format!("{} sandbox(es) registered", items.len());
                (true, "Sandbox metadata store is healthy.".to_owned(), summary)
            }
            Err(e) => (false, format!("Sandbox store check failed: {e}"), e),
        },
        "check-sandbox-safety" => match shell_sandbox::sandbox_classify("rm -rf /".to_owned()).await {
            Ok(cls) => {
                let blocked = cls.safety == shell_sandbox::CommandSafety::Banned;
                let summary = format!("classification={:?}, reason={}", cls.safety, cls.reason);
                if blocked {
                    (
                        true,
                        "Shell sandbox classifier correctly blocks destructive commands.".to_owned(),
                        summary,
                    )
                } else {
                    (
                        false,
                        "Expected destructive command to be classified Banned.".to_owned(),
                        summary,
                    )
                }
            }
            Err(e) => (false, format!("Safety classifier check failed: {e}"), e.to_string()),
        },
        "check-gap-supergraph" => match match gateway_override {
            Some(gw) => Ok(gw),
            None => active_gateway().await,
        } {
            Ok(gw) => {
                let st = gw.status_summary();
                let ok = st.branch_count == 8 && st.operation_count >= 300;
                let summary = format!(
                    "protocol={}, branches={}, ops={}",
                    st.protocol_version, st.branch_count, st.operation_count
                );
                if ok {
                    (true, "Embedded 8-branch GAP v2.2.0 supergraph healthy.".to_owned(), summary)
                } else {
                    (false, "Supergraph topology incomplete.".to_owned(), summary)
                }
            }
            Err(e) => (false, format!("Active gateway unavailable: {e}"), e),
        },
        "check-gap-pqc-keys" => match match gateway_override {
            Some(gw) => Ok(gw),
            None => active_gateway().await,
        } {
            Ok(gw) => {
                let keys = gw.receipts.export_pubkeys();
                let ok = !keys.ed25519_key_id.is_empty() && !keys.mldsa65_key_id.is_empty();
                let summary = format!(
                    "ed25519={}, mldsa65={}",
                    keys.ed25519_key_id, keys.mldsa65_key_id
                );
                if ok {
                    (true, "Hybrid Ed25519 + ML-DSA-65 signing keys active.".to_owned(), summary)
                } else {
                    (false, "PQC key IDs missing.".to_owned(), summary)
                }
            }
            Err(e) => (false, format!("Active gateway unavailable: {e}"), e),
        },
        "check-gap-transports" => match match gateway_override {
            Some(gw) => Ok(gw),
            None => active_gateway().await,
        } {
            Ok(gw) => {
                let snapshot = serde_json::to_value(gw.transport_modes_status()).unwrap_or(Value::Null);
                let summary = snapshot.to_string();
                (true, "GAP transport controller active.".to_owned(), summary)
            }
            Err(e) => (false, format!("Active gateway unavailable: {e}"), e),
        },
        other => (false, format!("Unknown lab verifier '{other}'."), other.to_owned()),
    }
}

pub async fn lab_verify_step_in_dir(
    base_dir: &Path,
    lab_id: &str,
    step_id: &str,
) -> Result<LabVerifyResult, String> {
    lab_verify_step_in_dir_with_gateway(base_dir, lab_id, step_id, None).await
}

pub async fn lab_verify_step_in_dir_with_gateway(
    base_dir: &Path,
    lab_id: &str,
    step_id: &str,
    gateway_override: Option<Arc<ColimaGapGateway>>,
) -> Result<LabVerifyResult, String> {
    let def = LABS_CATALOG
        .iter()
        .find(|l| l.id == lab_id.trim())
        .ok_or_else(|| format!("Unknown lab '{lab_id}'."))?;
    let step = def
        .steps
        .iter()
        .find(|s| s.id == step_id.trim())
        .ok_or_else(|| format!("Unknown step '{step_id}' in lab '{}'.", def.id))?;

    let (passed, message, observed_summary) =
        run_verifier(step.verifier_id, gateway_override).await;
    let verified_at = chrono::Utc::now().to_rfc3339();

    let mut progress = load_progress(base_dir);
    let lab_entry = progress.entry(def.id.to_owned()).or_default();
    let prev_completed = lab_entry.get(step.id).is_some_and(|e| e.completed);
    lab_entry.insert(
        step.id.to_owned(),
        StepProgressEntry {
            completed: prev_completed || passed,
            last_message: Some(message.clone()),
            verified_at: Some(verified_at.clone()),
        },
    );
    save_progress(base_dir, &progress)?;

    Ok(LabVerifyResult {
        lab_id: def.id.to_owned(),
        step_id: step.id.to_owned(),
        passed,
        message,
        observed_summary,
        verified_at,
    })
}

pub fn labs_list() -> Vec<LabView> {
    labs_list_in_dir(&default_labs_dir())
}

pub fn lab_get(id: &str) -> Result<LabView, String> {
    lab_get_in_dir(&default_labs_dir(), id)
}

pub async fn lab_verify_step(lab_id: &str, step_id: &str) -> Result<LabVerifyResult, String> {
    lab_verify_step_in_dir(&default_labs_dir(), lab_id, step_id).await
}

pub fn lab_reset(lab_id: &str) -> Result<LabView, String> {
    lab_reset_in_dir(&default_labs_dir(), lab_id)
}

pub fn valid_verifier_count() -> usize {
    let mut ids = HashSet::new();
    for lab in LABS_CATALOG {
        for s in lab.steps {
            ids.insert(s.verifier_id);
        }
    }
    ids.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_bridge::VALID_UI_PAGES;

    fn temp_labs_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cui-labs-unit-{label}-{}",
            uuid::Uuid::now_v7()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn catalog_has_five_unique_labs_with_valid_ui_pages() {
        assert_eq!(LABS_CATALOG.len(), 5);
        assert_eq!(valid_verifier_count(), 15);
        let mut lab_ids = HashSet::new();
        for lab in LABS_CATALOG {
            assert!(lab_ids.insert(lab.id), "duplicate lab id {}", lab.id);
            let mut step_ids = HashSet::new();
            for step in lab.steps {
                assert!(step_ids.insert(step.id), "duplicate step id {}", step.id);
                assert!(
                    VALID_UI_PAGES.contains(&step.ui_page),
                    "invalid ui_page '{}' on step '{}'",
                    step.ui_page,
                    step.id
                );
            }
        }
    }

    #[tokio::test]
    async fn progress_verify_persist_and_reset_isolated() {
        let dir = temp_labs_dir("progress");
        let list = labs_list_in_dir(&dir);
        assert_eq!(list.len(), 5);
        assert_eq!(list[0].completed_steps, 0);

        // check-sandbox-safety uses pure in-memory classifier (no Docker/daemon required)
        let res = lab_verify_step_in_dir(&dir, "lab-sandbox-workflow", "check-sandbox-safety")
            .await
            .expect("verify sandbox safety");
        assert!(res.passed, "expected pass: {}", res.message);

        let updated = lab_get_in_dir(&dir, "lab-sandbox-workflow").expect("get lab");
        assert_eq!(updated.completed_steps, 1);

        let reset = lab_reset_in_dir(&dir, "lab-sandbox-workflow").expect("reset lab");
        assert_eq!(reset.completed_steps, 0);

        assert!(lab_get_in_dir(&dir, "nonexistent-lab").is_err());
        assert!(
            lab_verify_step_in_dir(&dir, "lab-sandbox-workflow", "unknown-step")
                .await
                .is_err()
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
