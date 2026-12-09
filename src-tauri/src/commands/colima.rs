use serde::{Deserialize, Serialize};
use std::process::Command;

/// Represents a Colima instance from `colima list --json`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColimaInstance {
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub cpus: u32,
    #[serde(default)]
    pub memory: u64,
    #[serde(default)]
    pub disk: u64,
    #[serde(default)]
    pub runtime: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub kubernetes: bool,
}

/// Extended status info from `colima status --json --extended`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceStatus {
    pub profile: String,
    pub status: String,
    pub arch: String,
    pub runtime: String,
    pub port_forwarding: String,
    #[serde(default)]
    pub cpu_usage: String,
    #[serde(default)]
    pub memory_usage: String,
    #[serde(default)]
    pub disk_usage: String,
    #[serde(default)]
    pub address: String,
}

pub const ONE_GIB_BYTES: u64 = 1_073_741_824;

/// Normalizes byte amounts to GiB integers.
/// If `val >= 1 GiB` (1_073_741_824 bytes), converts to GiB integer (`val / 1_073_741_824`, minimum 1 GiB).
/// Otherwise returns `val` as-is.
pub fn normalize_bytes_to_gib(val: u64) -> u64 {
    if val >= ONE_GIB_BYTES {
        std::cmp::max(1, val / ONE_GIB_BYTES)
    } else {
        val
    }
}

/// Start instance configuration
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StartConfig {
    #[serde(default)]
    pub profile: String,
    #[serde(default)]
    pub runtime: String,
    #[serde(default)]
    pub cpus: u32,
    #[serde(default)]
    pub memory: u64,
    #[serde(default)]
    pub disk: u64,
    #[serde(default)]
    pub vm_type: String,
    #[serde(default)]
    pub kubernetes: bool,
    #[serde(default)]
    pub kubernetes_version: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub mount_type: String,
    #[serde(default)]
    pub mounts: Vec<String>,
    #[serde(default)]
    pub dns: Vec<String>,
    #[serde(default)]
    pub network_address: bool,
}

impl StartConfig {
    pub fn normalize_resources(&mut self) {
        self.memory = normalize_bytes_to_gib(self.memory);
        self.disk = normalize_bytes_to_gib(self.disk);
    }
}

pub(crate) fn colima_cmd() -> Command {
    let resolved = crate::path_util::resolve_binary("colima");
    let mut cmd = Command::new(&resolved);
    crate::path_util::apply_path_to_cmd(&mut cmd);
    cmd
}

/// List all Colima instances
/// Uses the fast filesystem reader (shared with API server) for consistency.
#[tauri::command]
pub async fn list_instances() -> Result<Vec<ColimaInstance>, crate::error::ColimaError> {
    crate::helpers::run_blocking(|| Ok(crate::instance_reader::list_instances_fast()))
        .await
        .map_err(crate::error::ColimaError::from)
}

/// Does this profile already have a colima.yaml?
///
/// The answer decides whether `start_instance` may pass resource flags — see
/// the doc comment there.
fn profile_config_exists(profile: &str) -> bool {
    let profile = if profile.is_empty() { "default" } else { profile };
    crate::instance_reader::colima_home()
        .join(profile)
        .join("colima.yaml")
        .exists()
}

