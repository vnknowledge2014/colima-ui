use serde::{Deserialize, Serialize};
use std::process::Command;

fn limactl_cmd() -> Command {
    let mut cmd = Command::new(crate::path_util::resolve_binary("limactl"));
    crate::path_util::apply_path_to_cmd(&mut cmd);
    cmd
}

/// Lima VM instance
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LimaInstance {
    pub name: String,
    pub status: String,
    pub arch: String,
    pub cpus: String,
    pub memory: String,
    pub disk: String,
    pub dir: String,
}

/// List Lima instances
#[tauri::command]
pub async fn lima_list() -> Result<Vec<LimaInstance>, crate::error::ColimaError> {
    crate::helpers::run_blocking(|| {
        let output = limactl_cmd()
            .args(["list", "--json"])
            .output()
            .map_err(|e| format!("limactl not available: {}", e))?;

        if !output.status.success() {
            return Err(format!(
                "limactl list failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.trim().is_empty() {
            return Ok(vec![]);
        }

        // limactl list --json outputs one JSON object per line
        let instances: Vec<LimaInstance> = stdout
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|line| {
                let v: serde_json::Value = serde_json::from_str(line).ok()?;
                Some(LimaInstance {
                    name: v["name"].as_str().unwrap_or("").to_string(),
                    status: v["status"].as_str().unwrap_or("Unknown").to_string(),
                    arch: v["arch"].as_str().unwrap_or("").to_string(),
                    cpus: v["cpus"]
                        .as_i64()
                        .map_or_default(|n| n.to_string()),
                    memory: format_bytes_lima(v["memory"].as_i64().unwrap_or(0)),
                    disk: format_bytes_lima(v["disk"].as_i64().unwrap_or(0)),
                    dir: v["dir"].as_str().unwrap_or("").to_string(),
                })
            })
            .collect();

        Ok(instances)
    })
    .await
    .map_err(crate::error::ColimaError::from)
}

fn format_bytes_lima(bytes: i64) -> String {
    if bytes >= 1073741824 {
        format!("{} GiB", bytes / 1073741824)
    } else if bytes >= 1048576 {
        format!("{} MiB", bytes / 1048576)
    } else {
        format!("{} B", bytes)
    }
}

/// Start a Lima instance
#[tauri::command]
pub async fn lima_start(name: String) -> Result<String, crate::error::ColimaError> {
    if !crate::validation::is_valid_resource_name(&name) {
        return Err(crate::error::ColimaError::validation(format!("Invalid name: {:?}", name)));
    }
    crate::helpers::run_blocking(move || {
        let output = limactl_cmd()
            .args(["start", &name])
            .output()
            .map_err(|e| format!("Failed to start Lima instance: {}", e))?;

        if !output.status.success() {
            return Err(format!(
                "limactl start failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }

        Ok(format!("Lima instance '{}' started", name))
    })
    .await
    .map_err(crate::error::ColimaError::from)
}

/// Stop a Lima instance
#[tauri::command]
pub async fn lima_stop(name: String) -> Result<String, crate::error::ColimaError> {
    if !crate::validation::is_valid_resource_name(&name) {
        return Err(crate::error::ColimaError::validation(format!("Invalid name: {:?}", name)));
    }
    crate::helpers::run_blocking(move || {
        let output = limactl_cmd()
            .args(["stop", &name])
            .output()
            .map_err(|e| format!("Failed to stop Lima instance: {}", e))?;

        if !output.status.success() {
            return Err(format!(
                "limactl stop failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }

        Ok(format!("Lima instance '{}' stopped", name))
    })
    .await
    .map_err(crate::error::ColimaError::from)
}

/// Delete a Lima instance
#[tauri::command]
pub async fn lima_delete(name: String, force: bool) -> Result<String, crate::error::ColimaError> {
    if !crate::validation::is_valid_resource_name(&name) {
        return Err(crate::error::ColimaError::validation(format!("Invalid name: {:?}", name)));
    }
    crate::helpers::run_blocking(move || {
        let mut args = vec!["delete"];
        if force {
            args.push("--force");
        }
        args.push(&name);

        let output = limactl_cmd()
            .args(&args)
            .output()
            .map_err(|e| format!("Failed to delete Lima instance: {}", e))?;

        if !output.status.success() {
            return Err(format!(
                "limactl delete failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }

        Ok(format!("Lima instance '{}' deleted", name))
    })
    .await
    .map_err(crate::error::ColimaError::from)
}

/// Get Lima instance info (shell)
#[tauri::command]
pub async fn lima_info(name: String) -> Result<String, crate::error::ColimaError> {
    // No validation guard here on purpose: `limactl info` is global and `name`
    // never reaches argv. Validating it would reject callers that pass an empty
    // name before a VM is selected.
    let _ = name;
    crate::helpers::run_blocking(|| {
        let output = limactl_cmd()
            .args(["info"])
            .output()
            .map_err(|e| format!("Failed to get Lima info: {}", e))?;

        if !output.status.success() {
            return Err(format!(
                "limactl info failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }

        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    })
    .await
    .map_err(crate::error::ColimaError::from)
}

/// Execute a command inside a Lima VM
#[tauri::command]
pub async fn lima_shell(name: String, command: String) -> Result<String, crate::error::ColimaError> {
    if !crate::validation::is_valid_resource_name(&name) {
        return Err(crate::error::ColimaError::validation(format!("Invalid name: {:?}", name)));
    }
    crate::helpers::run_blocking(move || {
        // Security validation (applies to both Tauri IPC and HTTP routes)
        if !crate::validation::is_valid_k8s_name(&name) {
            return Err("Invalid VM name".to_string());
        }
        if crate::validation::contains_shell_injection(&command) {
            return Err("Command contains forbidden characters (shell injection blocked)".to_string());
        }

        let output = limactl_cmd()
            .args(["shell", &name, "--", "sh", "-c", &command])
            .output()
            .map_err(|e| format!("Failed to execute in Lima: {}", e))?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);

        if !output.status.success() {
            return Err(format!("Command failed:\n{}\n{}", stdout, stderr));
        }

        Ok(format!("{}{}", stdout, stderr))
    })
    .await
    .map_err(crate::error::ColimaError::from)
}

/// List available Lima templates
#[tauri::command]
pub async fn lima_templates() -> Result<String, crate::error::ColimaError> {
    crate::helpers::run_blocking(|| {
        let output = limactl_cmd()
            .args(["start", "--list-templates"])
            .output()
            .map_err(|e| format!("Failed to list templates: {}", e))?;

        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    })
    .await
    .map_err(crate::error::ColimaError::from)
}

/// Create a new Lima VM and auto-start it
///
/// The `#[tauri::command]` attribute was missing, so this was reachable over
/// HTTP but not over IPC — creating a VM failed in the desktop app only.
#[tauri::command]
pub async fn lima_create(
    name: String,
    template: String,
    cpus: u32,
    memory: u32,
    disk: u32,
) -> Result<String, String> {
    if !crate::validation::is_valid_resource_name(&name) {
        return Err(format!("Invalid name: {:?}", name));
    }
    if !template.is_empty() && !crate::validation::is_valid_lima_template(&template) {
        return Err(format!(
            "Invalid Lima template {:?}: must be a built-in template name (no URLs, traversal, or flags)",
            template
        ));
    }
    let name_start = name.clone();
    tokio::task::spawn_blocking(move || {
        let mut args = vec![
            "create".to_string(),
            format!("--name={}", name),
            format!("--cpus={}", cpus),
            format!("--memory={}", memory),
            format!("--disk={}", disk),
            "--tty=false".to_string(),
        ];
        if !template.is_empty() {
            args.push(format!("template:{}", template));
        }
        let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let output = limactl_cmd()
            .args(&arg_refs)
            .output()
            .map_err(|e| format!("Failed to create Lima VM: {}", e))?;

        if !output.status.success() {
            return Err(format!(
                "limactl create failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }

        // Auto-start after create
        let start_output = limactl_cmd()
            .args(["start", &name_start])
            .output()
            .map_err(|e| format!("Failed to start Lima VM: {}", e))?;

        if !start_output.status.success() {
            return Err(format!(
                "limactl start failed: {}",
                String::from_utf8_lossy(&start_output.stderr)
            ));
        }

        Ok(format!("VM '{}' created and started", name_start))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}
