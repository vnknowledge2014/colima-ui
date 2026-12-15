//! Git-backed AI coding sandboxes, patch export/apply, and Scoped MCP server (`Podbag P0`).
//!
//! Each sandbox materializes a clean Git snapshot (`git archive`) into an isolated workspace under
//! `~/.colima-ui/sandboxes/<id>/workspace` (or process-isolated temp dir in tests), optionally runs
//! a hardened container mounted at `/workspace` (`--cap-drop=ALL`, `no-new-privileges`, `--pids-limit`,
//! `--network=none` by default), computes diffs/patches back against the pinned baseline commit,
//! and can serve a strictly scoped stdio MCP server pinned to one sandbox or one repository.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::commands::runtime;
use crate::path_util;
use crate::redact::redact;
use crate::validation::{assert_path_within, is_sensitive_host_path, is_valid_image_ref, is_valid_resource_name};

const MAX_PATCH_BYTES: usize = 512 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(30);
const SANDBOX_EXEC_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchInfo {
    pub name: String,
    pub commit: String,
    pub is_head: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SandboxMeta {
    pub id: String,
    pub name: String,
    pub repo_path: String,
    pub reference: String,
    pub base_commit: String,
    pub image: String,
    pub workspace_path: String,
    pub container_id: Option<String>,
    pub container_name: String,
    pub allow_network: bool,
    pub workspace_only: bool,
    pub status: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SandboxDiffReport {
    pub id: String,
    pub base_commit: String,
    pub files_changed: usize,
    pub insertions: usize,
    pub deletions: usize,
    pub truncated: bool,
    pub diff: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SandboxPatchReport {
    pub id: String,
    pub base_commit: String,
    pub files_changed: usize,
    pub bytes: usize,
    pub sha256: String,
    pub patch: String,
    pub written_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SandboxApplyReport {
    pub id: String,
    pub repo_path: String,
    pub dry_run: bool,
    pub can_apply: bool,
    pub applied: bool,
    pub message: String,
    pub files_changed: usize,
    pub diff: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SandboxExecReport {
    pub id: String,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SandboxMcpConfigReport {
    pub scope: String,
    pub target: String,
    pub command: String,
    pub args: Vec<String>,
    pub mcp_servers_json: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopedSandboxMcpScope {
    Sandbox(String),
    Repo(PathBuf),
}

impl ScopedSandboxMcpScope {
    pub fn from_flags(sandbox: Option<&str>, repo: Option<&str>) -> Result<Self, String> {
        match (
            sandbox.map(str::trim).filter(|s| !s.is_empty()),
            repo.map(str::trim).filter(|s| !s.is_empty()),
        ) {
            (Some(sb), None) => Ok(Self::Sandbox(validate_sandbox_id(sb)?)),
            (None, Some(rp)) => Ok(Self::Repo(validate_repo_dir(rp)?)),
            (Some(_), Some(_)) => {
                Err("Specify either `--sandbox` OR `--repo`, not both".to_owned())
            }
            (None, None) => Err("One of `--sandbox <id>` or `--repo <path>` is required".to_owned()),
        }
    }

    pub fn allows_meta(&self, meta: &SandboxMeta) -> bool {
        match self {
            Self::Sandbox(allowed_id) => meta.id == *allowed_id,
            Self::Repo(allowed_repo) => {
                let meta_repo = std::fs::canonicalize(&meta.repo_path)
                    .unwrap_or_else(|_| PathBuf::from(&meta.repo_path));
                meta_repo == *allowed_repo
            }
        }
    }
}

/// Root directory holding isolated AI sandbox workspaces & metadata.
pub fn sandbox_root_dir() -> Result<PathBuf, String> {
    let dir = if path_util::is_test_environment() {
        std::env::temp_dir().join(format!("cui-test-sandboxes-{}", std::process::id()))
    } else {
        path_util::app_data_dir().join("sandboxes")
    };
    path_util::ensure_private_dir(&dir)
        .map_err(|e| format!("Failed to prepare sandbox directory {}: {e}", dir.display()))?;
    Ok(dir)
}

fn next_sandbox_id() -> String {
    format!("sb-{}", path_util::random_hex_u64())
}

fn validate_sandbox_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if !is_valid_resource_name(trimmed) || !trimmed.starts_with("sb-") {
        return Err(format!("Invalid sandbox id: {:?}", raw));
    }
    Ok(trimmed.to_owned())
}

fn is_forbidden_repo_path(path: &Path) -> bool {
    if is_sensitive_host_path(path) {
        return true;
    }
    const EXTRA_SYSTEM_PREFIXES: &[&str] = &["/usr", "/bin", "/sbin"];
    EXTRA_SYSTEM_PREFIXES
        .iter()
        .any(|p| path == Path::new(p) || path.starts_with(Path::new(p)))
}

fn validate_repo_dir(raw_repo: &str) -> Result<PathBuf, String> {
    let trimmed = raw_repo.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.chars().any(|c| c.is_control()) {
        return Err(format!("Invalid repository path: {:?}", raw_repo));
    }
    let candidate = Path::new(trimmed);
    let canonical = std::fs::canonicalize(candidate)
        .map_err(|e| format!("Repository path '{}' is invalid: {e}", trimmed))?;
    if !canonical.is_dir() {
        return Err(format!("Repository path '{}' is not a directory", canonical.display()));
    }
    if is_forbidden_repo_path(&canonical) {
        return Err(format!(
            "Repository path '{}' is a protected or sensitive host path",
            canonical.display()
        ));
    }
    Ok(canonical)
}

fn validate_git_ref(raw_ref: &str) -> Result<String, String> {
    let trimmed = raw_ref.trim();
    if trimmed.is_empty() {
        return Ok("HEAD".to_owned());
    }
    if trimmed.starts_with('-')
        || trimmed.contains("..")
        || trimmed.contains("@{")
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(format!("Invalid Git reference: {:?}", raw_ref));
    }
    Ok(trimmed.to_owned())
}

async fn run_fixed_cmd(
    bin: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<std::process::Output, String> {
    let resolved = path_util::resolve_binary(bin);
    let mut std_cmd = std::process::Command::new(resolved);
    path_util::apply_path_to_cmd(&mut std_cmd);
    let mut cmd = Command::from(std_cmd);
    cmd.args(args);
    cmd.kill_on_drop(true);
    match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(format!("Failed running `{bin}`: {e}")),
        Err(_) => Err(format!("`{bin}` timed out after {}s", timeout.as_secs())),
    }
}

async fn ensure_git_repo(repo: &Path) -> Result<(), String> {
    let repo_str = repo.to_string_lossy();
    let out = run_fixed_cmd(
        "git",
        &["-C", repo_str.as_ref(), "rev-parse", "--is-inside-work-tree"],
        GIT_TIMEOUT,
    )
    .await?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "true" {
        return Err(format!(
            "Directory '{}' is not a Git repository",
            repo.display()
        ));
    }
    Ok(())
}

fn truncate_utf8_bounded(raw: &str, max_bytes: usize) -> (String, bool) {
    let redacted = redact(raw);
    if redacted.len() <= max_bytes {
        return (redacted, false);
    }
    let mut idx = max_bytes;
    while idx > 0 && !redacted.is_char_boundary(idx) {
        idx -= 1;
    }
    (redacted[..idx].to_owned(), true)
}

fn sandbox_dir_and_meta_path(root: &Path, id: &str) -> Result<(PathBuf, PathBuf), String> {
    let sb_dir = root.join(id);
    assert_path_within(root, &sb_dir)?;
    let meta_path = sb_dir.join("meta.json");
    Ok((sb_dir, meta_path))
}

fn load_sandbox_meta_sync(root: &Path, id: &str) -> Result<SandboxMeta, String> {
    let id = validate_sandbox_id(id)?;
    let (_, meta_path) = sandbox_dir_and_meta_path(root, &id)?;
    if !meta_path.is_file() {
        return Err(format!("Sandbox '{id}' not found"));
    }
    let raw = std::fs::read_to_string(&meta_path)
        .map_err(|e| format!("Failed reading sandbox metadata: {e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("Corrupt sandbox metadata for '{id}': {e}"))
}

fn save_sandbox_meta_sync(root: &Path, meta: &SandboxMeta) -> Result<(), String> {
    let (_, meta_path) = sandbox_dir_and_meta_path(root, &meta.id)?;
    let bytes =
        serde_json::to_vec_pretty(meta).map_err(|e| format!("Serialize sandbox meta failed: {e}"))?;
    path_util::write_private_file(&meta_path, &bytes)
        .map_err(|e| format!("Failed persisting sandbox metadata: {e}"))
}

/// List local branches and the active `HEAD` for a repository.
pub async fn sandbox_branches(repo: &str) -> Result<Vec<GitBranchInfo>, String> {
    let canon = validate_repo_dir(repo)?;
    ensure_git_repo(&canon).await?;
    let repo_str = canon.to_string_lossy();

    let head_out = run_fixed_cmd(
        "git",
        &["-C", repo_str.as_ref(), "rev-parse", "--abbrev-ref", "HEAD"],
        GIT_TIMEOUT,
    )
    .await?;
    let head_name = if head_out.status.success() {
        String::from_utf8_lossy(&head_out.stdout).trim().to_owned()
    } else {
        String::new()
    };

    let refs_out = run_fixed_cmd(
        "git",
        &[
            "-C",
            repo_str.as_ref(),
            "for-each-ref",
            "--format=%(refname:short)\t%(objectname:short)",
            "refs/heads",
        ],
        GIT_TIMEOUT,
    )
    .await?;
    if !refs_out.status.success() {
        return Err(redact(&String::from_utf8_lossy(&refs_out.stderr)));
    }

    let mut branches = Vec::new();
    for line in String::from_utf8_lossy(&refs_out.stdout).lines() {
        let mut parts = line.splitn(2, '\t');
        let name = parts.next().unwrap_or("").trim();
        let commit = parts.next().unwrap_or("").trim();
        if !name.is_empty() {
            branches.push(GitBranchInfo {
                name: name.to_owned(),
                commit: commit.to_owned(),
                is_head: name == head_name,
            });
        }
    }
    Ok(branches)
}

/// Create a Git-backed AI coding sandbox from a clean `git archive` snapshot.
pub async fn sandbox_create(
    name: String,
    repo: String,
    reference: Option<String>,
    image: Option<String>,
    allow_network: bool,
    workspace_only: bool,
) -> Result<SandboxMeta, String> {
    let clean_name = name.trim().to_owned();
    if !is_valid_resource_name(&clean_name) {
        return Err(format!("Invalid sandbox name: {:?}", name));
    }
    let canon_repo = validate_repo_dir(&repo)?;
    ensure_git_repo(&canon_repo).await?;
    let ref_name = validate_git_ref(reference.as_deref().unwrap_or("HEAD"))?;
    let clean_image = image
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("ubuntu:24.04")
        .to_owned();
    if !workspace_only && !is_valid_image_ref(&clean_image) {
        return Err(format!("Invalid sandbox container image: {:?}", clean_image));
    }

    let repo_str = canon_repo.to_string_lossy().into_owned();
    let rev_spec = format!("{ref_name}^{{commit}}");
    let rev_out = run_fixed_cmd(
        "git",
        &["-C", &repo_str, "rev-parse", "--verify", &rev_spec],
        GIT_TIMEOUT,
    )
    .await?;
    if !rev_out.status.success() {
        return Err(format!(
            "Unable to resolve Git reference '{}': {}",
            ref_name,
            redact(String::from_utf8_lossy(&rev_out.stderr).trim())
        ));
    }
    let base_commit = String::from_utf8_lossy(&rev_out.stdout).trim().to_owned();

    let root = sandbox_root_dir()?;
    let mut allocated = None;
    for _ in 0..8 {
        let candidate_id = next_sandbox_id();
        let (candidate_dir, _) = sandbox_dir_and_meta_path(&root, &candidate_id)?;
        if !candidate_dir.exists() {
            allocated = Some((candidate_id, candidate_dir));
            break;
        }
    }
    let (id, sb_dir) = allocated
        .ok_or_else(|| "Failed allocating a unique sandbox ID after 8 attempts".to_owned())?;
    let ws_dir = sb_dir.join("workspace");
    path_util::ensure_private_dir(&sb_dir)
        .and_then(|()| path_util::ensure_private_dir(&ws_dir))
        .map_err(|e| format!("Failed creating sandbox directory: {e}"))?;

    // Write clean snapshot archive to a file (avoid pipe deadlocks across platforms) and extract.
    let archive_tar = sb_dir.join(".archive.tar");
    let archive_tar_str = archive_tar.to_string_lossy().into_owned();
    let ws_str = ws_dir.to_string_lossy().into_owned();

    let arch_out = run_fixed_cmd(
        "git",
        &[
            "-C",
            &repo_str,
            "archive",
            "--format=tar",
            "--output",
            &archive_tar_str,
            &base_commit,
        ],
        GIT_TIMEOUT,
    )
    .await?;
    if !arch_out.status.success() {
        let _ = std::fs::remove_dir_all(&sb_dir);
        return Err(format!(
            "`git archive` failed: {}",
            redact(String::from_utf8_lossy(&arch_out.stderr).trim())
        ));
    }

    let tar_out = run_fixed_cmd("tar", &["-xf", &archive_tar_str, "-C", &ws_str], GIT_TIMEOUT).await?;
    let _ = std::fs::remove_file(&archive_tar);
    if !tar_out.status.success() {
        let _ = std::fs::remove_dir_all(&sb_dir);
        return Err(format!(
            "`tar` extract failed: {}",
            redact(String::from_utf8_lossy(&tar_out.stderr).trim())
        ));
    }

    // Create an isolated git baseline inside the sandbox workspace so `git diff` tracks every edit
    // cleanly without touching the user's host repository or working tree.
    for args in [
        vec!["-C", &ws_str, "init", "-q"],
        vec!["-C", &ws_str, "-c", "core.hooksPath=/dev/null", "add", "-A"],
        vec![
            "-C",
            &ws_str,
            "-c",
            "user.name=ColimaUI Sandbox",
            "-c",
            "user.email=sandbox@colima.local",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-q",
            "-m",
            "sandbox-base",
            "--allow-empty",
        ],
    ] {
        let out = run_fixed_cmd("git", &args, GIT_TIMEOUT).await?;
        if !out.status.success() {
            let _ = std::fs::remove_dir_all(&sb_dir);
            return Err(format!(
                "Sandbox baseline git setup failed: {}",
                redact(String::from_utf8_lossy(&out.stderr).trim())
            ));
        }
    }

    let container_name = format!("colimaui-{id}");
    let (container_id, status) = if workspace_only {
        (None, "workspace_ready".to_owned())
    } else {
        let mount_spec = format!("{ws_str}:/workspace");
        let label_id = format!("io.colimaui.sandbox.id={id}");
        let label_repo = format!("io.colimaui.sandbox.repo={repo_str}");
        let label_sha = format!("io.colimaui.sandbox.base_commit={base_commit}");
        let mut args = vec![
            "run".to_owned(),
            "-d".to_owned(),
            "--name".to_owned(),
            container_name.clone(),
            "--label".to_owned(),
            "io.colimaui.sandbox=true".to_owned(),
            "--label".to_owned(),
            label_id,
            "--label".to_owned(),
            label_repo,
            "--label".to_owned(),
            label_sha,
            "--cap-drop=ALL".to_owned(),
            "--security-opt=no-new-privileges:true".to_owned(),
            "--pids-limit=256".to_owned(),
            "--memory=2g".to_owned(),
            "--cpus=2".to_owned(),
            "-v".to_owned(),
            mount_spec,
            "-w".to_owned(),
            "/workspace".to_owned(),
        ];
        if !allow_network {
            args.push("--network=none".to_owned());
        }
        args.push(clean_image.clone());
        args.push("sleep".to_owned());
        args.push("infinity".to_owned());

        let out = match runtime::run(args, runtime::LONG_OP_TIMEOUT).await {
            Ok(o) => o,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&sb_dir);
                return Err(e);
            }
        };
        if !out.status.success() {
            let _ = std::fs::remove_dir_all(&sb_dir);
            return Err(format!(
                "Failed starting sandbox container: {}",
                redact(String::from_utf8_lossy(&out.stderr).trim())
            ));
        }
        let cid = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (Some(cid), "running".to_owned())
    };

    let meta = SandboxMeta {
        id,
        name: clean_name,
        repo_path: repo_str,
        reference: ref_name,
        base_commit,
        image: clean_image,
        workspace_path: ws_str,
        container_id,
        container_name,
        allow_network,
        workspace_only,
        status,
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    save_sandbox_meta_sync(&root, &meta)?;
    Ok(meta)
}

async fn fetch_live_sandbox_container_states() -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    let Ok(out) = runtime::run(
        vec![
            "ps".to_owned(),
            "-a".to_owned(),
            "--filter".to_owned(),
            "label=io.colimaui.sandbox=true".to_owned(),
            "--format".to_owned(),
            "json".to_owned(),
        ],
        Duration::from_secs(3),
    )
    .await
    else {
        return map;
    };
    if !out.status.success() {
        return map;
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if let (Some(names), Some(state)) = (
                val.get("Names").and_then(Value::as_str),
                val.get("State").and_then(Value::as_str),
            ) {
                map.insert(names.trim().to_owned(), state.trim().to_owned());
            }
        }
    }
    map
}

/// List all local sandboxes, refreshing live Docker container status on a best-effort basis.
pub async fn sandbox_list() -> Result<Vec<SandboxMeta>, String> {
    let root = sandbox_root_dir()?;
    let mut items = Vec::new();
    let entries = std::fs::read_dir(&root)
        .map_err(|e| format!("Failed listing sandboxes in {}: {e}", root.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let meta_path = path.join("meta.json");
        if !meta_path.is_file() {
            continue;
        }
        if let Ok(raw) = std::fs::read_to_string(&meta_path) {
            if let Ok(meta) = serde_json::from_str::<SandboxMeta>(&raw) {
                items.push(meta);
            }
        }
    }

    if items.iter().any(|m| !m.workspace_only && m.container_id.is_some()) {
        let live_states = fetch_live_sandbox_container_states().await;
        if !live_states.is_empty() {
            for item in &mut items {
                if !item.workspace_only {
                    if let Some(st) = live_states.get(&item.container_name) {
                        item.status = st.clone();
                    }
                }
            }
        }
    }

    items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(items)
}

/// Execute a fixed-argv command inside the sandbox container (`docker exec -w /workspace -- <argv...>`).
pub async fn sandbox_exec(id: &str, argv: Vec<String>) -> Result<SandboxExecReport, String> {
    let clean_id = validate_sandbox_id(id)?;
    if argv.is_empty() || argv[0].trim().is_empty() || argv.iter().any(|a| a.contains('\0')) {
        return Err("Execution command argv must not be empty".to_owned());
    }
    let root = sandbox_root_dir()?;
    let meta = load_sandbox_meta_sync(&root, &clean_id)?;
    let cid = meta.container_id.ok_or_else(|| {
        format!("Sandbox '{}' was created in workspace-only mode with no running container", meta.id)
    })?;

    let mut args = vec![
        "exec".to_owned(),
        "-w".to_owned(),
        "/workspace".to_owned(),
        "--".to_owned(),
        cid,
    ];
    args.extend(argv);
    let out = runtime::run(args, SANDBOX_EXEC_TIMEOUT).await?;
    let (stdout, _) = truncate_utf8_bounded(&String::from_utf8_lossy(&out.stdout), 128 * 1024);
    let (stderr, _) = truncate_utf8_bounded(&String::from_utf8_lossy(&out.stderr), 64 * 1024);
    Ok(SandboxExecReport {
        id: clean_id,
        exit_code: out.status.code().unwrap_or(-1),
        stdout,
        stderr,
    })
}

async fn compute_workspace_diff_raw(meta: &SandboxMeta) -> Result<(usize, usize, usize, String), String> {
    let ws = Path::new(&meta.workspace_path);
    if !ws.is_dir() {
        return Err(format!("Sandbox workspace '{}' does not exist", ws.display()));
    }
    let ws_str = ws.to_string_lossy();

    // Mark untracked files intent-to-add inside the isolated workspace so `git diff` captures them.
    let intent_out = run_fixed_cmd(
        "git",
        &["-C", ws_str.as_ref(), "-c", "core.hooksPath=/dev/null", "add", "-N", "."],
        GIT_TIMEOUT,
    )
    .await?;
    if !intent_out.status.success() {
        return Err(format!(
            "Failed indexing sandbox workspace changes: {}",
            redact(String::from_utf8_lossy(&intent_out.stderr).trim())
        ));
    }

    let numstat_out = run_fixed_cmd(
        "git",
        &["-C", ws_str.as_ref(), "diff", "--numstat", "HEAD"],
        GIT_TIMEOUT,
    )
    .await?;
    let mut files_changed = 0usize;
    let mut insertions = 0usize;
    let mut deletions = 0usize;
    if numstat_out.status.success() {
        for line in String::from_utf8_lossy(&numstat_out.stdout).lines() {
            let mut cols = line.split('\t');
            let ins = cols.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            let del = cols.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            if cols.next().is_some() {
                files_changed += 1;
                insertions += ins;
                deletions += del;
            }
        }
    }

    let diff_out = run_fixed_cmd(
        "git",
        &["-C", ws_str.as_ref(), "diff", "--no-color", "HEAD"],
        GIT_TIMEOUT,
    )
    .await?;
    if !diff_out.status.success() {
        return Err(format!(
            "Failed computing sandbox diff: {}",
            redact(String::from_utf8_lossy(&diff_out.stderr).trim())
        ));
    }
    Ok((
        files_changed,
        insertions,
        deletions,
        String::from_utf8_lossy(&diff_out.stdout).into_owned(),
    ))
}

/// Compute unified diff summary between the sandbox baseline commit and current workspace edits.
pub async fn sandbox_diff(id: &str) -> Result<SandboxDiffReport, String> {
    let clean_id = validate_sandbox_id(id)?;
    let root = sandbox_root_dir()?;
    let meta = load_sandbox_meta_sync(&root, &clean_id)?;
    let (files_changed, insertions, deletions, raw_diff) = compute_workspace_diff_raw(&meta).await?;
    let (diff, truncated) = truncate_utf8_bounded(&raw_diff, MAX_PATCH_BYTES);
    Ok(SandboxDiffReport {
        id: meta.id,
        base_commit: meta.base_commit,
        files_changed,
        insertions,
        deletions,
        truncated,
        diff,
    })
}

/// Export a bounded unified Git patch (and SHA-256 digest), optionally writing to a safe file path.
pub async fn sandbox_export_patch(
    id: &str,
    output_path: Option<&str>,
) -> Result<SandboxPatchReport, String> {
    let clean_id = validate_sandbox_id(id)?;
    let root = sandbox_root_dir()?;
    let meta = load_sandbox_meta_sync(&root, &clean_id)?;
    let (files_changed, _, _, raw_diff) = compute_workspace_diff_raw(&meta).await?;
    let (patch, _) = truncate_utf8_bounded(&raw_diff, MAX_PATCH_BYTES);
    let digest = Sha256::digest(patch.as_bytes());
    let sha256: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let bytes = patch.len();

    let written_path = match output_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw_out) => {
            if raw_out.starts_with('-') || raw_out.chars().any(|c| c.is_control()) {
                return Err(format!("Invalid output patch path: {:?}", raw_out));
            }
            let out_p = Path::new(raw_out);
            if out_p
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err(format!(
                    "Parent directory traversal (`..`) is not permitted in output patch path: {:?}",
                    raw_out
                ));
            }
            let file_name = out_p.file_name().ok_or_else(|| {
                format!("Output patch path must include a file name: {:?}", raw_out)
            })?;
            let parent = match out_p.parent() {
                Some(p) if !p.as_os_str().is_empty() => p,
                _ => Path::new("."),
            };
            let canon_parent = std::fs::canonicalize(parent).map_err(|e| {
                format!(
                    "Output patch parent directory '{}' is invalid: {e}",
                    parent.display()
                )
            })?;
            let canon_out = canon_parent.join(file_name);
            if is_forbidden_repo_path(&canon_parent) || is_forbidden_repo_path(&canon_out) {
                return Err("Refusing to write patch into a sensitive host location".to_owned());
            }
            if std::fs::symlink_metadata(&canon_out)
                .is_ok_and(|meta| meta.file_type().is_symlink())
            {
                return Err(format!(
                    "Refusing to overwrite symlink at patch output path '{}'",
                    canon_out.display()
                ));
            }
            path_util::write_private_file(&canon_out, patch.as_bytes()).map_err(|e| {
                format!("Failed writing patch to '{}': {e}", canon_out.display())
            })?;
            Some(canon_out.to_string_lossy().into_owned())
        }
        None => None,
    };

    Ok(SandboxPatchReport {
        id: meta.id,
        base_commit: meta.base_commit,
        files_changed,
        bytes,
        sha256,
        patch,
        written_path,
    })
}

/// Check or apply the sandbox's unified patch cleanly onto the target Git repository.
pub async fn sandbox_apply_patch(
    id: &str,
    repo_override: Option<&str>,
    dry_run: bool,
) -> Result<SandboxApplyReport, String> {
    let clean_id = validate_sandbox_id(id)?;
    let root = sandbox_root_dir()?;
    let meta = load_sandbox_meta_sync(&root, &clean_id)?;
    let target_repo = match repo_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => validate_repo_dir(raw)?,
        None => validate_repo_dir(&meta.repo_path)?,
    };
    ensure_git_repo(&target_repo).await?;

    let (files_changed, _, _, raw_diff) = compute_workspace_diff_raw(&meta).await?;
    let (diff_preview, _) = truncate_utf8_bounded(&raw_diff, MAX_PATCH_BYTES);
    if raw_diff.trim().is_empty() {
        return Ok(SandboxApplyReport {
            id: meta.id,
            repo_path: target_repo.to_string_lossy().into_owned(),
            dry_run,
            can_apply: false,
            applied: false,
            message: "No changes to apply from sandbox workspace".to_owned(),
            files_changed: 0,
            diff: String::new(),
        });
    }

    if raw_diff.len() > MAX_PATCH_BYTES {
        return Err(format!(
            "Sandbox patch ({} bytes) exceeds maximum allowed patch size ({MAX_PATCH_BYTES} bytes)",
            raw_diff.len()
        ));
    }

    let (sb_dir, _) = sandbox_dir_and_meta_path(&root, &meta.id)?;
    let patch_file = sb_dir.join(".apply.patch");
    path_util::write_private_file(&patch_file, raw_diff.as_bytes())
        .map_err(|e| format!("Failed staging temporary patch file: {e}"))?;

    let target_str = target_repo.to_string_lossy().into_owned();
    let patch_str = patch_file.to_string_lossy().into_owned();

    let check_out = run_fixed_cmd(
        "git",
        &[
            "-C",
            &target_str,
            "-c",
            "core.hooksPath=/dev/null",
            "apply",
            "--check",
            &patch_str,
        ],
        GIT_TIMEOUT,
    )
    .await;

    let check_res = match check_out {
        Ok(out) => out,
        Err(e) => {
            let _ = std::fs::remove_file(&patch_file);
            return Err(e);
        }
    };

    if !check_res.status.success() {
        let _ = std::fs::remove_file(&patch_file);
        let msg = redact(String::from_utf8_lossy(&check_res.stderr).trim());
        return Ok(SandboxApplyReport {
            id: meta.id,
            repo_path: target_str,
            dry_run,
            can_apply: false,
            applied: false,
            message: if msg.is_empty() {
                "git apply --check failed cleanly".to_owned()
            } else {
                msg
            },
            files_changed,
            diff: diff_preview,
        });
    }

    if dry_run {
        let _ = std::fs::remove_file(&patch_file);
        return Ok(SandboxApplyReport {
            id: meta.id,
            repo_path: target_str,
            dry_run: true,
            can_apply: true,
            applied: false,
            message: format!("Patch applies cleanly ({files_changed} file(s)); dry-run only"),
            files_changed,
            diff: diff_preview,
        });
    }

    let apply_out = run_fixed_cmd(
        "git",
        &[
            "-C",
            &target_str,
            "-c",
            "core.hooksPath=/dev/null",
            "apply",
            &patch_str,
        ],
        GIT_TIMEOUT,
    )
    .await;
    let _ = std::fs::remove_file(&patch_file);
    let apply_res = apply_out?;
    if !apply_res.status.success() {
        return Err(format!(
            "`git apply` failed: {}",
            redact(String::from_utf8_lossy(&apply_res.stderr).trim())
        ));
    }

    Ok(SandboxApplyReport {
        id: meta.id,
        repo_path: target_str,
        dry_run: false,
        can_apply: true,
        applied: true,
        message: format!("Applied sandbox patch ({files_changed} file(s))"),
        files_changed,
        diff: diff_preview,
    })
}

/// Remove a sandbox's container (if running) and delete its isolated workspace.
pub async fn sandbox_remove(id: &str) -> Result<Value, String> {
    let clean_id = validate_sandbox_id(id)?;
    let root = sandbox_root_dir()?;
    let meta = load_sandbox_meta_sync(&root, &clean_id)?;
    if let Some(ref cid) = meta.container_id {
        let _ = runtime::run(
            vec!["rm".to_owned(), "-f".to_owned(), "--".to_owned(), cid.clone()],
            Duration::from_secs(10),
        )
        .await;
    }
    let (sb_dir, _) = sandbox_dir_and_meta_path(&root, &clean_id)?;
    assert_path_within(&root, &sb_dir)?;
    std::fs::remove_dir_all(&sb_dir)
        .map_err(|e| format!("Failed removing sandbox '{}': {e}", clean_id))?;
    Ok(json!({
        "removed": true,
        "id": clean_id,
    }))
}

/// Build an MCP client snippet pinned strictly to either a single sandbox ID or a repository path.
pub async fn sandbox_mcp_config(scope: &str, target: &str) -> Result<SandboxMcpConfigReport, String> {
    let clean_scope = scope.trim().to_ascii_lowercase();
    let (flag, clean_target) = match clean_scope.as_str() {
        "sandbox" => {
            let root = sandbox_root_dir()?;
            let meta = load_sandbox_meta_sync(&root, target)?;
            ("--sandbox", meta.id)
        }
        "repo" => {
            let canon = validate_repo_dir(target)?;
            ensure_git_repo(&canon).await?;
            ("--repo", canon.to_string_lossy().into_owned())
        }
        other => {
            return Err(format!(
                "Invalid MCP scope '{other}'. Expected 'sandbox' or 'repo'"
            ));
        }
    };

    let args = vec![
        "sandbox".to_owned(),
        "mcp".to_owned(),
        flag.to_owned(),
        clean_target.clone(),
    ];
    let server_key = format!("colima-sandbox-{clean_scope}");
    let mcp_servers_json = json!({
        "mcpServers": {
            server_key: {
                "command": "cui",
                "args": args,
            }
        }
    });

    Ok(SandboxMcpConfigReport {
        scope: clean_scope,
        target: clean_target,
        command: "cui".to_owned(),
        args: args.clone(),
        mcp_servers_json,
    })
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_err(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    })
}