/// Start a Colima instance.
///
/// # Why the flags are conditional
///
/// colima.yaml is the single source of truth for a profile's resources. The
/// config page in Settings edits it directly, and colima re-reads it on every
/// `colima start`.
///
/// If this function always passed `--cpu`/`--memory`/`--disk`, those flags
/// would win and colima would write them back into colima.yaml — so a user who
/// raised CPU in Settings and then pressed Start would watch the change revert,
/// with nothing on screen explaining why.
///
/// So the flags are only passed when there is no colima.yaml to read: the
/// first launch of a new profile, which is the one moment the wizard's answers
/// are the only information that exists. After that the file wins.
/// `start_instance_saved` takes the same position for the tray.
#[tauri::command]
pub async fn start_instance(mut config: StartConfig) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&config.profile)
        .map_err(crate::error::ColimaError::validation)?;
    config.normalize_resources();
    let is_first_start = !profile_config_exists(&config.profile);
    crate::docker_state::notify_instance_started(&config.profile);
    // The block below takes ownership, so what the record needs is kept here.
    let logged_profile = config.profile.clone();
    let result = async move {
    // `colima start` blocks for 60-120s — run on thread pool to avoid starving tokio
    tokio::task::spawn_blocking(move || {
        let mut args = vec!["start".to_string()];

        if config.profile != "default" && !config.profile.is_empty() {
            args.push("--profile".to_string());
            args.push(config.profile.clone());
        }

        if is_first_start {
            const VALID_RUNTIMES: &[&str] = &["docker", "containerd", "incus"];
            const VALID_VM_TYPES: &[&str] = &["qemu", "vz", "krunkit"];
            const VALID_MOUNT_TYPES: &[&str] = &["sshfs", "9p", "virtiofs"];
            const VALID_ARCHES: &[&str] = &["aarch64", "x86_64", "host"];

            if !config.runtime.is_empty() && !VALID_RUNTIMES.contains(&config.runtime.as_str()) {
                return Err(crate::error::ColimaError::validation(format!(
                    "Invalid runtime: {:?}",
                    config.runtime
                )));
            }
            if !config.vm_type.is_empty() && !VALID_VM_TYPES.contains(&config.vm_type.as_str()) {
                return Err(crate::error::ColimaError::validation(format!(
                    "Invalid vm_type: {:?}",
                    config.vm_type
                )));
            }
            if !config.mount_type.is_empty()
                && !VALID_MOUNT_TYPES.contains(&config.mount_type.as_str())
            {
                return Err(crate::error::ColimaError::validation(format!(
                    "Invalid mount_type: {:?}",
                    config.mount_type
                )));
            }
            if !config.arch.is_empty() && !VALID_ARCHES.contains(&config.arch.as_str()) {
                return Err(crate::error::ColimaError::validation(format!(
                    "Invalid arch: {:?}",
                    config.arch
                )));
            }
            for mount in &config.mounts {
                crate::validation::validate_bind_mount_spec(mount)
                    .map_err(crate::error::ColimaError::validation)?;
            }
            for dns in &config.dns {
                if dns.parse::<std::net::IpAddr>().is_err() {
                    return Err(crate::error::ColimaError::validation(format!(
                        "Invalid DNS IP address: {:?}",
                        dns
                    )));
                }
            }
            if !config.kubernetes_version.is_empty()
                && (config.kubernetes_version.starts_with('-')
                    || !config.kubernetes_version.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '_' | '-')
                    }))
            {
                return Err(crate::error::ColimaError::validation(format!(
                    "Invalid kubernetes_version: {:?}",
                    config.kubernetes_version
                )));
            }

            args.push("--runtime".to_string());
            args.push(config.runtime);

            args.push("--cpu".to_string());
            args.push(config.cpus.to_string());

            args.push("--memory".to_string());
            args.push(config.memory.to_string());

            args.push("--disk".to_string());
            args.push(config.disk.to_string());

            if !config.vm_type.is_empty() {
                args.push("--vm-type".to_string());
                args.push(config.vm_type);
            }

            if !config.arch.is_empty() {
                args.push("--arch".to_string());
                args.push(config.arch);
            }

            if !config.mount_type.is_empty() {
                args.push("--mount-type".to_string());
                args.push(config.mount_type);
            }

            for mount in &config.mounts {
                args.push("--mount".to_string());
                args.push(mount.clone());
            }

            for dns in &config.dns {
                args.push("--dns".to_string());
                args.push(dns.clone());
            }

            if config.network_address {
                args.push("--network-address".to_string());
            }

            if config.kubernetes {
                args.push("--kubernetes".to_string());
                if !config.kubernetes_version.is_empty() {
                    args.push("--kubernetes-version".to_string());
                    args.push(config.kubernetes_version);
                }
            }
        }

        let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let display = format!("colima {}", args.join(" "));
        let output = colima_cmd()
            .args(&args_ref)
            .output()
            .map_err(|e| crate::error::ColimaError::internal(format!("Failed to start colima: {}", e)))?;

        if !output.status.success() {
            // Carries the command and exit code, not just the message, so the
            // error panel can show what actually ran.
            return Err(crate::helpers::error_from_output(&display, &output));
        }

        Ok(format!(
            "Instance '{}' started successfully",
            config.profile
        ))
    })
    .await
    .map_err(|e| crate::error::ColimaError::internal(format!("Task join error: {}", e)))?
    }
    .await;

    crate::commands::activity::record(
        crate::commands::activity::ActivityEntry::new(
            crate::commands::activity::ActivityKind::Lifecycle,
            "start",
            "instance",
            &logged_profile,
        )
        .outcome_of(&result),
    );

    result
}

