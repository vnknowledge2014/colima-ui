use serde::{Deserialize, Serialize};

use crate::commands::runtime;

/// Docker Compose project info
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposeProject {
    #[serde(alias = "Name")]
    pub name: String,
    #[serde(alias = "Status")]
    pub status: String,
    #[serde(alias = "ConfigFiles", default)]
    pub config_files: String,
}


/// List Docker Compose projects
#[tauri::command]
pub async fn list_compose_projects() -> Result<Vec<ComposeProject>, crate::error::ColimaError> {
    async move {
    let output = runtime::run(vec!["compose".into(), "ls".into(), "--format".into(), "json".into(), "-a".into()], runtime::DEFAULT_TIMEOUT).await?;

    if !output.status.success() {
        return Err(format!(
            "docker compose ls failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.trim().is_empty() {
        return Ok(vec![]);
    }

    // docker compose ls --format json returns a JSON array
    let projects: Vec<ComposeProject> = serde_json::from_str(stdout.trim()).unwrap_or_else(|_| {
        // Fallback: try line-by-line JSON
        stdout
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    });

    Ok(projects)
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// Build `docker compose up` CLI arguments, handling both directory paths and explicit compose files.
fn build_compose_up_args(project_dir: &str, detach: bool) -> Vec<String> {
    let mut args = vec!["compose".to_string()];
    if !project_dir.is_empty() {
        let p = std::path::Path::new(project_dir);
        if p.is_dir() {
            args.push("--project-directory".to_string());
            args.push(project_dir.to_string());
            for name in [
                "compose.yaml",
                "compose.yml",
                "docker-compose.yaml",
                "docker-compose.yml",
            ] {
                let candidate = p.join(name);
                if candidate.is_file() {
                    args.push("-f".to_string());
                    args.push(candidate.to_string_lossy().into_owned());
                    break;
                }
            }
        } else {
            args.push("-f".to_string());
            args.push(project_dir.to_string());
        }
    }
    args.push("up".to_string());
    if detach {
        args.push("-d".to_string());
    }
    args
}

/// Start a Docker Compose project
#[tauri::command]
pub async fn compose_up(project_dir: String, detach: bool) -> Result<String, crate::error::ColimaError> {
    if !project_dir.is_empty()
        && (project_dir.starts_with('-') || project_dir.chars().any(|c| c.is_control()))
    {
        return Err(crate::error::ColimaError::validation("Invalid compose file or directory path"));
    }
    async move {
    let args = build_compose_up_args(&project_dir, detach);

    let output = runtime::run(args, runtime::LONG_OP_TIMEOUT).await?;

    if !output.status.success() {
        return Err(format!(
            "docker compose up failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    Ok("Compose project started".to_string())
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// Stop a Docker Compose project
#[tauri::command]
pub async fn compose_down(project_name: String) -> Result<String, crate::error::ColimaError> {
    if !crate::validation::is_valid_resource_name(&project_name) {
        return Err(crate::error::ColimaError::validation(format!("Invalid compose project name: {:?}", project_name)));
    }
    async move {
    let output = runtime::run(vec!["compose".into(), "-p".into(), project_name.clone(), "down".into()], runtime::LONG_OP_TIMEOUT).await?;

    if !output.status.success() {
        return Err(format!(
            "docker compose down failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    Ok(format!("Compose project '{}' stopped", project_name))
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// Restart a Docker Compose project
#[tauri::command]
pub async fn compose_restart(project_name: String) -> Result<String, crate::error::ColimaError> {
    if !crate::validation::is_valid_resource_name(&project_name) {
        return Err(crate::error::ColimaError::validation(format!("Invalid compose project name: {:?}", project_name)));
    }
    async move {
    let output = runtime::run(vec!["compose".into(), "-p".into(), project_name.clone(), "restart".into()], runtime::LONG_OP_TIMEOUT).await?;

    if !output.status.success() {
        return Err(format!(
            "docker compose restart failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    Ok(format!("Compose project '{}' restarted", project_name))
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// Stop a Docker Compose project (stops containers without removing them)
#[tauri::command]
pub async fn compose_stop(project_name: String) -> Result<String, crate::error::ColimaError> {
    if !crate::validation::is_valid_resource_name(&project_name) {
        return Err(crate::error::ColimaError::validation(format!("Invalid compose project name: {:?}", project_name)));
    }
    async move {
    let output = runtime::run(vec!["compose".into(), "-p".into(), project_name.clone(), "stop".into()], runtime::LONG_OP_TIMEOUT).await?;

    if !output.status.success() {
        return Err(format!(
            "docker compose stop failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    Ok(format!("Compose project '{}' stopped", project_name))
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// Start an existing stopped Docker Compose project
#[tauri::command]
pub async fn compose_start(project_name: String) -> Result<String, crate::error::ColimaError> {
    if !crate::validation::is_valid_resource_name(&project_name) {
        return Err(crate::error::ColimaError::validation(format!("Invalid compose project name: {:?}", project_name)));
    }
    async move {
    let output = runtime::run(vec!["compose".into(), "-p".into(), project_name.clone(), "start".into()], runtime::LONG_OP_TIMEOUT).await?;

    if !output.status.success() {
        return Err(format!(
            "docker compose start failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    Ok(format!("Compose project '{}' started", project_name))
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// Get compose project logs
#[tauri::command]
pub async fn compose_logs(project_name: String, lines: u32) -> Result<String, crate::error::ColimaError> {
    if !crate::validation::is_valid_resource_name(&project_name) {
        return Err(crate::error::ColimaError::validation(format!("Invalid compose project name: {:?}", project_name)));
    }
    async move {
    let tail = lines.to_string();
    let output = runtime::run(vec![
        "compose".into(), "-p".into(), project_name, "logs".into(),
        "--tail".into(), tail, "--no-color".into(),
    ], runtime::DEFAULT_TIMEOUT).await?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    let combined = if stdout.is_empty() {
        stderr.to_string()
    } else {
        stdout.to_string()
    };

    Ok(combined)
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

/// List services in a compose project
#[tauri::command]
pub async fn compose_ps(project_name: String) -> Result<String, crate::error::ColimaError> {
    if !crate::validation::is_valid_resource_name(&project_name) {
        return Err(crate::error::ColimaError::validation(format!("Invalid compose project name: {:?}", project_name)));
    }
    async move {
    let output = runtime::run(vec![
        "compose".into(), "-p".into(), project_name, "ps".into(), "--format".into(), "json".into(),
    ], runtime::DEFAULT_TIMEOUT).await?;

    if !output.status.success() {
        return Err(format!(
            "docker compose ps failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

#[cfg(test)]
mod tests {
    use super::build_compose_up_args;

    #[test]
    fn build_compose_up_args_uses_project_directory_for_dir_with_compose_file() {
        let dir = std::env::temp_dir().join(format!("colima-compose-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let compose_file = dir.join("docker-compose.yml");
        std::fs::write(&compose_file, "services: {}\n").expect("write docker-compose.yml");

        let dir_str = dir.to_string_lossy().into_owned();
        let file_str = compose_file.to_string_lossy().into_owned();
        let args = build_compose_up_args(&dir_str, true);

        assert_eq!(
            args,
            vec![
                "compose",
                "--project-directory",
                dir_str.as_str(),
                "-f",
                file_str.as_str(),
                "up",
                "-d",
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_compose_up_args_uses_project_directory_without_f_when_empty_dir() {
        let dir = std::env::temp_dir().join(format!("colima-compose-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp empty dir");

        let dir_str = dir.to_string_lossy().into_owned();
        let args = build_compose_up_args(&dir_str, true);

        assert_eq!(
            args,
            vec!["compose", "--project-directory", dir_str.as_str(), "up", "-d"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_compose_up_args_uses_f_for_explicit_file_path() {
        let dir = std::env::temp_dir().join(format!("colima-compose-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let file = dir.join("custom.yaml");
        std::fs::write(&file, "services: {}\n").expect("write custom.yaml");

        let file_str = file.to_string_lossy().into_owned();
        let args = build_compose_up_args(&file_str, false);

        assert_eq!(args, vec!["compose", "-f", file_str.as_str(), "up"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_compose_up_args_omits_path_flags_when_empty() {
        assert_eq!(build_compose_up_args("", true), vec!["compose", "up", "-d"]);
        assert_eq!(build_compose_up_args("", false), vec!["compose", "up"]);
    }
}