fn scoped_tools_manifest() -> Vec<Value> {
    vec![
        json!({
            "name": "sandbox_list",
            "description": "List AI coding sandboxes within the pinned scope.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "sandbox_exec",
            "description": "Run a fixed-argv command inside a sandbox container within scope.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "argv": { "type": "array", "items": { "type": "string" }, "minItems": 1 }
                },
                "required": ["id", "argv"]
            }
        }),
        json!({
            "name": "sandbox_diff",
            "description": "Inspect unified diff of changes inside a sandbox within scope.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            }
        }),
        json!({
            "name": "sandbox_export_patch",
            "description": "Export a bounded unified patch for a sandbox within scope.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            }
        }),
        json!({
            "name": "sandbox_apply_patch",
            "description": "Check or apply a sandbox patch to its pinned host repository.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "repo": { "type": "string" },
                    "dryRun": { "type": "boolean" }
                },
                "required": ["id"]
            }
        }),
    ]
}

fn mcp_text_result(val: Value) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string()),
            }
        ],
        "structuredContent": val,
    })
}

fn authorize_scoped_sandbox(
    id: &str,
    scope: &ScopedSandboxMcpScope,
) -> Result<SandboxMeta, String> {
    let clean_id = validate_sandbox_id(id)?;
    if let ScopedSandboxMcpScope::Sandbox(allowed_id) = scope {
        if clean_id != *allowed_id {
            return Err("Scope violation: sandbox id is outside pinned MCP scope".to_owned());
        }
    }
    let root = sandbox_root_dir()?;
    let meta = load_sandbox_meta_sync(&root, &clean_id)?;
    if !scope.allows_meta(&meta) {
        return Err("Scope violation: sandbox is outside pinned MCP repository scope".to_owned());
    }
    Ok(meta)
}