/// Start a Colima instance using the settings already saved for that profile.
///
/// Deliberately passes no resource flags: the tray has no UI to choose CPU or
/// memory, and `colima start --profile X` reuses what the profile was last
/// configured with. Passing defaults here would silently resize the user's VM.
pub async fn start_instance_cli(profile: String) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile).map_err(crate::error::ColimaError::validation)?;
    crate::docker_state::notify_instance_started(&profile);
    tokio::task::spawn_blocking(move || {
        let mut args = vec!["start".to_string()];
        if profile != "default" && !profile.is_empty() {
            args.push("--profile".to_string());
            args.push(profile.clone());
        }

        let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let display = format!("colima {}", args.join(" "));
        let output = colima_cmd()
            .args(&args_ref)
            .output()
            .map_err(|e| crate::error::ColimaError::internal(format!("Failed to start colima: {}", e)))?;

        if !output.status.success() {
            return Err(crate::helpers::error_from_output(&display, &output));
        }

        Ok(format!("Instance '{}' started", profile))
    })
    .await
    .map_err(|e| crate::error::ColimaError::internal(format!("Task join error: {}", e)))?
}

/// Stop a Colima instance (CLI-only, no Tauri state).
/// Used by HTTP route handlers which don't have access to Tauri managed state.
pub async fn stop_instance_cli(profile: String, force: bool) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile).map_err(crate::error::ColimaError::validation)?;
    crate::docker_state::notify_instance_stopping(&profile);
    tokio::task::spawn_blocking(move || {
        let mut args = vec!["stop".to_string()];
        if profile != "default" && !profile.is_empty() {
            args.push("--profile".to_string());
            args.push(profile.clone());
        }
        if force {
            args.push("--force".to_string());
        }

        let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let display = format!("colima {}", args.join(" "));
        let output = colima_cmd()
            .args(&args_ref)
            .output()
            .map_err(|e| format!("Failed to stop colima: {}", e))?;

        if !output.status.success() {
            return Err(crate::helpers::error_from_output(&display, &output));
        }

        Ok(format!("Instance '{}' stopped", profile))
    })
    .await
    .map_err(|e| crate::error::ColimaError::internal(format!("Task join error: {}", e)))?
}

/// Delete a Colima instance (CLI-only, no Tauri state).
/// Used by HTTP route handlers which don't have access to Tauri managed state.
pub async fn delete_instance_cli(profile: String, force: bool) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile).map_err(crate::error::ColimaError::validation)?;
    crate::docker_state::notify_instance_stopping(&profile);
    tokio::task::spawn_blocking(move || {
        let mut args = vec!["delete".to_string()];
        if profile != "default" && !profile.is_empty() {
            args.push("--profile".to_string());
            args.push(profile.clone());
        }
        if force {
            args.push("--force".to_string());
        }

        let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let display = format!("colima {}", args.join(" "));
        let output = colima_cmd()
            .args(&args_ref)
            .output()
            .map_err(|e| format!("Failed to delete colima: {}", e))?;

        if !output.status.success() {
            return Err(crate::helpers::error_from_output(&display, &output));
        }

        Ok(format!("Instance '{}' deleted", profile))
    })
    .await
    .map_err(|e| crate::error::ColimaError::internal(format!("Task join error: {}", e)))?
}