/// Process a single JSON-RPC 2.0 request under strict `ScopedSandboxMcpScope` enforcement.
/// Returns `None` for JSON-RPC notifications (no `id` field).
pub async fn handle_scoped_mcp_request(
    req: &Value,
    scope: &ScopedSandboxMcpScope,
) -> Option<Value> {
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let id = match req.get("id") {
        Some(v) if !v.is_null() => v.clone(),
        _ => return None,
    };

    match method {
        "initialize" => Some(jsonrpc_ok(
            id,
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "colima-ui-sandbox-mcp",
                    "version": env!("CARGO_PKG_VERSION"),
                }
            }),
        )),
        "ping" => Some(jsonrpc_ok(id, json!({}))),
        "tools/list" => Some(jsonrpc_ok(id, json!({ "tools": scoped_tools_manifest() }))),
        "tools/call" => {
            let params = req.get("params").and_then(Value::as_object);
            let tool_name = params
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let args = params
                .and_then(|p| p.get("arguments"))
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();

            match tool_name {
                "sandbox_list" => match sandbox_list().await {
                    Ok(items) => {
                        let filtered: Vec<SandboxMeta> =
                            items.into_iter().filter(|m| scope.allows_meta(m)).collect();
                        Some(jsonrpc_ok(id, mcp_text_result(json!(filtered))))
                    }
                    Err(e) => Some(jsonrpc_err(id, -32000, &e)),
                },
                "sandbox_exec" => {
                    let sb_id = args.get("id").and_then(Value::as_str).unwrap_or("");
                    if let Err(e) = authorize_scoped_sandbox(sb_id, scope) {
                        return Some(jsonrpc_err(id, -32602, &e));
                    }
                    let argv: Vec<String> = args
                        .get("argv")
                        .and_then(Value::as_array)
                        .map_or_default(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        });
                    match sandbox_exec(sb_id, argv).await {
                        Ok(res) => Some(jsonrpc_ok(id, mcp_text_result(json!(res)))),
                        Err(e) => Some(jsonrpc_err(id, -32602, &e)),
                    }
                }
                "sandbox_diff" => {
                    let sb_id = args.get("id").and_then(Value::as_str).unwrap_or("");
                    if let Err(e) = authorize_scoped_sandbox(sb_id, scope) {
                        return Some(jsonrpc_err(id, -32602, &e));
                    }
                    match sandbox_diff(sb_id).await {
                        Ok(res) => Some(jsonrpc_ok(id, mcp_text_result(json!(res)))),
                        Err(e) => Some(jsonrpc_err(id, -32602, &e)),
                    }
                }
                "sandbox_export_patch" => {
                    let sb_id = args.get("id").and_then(Value::as_str).unwrap_or("");
                    if let Err(e) = authorize_scoped_sandbox(sb_id, scope) {
                        return Some(jsonrpc_err(id, -32602, &e));
                    }
                    match sandbox_export_patch(sb_id, None).await {
                        Ok(res) => Some(jsonrpc_ok(id, mcp_text_result(json!(res)))),
                        Err(e) => Some(jsonrpc_err(id, -32602, &e)),
                    }
                }
                "sandbox_apply_patch" => {
                    let sb_id = args.get("id").and_then(Value::as_str).unwrap_or("");
                    let meta = match authorize_scoped_sandbox(sb_id, scope) {
                        Ok(m) => m,
                        Err(e) => return Some(jsonrpc_err(id, -32602, &e)),
                    };
                    let repo_override = args.get("repo").and_then(Value::as_str);
                    if let Some(rp) = repo_override.map(str::trim).filter(|s| !s.is_empty()) {
                        match validate_repo_dir(rp) {
                            Ok(canon) => {
                                if let ScopedSandboxMcpScope::Repo(allowed_repo) = scope {
                                    if canon != *allowed_repo {
                                        return Some(jsonrpc_err(
                                            id,
                                            -32602,
                                            "Scope violation: target repo is outside pinned MCP scope",
                                        ));
                                    }
                                } else {
                                    let meta_canon = std::fs::canonicalize(&meta.repo_path)
                                        .unwrap_or_else(|_| PathBuf::from(&meta.repo_path));
                                    if canon != meta_canon {
                                        return Some(jsonrpc_err(
                                            id,
                                            -32602,
                                            "Scope violation: target repo does not match pinned sandbox repository",
                                        ));
                                    }
                                }
                            }
                            Err(e) => return Some(jsonrpc_err(id, -32602, &e)),
                        }
                    }
                    let dry_run = args.get("dryRun").and_then(Value::as_bool).unwrap_or(true);
                    match sandbox_apply_patch(sb_id, repo_override, dry_run).await {
                        Ok(res) => Some(jsonrpc_ok(id, mcp_text_result(json!(res)))),
                        Err(e) => Some(jsonrpc_err(id, -32602, &e)),
                    }
                }
                other => Some(jsonrpc_err(
                    id,
                    -32602,
                    &format!("Unknown scoped sandbox MCP tool: {other}"),
                )),
            }
        }
        other => Some(jsonrpc_err(
            id,
            -32601,
            &format!("Method not found: {other}"),
        )),
    }
}

/// Serve the scoped sandbox MCP server over line-delimited stdio (`cui sandbox mcp`).
pub async fn serve_scoped_mcp_stdio(scope: ScopedSandboxMcpScope) -> Result<(), String> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    while let Some(line) = lines
        .next_line()
        .await
        .map_err(|e| format!("Failed reading MCP stdin: {e}"))?
    {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = jsonrpc_err(Value::Null, -32700, &format!("Parse error: {e}"));
                let out_line = format!("{err_resp}\n");
                stdout
                    .write_all(out_line.as_bytes())
                    .await
                    .map_err(|err| format!("Failed writing MCP stdout: {err}"))?;
                stdout
                    .flush()
                    .await
                    .map_err(|err| format!("Failed flushing MCP stdout: {err}"))?;
                continue;
            }
        };

        if let Some(resp) = handle_scoped_mcp_request(&req, &scope).await {
            let out_line = format!("{resp}\n");
            stdout
                .write_all(out_line.as_bytes())
                .await
                .map_err(|err| format!("Failed writing MCP stdout: {err}"))?;
            stdout
                .flush()
                .await
                .map_err(|err| format!("Failed flushing MCP stdout: {err}"))?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_temp_git_repo(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cui-test-git-{label}-{}",
            uuid::Uuid::now_v7().simple()
        ));
        std::fs::create_dir_all(&dir).expect("create temp repo");
        std::fs::write(dir.join("README.md"), "# initial\n").expect("write README");
        let dir_s = dir.to_string_lossy().into_owned();
        for args in [
            vec!["-C", &dir_s, "init", "-q"],
            vec!["-C", &dir_s, "-c", "core.hooksPath=/dev/null", "add", "."],
            vec![
                "-C",
                &dir_s,
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@colima.local",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "-q",
                "-m",
                "init",
            ],
        ] {
            let out = std::process::Command::new("git")
                .args(args)
                .output()
                .expect("run git");
            assert!(out.status.success(), "git setup failed: {:?}", out);
        }
        std::fs::canonicalize(&dir).expect("canonicalize repo")
    }

    #[tokio::test]
    async fn sandbox_rejects_sensitive_paths_and_bad_names() {
        assert!(sandbox_branches("-rf").await.is_err());
        assert!(sandbox_branches("/etc").await.is_err());
        assert!(
            sandbox_create(
                "../bad".to_owned(),
                "/tmp".to_owned(),
                None,
                None,
                false,
                true
            )
            .await
            .is_err()
        );
        assert!(validate_sandbox_id("not-sb-id").is_err());
        assert!(validate_sandbox_id("sb-../escape").is_err());
    }

    #[tokio::test]
    async fn sandbox_git_lifecycle_diff_patch_apply_and_scoped_mcp() {
        let repo_a = init_temp_git_repo("a");
        let repo_b = init_temp_git_repo("b");
        let repo_a_str = repo_a.to_string_lossy().into_owned();
        let repo_b_str = repo_b.to_string_lossy().into_owned();

        let branches = sandbox_branches(&repo_a_str).await.expect("branches");
        assert!(!branches.is_empty());

        let sb_a = sandbox_create(
            "agent-fix-a".to_owned(),
            repo_a_str.clone(),
            None,
            None,
            false,
            true,
        )
        .await
        .expect("create sb_a");
        let sb_b = sandbox_create(
            "agent-fix-b".to_owned(),
            repo_b_str.clone(),
            None,
            None,
            false,
            true,
        )
        .await
        .expect("create sb_b");
        assert_ne!(
            sb_a.id, sb_b.id,
            "back-to-back sandboxes must receive distinct IDs"
        );

        // Edit inside isolated workspace A only.
        std::fs::write(
            Path::new(&sb_a.workspace_path).join("README.md"),
            "# initial\npatched by agent\n",
        )
        .expect("edit README in sandbox");
        std::fs::write(
            Path::new(&sb_a.workspace_path).join("NEW_FILE.txt"),
            "hello sandbox\n",
        )
        .expect("create NEW_FILE in sandbox");

        let diff = sandbox_diff(&sb_a.id).await.expect("diff");
        assert_eq!(diff.files_changed, 2);
        assert!(diff.diff.contains("patched by agent"));
        assert!(diff.diff.contains("hello sandbox"));

        let patch = sandbox_export_patch(&sb_a.id, None).await.expect("export patch");
        assert_eq!(patch.files_changed, 2);
        assert_eq!(patch.sha256.len(), 64);

        let dry = sandbox_apply_patch(&sb_a.id, None, true)
            .await
            .expect("dry apply");
        assert!(dry.can_apply);
        assert!(!dry.applied);
        assert!(!repo_a.join("NEW_FILE.txt").exists());

        let applied = sandbox_apply_patch(&sb_a.id, None, false)
            .await
            .expect("apply patch");
        assert!(applied.applied);
        assert!(repo_a.join("NEW_FILE.txt").exists());
        assert!(
            std::fs::read_to_string(repo_a.join("README.md"))
                .unwrap()
                .contains("patched by agent")
        );

        // Verify Scoped MCP rejects cross-sandbox / cross-repo calls.
        let scope_sb_a = ScopedSandboxMcpScope::Sandbox(sb_a.id.clone());
        let list_resp = handle_scoped_mcp_request(
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"sandbox_list","arguments":{}}}),
            &scope_sb_a,
        )
        .await
        .expect("list resp");
        let listed = list_resp["result"]["structuredContent"]
            .as_array()
            .expect("listed array");
        assert!(listed.iter().all(|item| item["id"] == sb_a.id));
        assert!(!listed.iter().any(|item| item["id"] == sb_b.id));

        let blocked = handle_scoped_mcp_request(
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"sandbox_diff","arguments":{"id":sb_b.id}}}),
            &scope_sb_a,
        )
        .await
        .expect("blocked resp");
        assert!(blocked.get("error").is_some(), "cross-sandbox must fail closed");

        let scope_repo_a = ScopedSandboxMcpScope::Repo(repo_a.clone());
        let cross_repo = handle_scoped_mcp_request(
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"sandbox_apply_patch","arguments":{"id":sb_a.id,"repo":repo_b_str,"dryRun":true}}}),
            &scope_repo_a,
        )
        .await
        .expect("cross repo resp");
        assert!(cross_repo.get("error").is_some(), "cross-repo apply must fail closed");

        let cfg = sandbox_mcp_config("sandbox", &sb_a.id).await.expect("mcp config");
        assert_eq!(cfg.args, vec!["sandbox", "mcp", "--sandbox", &sb_a.id]);

        let _ = sandbox_remove(&sb_a.id).await;
        let _ = sandbox_remove(&sb_b.id).await;
        let _ = std::fs::remove_dir_all(&repo_a);
        let _ = std::fs::remove_dir_all(&repo_b);
    }

    #[tokio::test]
    async fn export_patch_rejects_parent_traversal_and_symlink_targets() {
        let base = std::env::temp_dir().join(format!(
            "cui-test-sb-export-sec-{}",
            uuid::Uuid::now_v7().simple()
        ));
        let repo = base.join("repo");
        let out_dir = base.join("out");
        std::fs::create_dir_all(&repo).expect("create repo");
        std::fs::create_dir_all(&out_dir).expect("create out_dir");

        let repo_str = repo.to_string_lossy().into_owned();
        for args in [
            vec!["-C", &repo_str, "init", "-q"],
            vec!["-C", &repo_str, "-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "--allow-empty", "-m", "init"],
        ] {
            let out = run_fixed_cmd("git", &args, GIT_TIMEOUT).await.expect("git");
            assert!(out.status.success());
        }

        let sb = sandbox_create(
            "sec-patch-sb".to_owned(),
            repo_str,
            None,
            None,
            false,
            true,
        )
        .await
        .expect("create workspace-only sandbox");

        std::fs::write(Path::new(&sb.workspace_path).join("note.txt"), "hi\n").expect("write");

        let traversal = out_dir.join("../escaped.patch");
        let err_trav = sandbox_export_patch(&sb.id, Some(&traversal.to_string_lossy()))
            .await
            .expect_err(".. traversal must be rejected");
        assert!(err_trav.contains("Parent directory traversal"));

        #[cfg(unix)]
        {
            let real_target = out_dir.join("real.txt");
            std::fs::write(&real_target, b"keep-me").expect("write real");
            let sym_path = out_dir.join("sym.patch");
            std::os::unix::fs::symlink(&real_target, &sym_path).expect("symlink");
            let err_sym = sandbox_export_patch(&sb.id, Some(&sym_path.to_string_lossy()))
                .await
                .expect_err("symlink target must be rejected");
            assert!(err_sym.contains("symlink"));
            assert_eq!(std::fs::read(&real_target).unwrap(), b"keep-me");
        }

        let good_path = out_dir.join("good.patch");
        let report = sandbox_export_patch(&sb.id, Some(&good_path.to_string_lossy()))
            .await
            .expect("valid patch export");
        assert!(report.written_path.is_some());
        assert!(good_path.is_file());

        let _ = sandbox_remove(&sb.id).await;
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn next_sandbox_id_produces_distinct_valid_ids() {
        let mut seen = std::collections::HashSet::with_capacity(64);
        for _ in 0..64 {
            let id = next_sandbox_id();
            assert!(
                validate_sandbox_id(&id).is_ok(),
                "generated sandbox ID should pass validation: {id}"
            );
            assert!(seen.insert(id), "sandbox ID collided within 64 generations");
        }
        assert_eq!(seen.len(), 64);
    }
}