/// Stateless inner helper for stopping a Colima instance (clears shared Bollard state & notifies bus).
pub async fn stop_instance_inner(
    profile: String,
    force: bool,
) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile)
        .map_err(crate::error::ColimaError::validation)?;
    crate::docker_state::notify_instance_stopping(&profile);
    let logged_profile = profile.clone();
    let result = async move {
        if let Some(docker_state) = crate::docker_state::global_docker_state() {
            let mut lock = docker_state.write().await;
            lock.docker = None;
            lock.containers_cache = vec![];
            lock.images_cache = vec![];
            lock.suppressed = true;
        }
        crate::sse::emit_all("docker-connection-lost", &serde_json::json!({}));
        crate::sse::emit_all(
            "docker-state-updated",
            &serde_json::json!({
                "containers": [],
                "images": []
            }),
        );

        tokio::task::spawn_blocking(move || {
            let mut args = vec!["stop".to_string()];

            if profile != "default" && !profile.is_empty() {
                args.push("--profile".to_string());
                args.push(profile.clone());
            }

            if force {
                args.push("--force".to_string());
            }

            let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let output = colima_cmd()
                .args(&args_ref)
                .output()
                .map_err(|e| format!("Failed to stop colima: {}", e))?;

            if !output.status.success() {
                return Err(format!(
                    "colima stop failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                ));
            }

            Ok(format!("Instance '{}' stopped", profile))
        })
        .await
        .map_err(|e| format!("Task join error: {}", e))?
    }
    .await;

    crate::commands::activity::record(
        crate::commands::activity::ActivityEntry::new(
            crate::commands::activity::ActivityKind::Lifecycle,
            "stop",
            "instance",
            &logged_profile,
        )
        .outcome_of(&result),
    );

    result.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// Stop a Colima instance
#[tauri::command]
pub async fn stop_instance(
    app: tauri::AppHandle,
    docker_state: tauri::State<'_, std::sync::Arc<tokio::sync::RwLock<crate::docker_state::DockerState>>>,
    profile: String,
    force: bool,
) -> Result<String, crate::error::ColimaError> {
    let _ = (&app, &docker_state);
    stop_instance_inner(profile, force).await
}

/// Stateless inner helper for deleting a Colima instance.
pub async fn delete_instance_inner(
    profile: String,
    force: bool,
) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile)
        .map_err(crate::error::ColimaError::validation)?;
    crate::docker_state::notify_instance_stopping(&profile);
    let logged_profile = profile.clone();
    let result = async move {
        if let Some(docker_state) = crate::docker_state::global_docker_state() {
            let mut lock = docker_state.write().await;
            lock.docker = None;
            lock.containers_cache = vec![];
            lock.images_cache = vec![];
            lock.suppressed = true;
        }
        crate::sse::emit_all("docker-connection-lost", &serde_json::json!({}));
        crate::sse::emit_all(
            "docker-state-updated",
            &serde_json::json!({
                "containers": [],
                "images": []
            }),
        );

        tokio::task::spawn_blocking(move || {
            let mut args = vec!["delete".to_string()];

            if profile != "default" && !profile.is_empty() {
                args.push("--profile".to_string());
                args.push(profile.clone());
            }

            if force {
                args.push("--force".to_string());
            }

            let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let output = colima_cmd()
                .args(&args_ref)
                .output()
                .map_err(|e| format!("Failed to delete colima: {}", e))?;

            if !output.status.success() {
                return Err(format!(
                    "colima delete failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                ));
            }

            Ok(format!("Instance '{}' deleted", profile))
        })
        .await
        .map_err(|e| format!("Task join error: {}", e))?
    }
    .await;

    crate::commands::activity::record(
        crate::commands::activity::ActivityEntry::new(
            crate::commands::activity::ActivityKind::Destructive,
            "delete",
            "instance",
            &logged_profile,
        )
        .outcome_of(&result),
    );

    result.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// Delete a Colima instance
#[tauri::command]
pub async fn delete_instance(
    app: tauri::AppHandle,
    docker_state: tauri::State<'_, std::sync::Arc<tokio::sync::RwLock<crate::docker_state::DockerState>>>,
    profile: String,
    force: bool,
) -> Result<String, crate::error::ColimaError> {
    let _ = (&app, &docker_state);
    delete_instance_inner(profile, force).await
}

/// Get extended status of an instance
#[tauri::command]
pub async fn instance_status(profile: String) -> Result<InstanceStatus, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile).map_err(crate::error::ColimaError::validation)?;
    async move {
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio::task::spawn_blocking(move || {
            let mut args = vec!["status", "--json", "--extended"];

            let profile_flag;
            if profile != "default" && !profile.is_empty() {
                profile_flag = profile.clone();
                args.push("--profile");
                args.push(&profile_flag);
            }

            let output = colima_cmd()
                .args(&args)
                .output()
                .map_err(|e| format!("Failed to get status: {}", e))?;

            if !output.status.success() {
                return Err(format!(
                    "colima status failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                ));
            }

            let stdout = String::from_utf8_lossy(&output.stdout);
            let status: InstanceStatus =
                serde_json::from_str(&stdout).map_err(|e| format!("Failed to parse status: {}", e))?;

            Ok(status)
        }),
    )
    .await;

    match result {
        Ok(Ok(status)) => status,
        Ok(Err(e)) => Err(format!("Task join error: {}", e)),
        Err(_) => Err("colima status timed out (daemon may be unresponsive)".to_string()),
    }
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// SSH into a Colima instance (returns the command to execute)
#[tauri::command]
pub async fn get_ssh_command(profile: String) -> Result<Vec<String>, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile).map_err(crate::error::ColimaError::validation)?;
    async move {
    let mut args = vec!["ssh".to_string()];
    if profile != "default" && !profile.is_empty() {
        args.push("--profile".to_string());
        args.push(profile);
    }
    Ok(args)
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// Kubernetes operations
#[tauri::command]
pub async fn kubernetes_action(profile: String, action: String) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile).map_err(crate::error::ColimaError::validation)?;
    async move {
    let valid_actions = ["start", "stop", "delete", "reset"];
    if !valid_actions.contains(&action.as_str()) {
        return Err(format!("Invalid kubernetes action: {}", action));
    }

    // `colima kubernetes` can block for a long time — run on thread pool
    tokio::task::spawn_blocking(move || {
        let mut args = vec!["kubernetes".to_string(), action.clone()];

        if profile != "default" && !profile.is_empty() {
            args.push("--profile".to_string());
            args.push(profile.clone());
        }

        let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let output = colima_cmd()
            .args(&args_ref)
            .output()
            .map_err(|e| format!("Failed to execute kubernetes {}: {}", action, e))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            // Treat "not enabled" / "not running" as success for delete/stop
            if (action == "delete" || action == "stop")
                && (stderr.contains("not enabled") || stderr.contains("not running"))
            {
                return Ok(format!(
                    "Kubernetes {} completed (already disabled)",
                    action
                ));
            }
            return Err(format!("kubernetes {} failed: {}", action, stderr));
        }

        Ok(format!("Kubernetes {} completed", action))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

// ===== Diagnostic Log Collection for AI Agent =====
// Reads Colima/Lima log files, checks for zombie processes,
// and inspects lock/pid/socket files to enable deep diagnostics.

#[tauri::command]
pub async fn collect_diagnostic_logs(profile: String) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&profile).map_err(crate::error::ColimaError::validation)?;
    async move {
    tokio::task::spawn_blocking(move || {
        let profile_dir = if profile.is_empty() || profile == "default" {
            "colima".to_string()
        } else {
            format!("colima-{}", profile)
        };
        let lima_dir = crate::path_util::lima_home().join(&profile_dir);
        let mut report = String::new();

        // Section 1: Lima VM log files
        report.push_str("## Lima VM Logs\n\n");
        for log_file in &["ha.stderr.log", "ha.stdout.log", "serial.log", "serialv.log"] {
            let path = lima_dir.join(log_file);
            if let Ok(content) = std::fs::read_to_string(&path) {
                // Take last 30 lines (most recent errors)
                let lines: Vec<&str> = content.lines().collect();
                let start = lines.len().saturating_sub(30);
                let tail: String = lines[start..].join("\n");
                if !tail.trim().is_empty() {
                    report.push_str(&format!("### {}\n```\n{}\n```\n\n", log_file, tail));
                }
            }
        }

        // Section 2: Check for zombie/stale processes
        report.push_str("## Running Processes\n\n");
        if let Ok(output) = std::process::Command::new("ps")
            .args(["aux"])
            .output()
        {
            let ps_output = String::from_utf8_lossy(&output.stdout);
            let relevant: Vec<&str> = ps_output
                .lines()
                .filter(|line| {
                    (line.contains("lima") || line.contains("colima") || line.contains("qemu") || line.contains("vz"))
                        && !line.contains("grep")
                        && !line.contains("ColimaUI")
                })
                .collect();
            if relevant.is_empty() {
                report.push_str("No Colima/Lima processes running.\n\n");
            } else {
                report.push_str(&format!("```\n{}\n```\n\n", relevant.join("\n")));
            }
        }

        // Section 3: Check for lock/pid/socket files
        report.push_str("## Lock/PID/Socket Files\n\n");
        if let Ok(entries) = std::fs::read_dir(&lima_dir) {
            let lock_files: Vec<String> = entries
                .filter_map(|e| e.ok())
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    name.ends_with(".pid") || name.ends_with(".sock") || name.ends_with(".lock")
                })
                .map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    let meta = e.metadata().ok();
                    let size = meta.as_ref().map_or(0, |m| m.len());
                    // For .pid files, read the content (it's a process ID)
                    let content = if name.ends_with(".pid") {
                        std::fs::read_to_string(e.path()).unwrap_or_default().trim().to_string()
                    } else {
                        String::new()
                    };
                    if content.is_empty() {
                        format!("  {} ({}B)", name, size)
                    } else {
                        format!("  {} (PID: {})", name, content)
                    }
                })
                .collect();
            if lock_files.is_empty() {
                report.push_str("No lock/pid/socket files found.\n\n");
            } else {
                report.push_str(&format!("{}\n\n", lock_files.join("\n")));
            }
        }

        // Section 4: Colima version info
        report.push_str("## System Info\n\n");
        if let Ok(output) = colima_cmd().args(["version"]).output() {
            let ver = String::from_utf8_lossy(&output.stdout);
            report.push_str(&format!("```\n{}\n```\n", ver.trim()));
        }

        Ok(report)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

#[tauri::command]
pub async fn create_worker_node(master_profile: String, worker_profile: String, cpu: u32, memory: u32) -> Result<String, crate::error::ColimaError> {
    crate::validation::ensure_valid_profile(&master_profile)
        .map_err(crate::error::ColimaError::validation)?;
    crate::validation::ensure_valid_profile(&worker_profile)
        .map_err(crate::error::ColimaError::validation)?;
    async move {
    tokio::task::spawn_blocking(move || {
        // 1. Get Master IP
        let list_output = std::process::Command::new(crate::path_util::resolve_binary("colima"))
            .args(["list", "-j"])
            .output()
            .map_err(|e| format!("Failed to list instances: {}", e))?;
        let stdout = String::from_utf8_lossy(&list_output.stdout);
        let mut master_ip = String::new();
        for line in stdout.lines() {
            if let Ok(instance) = serde_json::from_str::<ColimaInstance>(line) {
                if instance.name == master_profile {
                    master_ip = instance.address;
                    break;
                }
            }
        }
        if master_ip.is_empty() {
            return Err(format!("Could not find master node '{}' or its IP address", master_profile));
        }
        if master_ip.parse::<std::net::IpAddr>().is_err() {
            return Err(format!("Master node '{}' returned an invalid IP address", master_profile));
        }

        // 2. Get Master Token
        let token_output = colima_cmd()
            .args(["ssh", "-p", &master_profile, "--", "sudo", "cat", "/var/lib/rancher/k3s/server/node-token"])
            .output()
            .map_err(|e| format!("Failed to get node token: {}", e))?;
        let token = String::from_utf8_lossy(&token_output.stdout).trim().to_string();
        if token.is_empty() {
            return Err("Failed to retrieve node token from master. Is kubernetes enabled?".to_string());
        }
        if token.starts_with('-') || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("Retrieved k3s node token has invalid format".to_string());
        }

        // 3. Start Worker Node
        let args = vec![
            "start".to_string(),
            "-p".to_string(),
            worker_profile,
            "--kubernetes".to_string(),
            "--cpu".to_string(),
            cpu.to_string(),
            "--memory".to_string(),
            memory.to_string(),
            "--network-address".to_string(),
            "--k3s-arg".to_string(),
            format!("--server=https://{}:6443", master_ip),
            "--k3s-arg".to_string(),
            format!("--token={}", token),
        ];

        let output = std::process::Command::new(crate::path_util::resolve_binary("colima"))
            .args(args)
            .output()
            .map_err(|e| format!("Failed to start worker node: {}", e))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("Worker node start failed: {}", stderr));
        }

        Ok("Worker node created and joined successfully".to_string())
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_config_deserialization_partial_payload() {
        let json_data = r#"{"profile": "default"}"#;
        let config: StartConfig = serde_json::from_str(json_data).expect("Should deserialize partial payload");
        assert_eq!(config.profile, "default");
        assert_eq!(config.runtime, "");
        assert_eq!(config.cpus, 0);
        assert_eq!(config.memory, 0);
        assert_eq!(config.disk, 0);
        assert_eq!(config.vm_type, "");
        assert!(!config.kubernetes);
        assert_eq!(config.mounts, Vec::<String>::new());
    }

    #[test]
    fn start_config_deserialization_empty_payload() {
        let json_data = r#"{}"#;
        let config: StartConfig = serde_json::from_str(json_data).expect("Should deserialize empty payload");
        assert_eq!(config.profile, "");
        assert_eq!(config.memory, 0);
        assert_eq!(config.disk, 0);
    }

    #[test]
    fn start_config_deserialization_with_byte_values() {
        let json_data = r#"{
            "profile": "dev",
            "cpus": 4,
            "memory": 8589934592,
            "disk": 64424509440
        }"#;
        let mut config: StartConfig = serde_json::from_str(json_data).expect("Should deserialize u64 byte values");
        assert_eq!(config.memory, 8_589_934_592);
        assert_eq!(config.disk, 64_424_509_440);

        config.normalize_resources();
        assert_eq!(config.memory, 8);
        assert_eq!(config.disk, 60);
    }

    #[test]
    fn normalize_bytes_to_gib_cases() {
        assert_eq!(normalize_bytes_to_gib(0), 0);
        assert_eq!(normalize_bytes_to_gib(2), 2);
        assert_eq!(normalize_bytes_to_gib(60), 60);
        assert_eq!(normalize_bytes_to_gib(1_073_741_824), 1); // 1 GiB exactly
        assert_eq!(normalize_bytes_to_gib(1_500_000_000), 1); // 1.4 GiB clamps min 1 GiB
        assert_eq!(normalize_bytes_to_gib(8_589_934_592), 8); // 8 GiB
        assert_eq!(normalize_bytes_to_gib(17_179_869_184), 16); // 16 GiB
    }
}
