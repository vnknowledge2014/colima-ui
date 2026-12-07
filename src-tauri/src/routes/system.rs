use std::process::Command;
use axum::{
    extract::Query,
    http::StatusCode,
    response::Json,
};
use crate::api_server::*;
use crate::commands::autostart;
use crate::commands::system;
use crate::commands::containers;
use crate::routes::payloads::*;

fn has_any_tool_detected(info: &system::SystemInfo) -> bool {
    info.colima_installed || info.docker_installed || info.lima_installed
}

fn cache_if_detected(
    cache: &std::sync::Mutex<TimedCache<system::SystemInfo>>,
    info: &system::SystemInfo,
) {
    if has_any_tool_detected(info) {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(info.clone());
    }
}

async fn get_cached_system_info() -> system::SystemInfo {
    let cached = {
        let guard = SYSTEM_INFO_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.get_fresh()
    };
    if let Some(info) = cached {
        return info;
    }

    let info = match system::check_system().await {
        Ok(info) => info,
        Err(_) => run_blocking(|| Ok(load_system_info()))
            .await
            .unwrap_or_else(|_| load_system_info()),
    };

    cache_if_detected(&SYSTEM_INFO_CACHE, &info);
    info
}

pub async fn api_check_system() -> (StatusCode, Json<ApiResponse<system::SystemInfo>>) {
    ok(get_cached_system_info().await)
}


pub async fn api_get_version() -> (StatusCode, Json<ApiResponse<String>>) {
    ok(get_cached_system_info().await.colima_version)
}


pub async fn api_check_homebrew() -> (StatusCode, Json<ApiResponse<system::HomebrewStatus>>) {
    match run_blocking(|| Ok(system::homebrew_status_blocking())).await {
        Ok(status) => ok(status),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_configure_autostart(
    Json(req): Json<AutostartRequest>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match run_blocking(move || autostart::configure_autostart_blocking(req.enable)).await {
        Ok(msg) => ok(msg),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_get_autostart_status() -> (StatusCode, Json<ApiResponse<autostart::AutostartStatus>>) {
    match run_blocking(|| Ok(autostart::autostart_status_blocking())).await {
        Ok(status) => ok(status),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_check_tool(Query(q): Query<ToolQuery>) -> (StatusCode, Json<ApiResponse<ToolStatus>>) {
    let name = q.name;
    // Whitelist of allowed tools to prevent arbitrary command execution
    let allowed = ["kubectl", "kind", "helm", "krunkit", "nerdctl", "qemu-img"];
    if !allowed.contains(&name.as_str()) {
        return err(format!("Unknown tool: {}", name));
    }
    match run_blocking(move || {
        let resolved = crate::path_util::resolve_binary(&name);
        let mut cmd = Command::new(&resolved);
        if name == "kubectl" {
            cmd.args(["version", "--client"]);
        } else {
            cmd.arg("version");
        }
        crate::path_util::apply_path_to_cmd(&mut cmd);
        let output = cmd.output();
        match output {
            Ok(o) if o.status.success() => {
                let version = String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                Ok(ToolStatus {
                    installed: true,
                    version,
                })
            }
            Ok(o) => {
                // Some tools use --version instead of version
                let mut cmd2 = Command::new(&resolved);
                cmd2.arg("--version");
                crate::path_util::apply_path_to_cmd(&mut cmd2);
                let output2 = cmd2.output();
                match output2 {
                    Ok(o2) if o2.status.success() => {
                        let version = String::from_utf8_lossy(&o2.stdout)
                            .lines()
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        Ok(ToolStatus {
                            installed: true,
                            version,
                        })
                    }
                    _ => {
                        // Binary exists but version command failed — still installed
                        let stderr = String::from_utf8_lossy(&o.stderr);
                        Ok(ToolStatus {
                            installed: true,
                            version: stderr.lines().next().unwrap_or("").trim().to_string(),
                        })
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ToolStatus {
                installed: false,
                version: String::new(),
            }),
            Err(e) => Err(format!("Failed to check {}: {}", name, e)),
        }
    })
    .await
    {
        Ok(status) => ok(status),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_get_platform() -> (StatusCode, Json<ApiResponse<PlatformInfo>>) {
    match run_blocking(|| Ok(detect_platform())).await {
        Ok(info) => ok(info),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_host_specs() -> (StatusCode, Json<ApiResponse<system::HostSpecs>>) {
    match run_blocking(|| Ok(system::detect_host_specs())).await {
        Ok(specs) => ok(specs),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_install_dep(
    Json(req): Json<InstallDepRequest>,
) -> (StatusCode, Json<ApiResponse<system::InstallResult>>) {
    match run_blocking(move || system::install_dependency_blocking(&req.name, &req.method)).await {
        Ok(result) => ok(result),
        Err(e) => err(e.to_string()),
    }
}


/// Delegates to commands layer for system prune
pub async fn api_system_prune(Query(q): Query<PruneQuery>) -> (StatusCode, Json<ApiResponse<String>>) {
    let all = q.all.unwrap_or(false);
    match containers::system_prune(all).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


/// Live CPU / memory / disk figures for the active container engine.
pub async fn api_engine_resources(
) -> (StatusCode, Json<ApiResponse<crate::commands::engine_resources::EngineResources>>) {
    match crate::commands::engine_resources::engine_resources().await {
        Ok(res) => ok(res),
        Err(e) => err(e.to_string()),
    }
}


/// Delegates to commands layer for system df
pub async fn api_system_df() -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::system_df().await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_docker_df() -> (StatusCode, Json<ApiResponse<String>>) {
    match containers::system_df().await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


pub async fn api_docker_prune(
    Query(q): Query<DockerPruneQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    // Fix #15: Require explicit confirmation for destructive prune operation
    if !q.confirm {
        return err("This will remove all unused images, containers, networks, and volumes. Pass ?confirm=true to proceed.".to_string());
    }
    match containers::system_prune(true).await {
        Ok(out) => ok(out),
        Err(e) => err(e.to_string()),
    }
}


// `api_auth_token` used to be here, serving `GET /api/auth/token` from the
// public router. It claimed CORS as its protection, which was never true of
// anything but a browser: `curl` from any local process got the token and with
// it the entire API. Clients now obtain the token through `auth::api_token`
// (IPC) or a URL fragment handed over by the app.


/// Simple health check endpoint (unauthenticated).
pub async fn api_health() -> (StatusCode, Json<ApiResponse<String>>) {
    ok("ok".to_string())
}

/// Set the live-metrics sampling period.
///
/// Browser-mode twin of the `set_metrics_interval` command. The collector clamps
/// the value and returns what it actually used, so the UI can show the truth
/// rather than what it asked for.
pub async fn api_set_metrics_interval(
    Json(body): Json<crate::routes::payloads::MetricsIntervalBody>,
) -> (StatusCode, Json<ApiResponse<u64>>) {
    crate::commands::metrics_collector::set_interval_ms(body.ms);
    ok(crate::commands::metrics_collector::interval_ms())
}

#[derive(serde::Deserialize)]
pub struct ReferenceQuery {
    pub path: String,
}

pub async fn api_system_reference(
    Query(q): Query<ReferenceQuery>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    let exe_path = std::env::current_exe().unwrap_or_default();
    let bundled = exe_path
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("Resources").join("resources"));
    let resource_dir = match bundled {
        Some(ref b) if b.exists() => b.clone(),
        _ => {
            if std::path::Path::new("src-tauri/resources").exists() {
                std::path::PathBuf::from("src-tauri/resources")
            } else if std::path::Path::new("resources").exists() {
                std::path::PathBuf::from("resources")
            } else {
                bundled.unwrap_or_else(|| exe_path.parent().unwrap_or(&exe_path).to_path_buf())
            }
        }
    };

    match system::read_reference_from_dir(&resource_dir, &q.path) {
        Ok(content) => ok(content),
        Err(e) => {
            let status = if e.contains("outside resources") || e.contains("denied") {
                StatusCode::FORBIDDEN
            } else if e.contains("Failed to canonicalize") || e.contains("not found") || e.contains("No such file") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            (
                status,
                Json(ApiResponse {
                    success: false,
                    data: None,
                    error: Some(crate::error::ColimaError::from(e)),
                }),
            )
        }
    }
}

pub async fn api_set_resource_saver(
    Json(body): Json<ResourceSaverBody>,
) -> (StatusCode, Json<ApiResponse<String>>) {
    match system::set_resource_saver_shared(body.enabled, body.threshold).await {
        Ok(msg) => ok(msg),
        Err(e) => err(e),
    }
}

pub async fn api_get_runtime_info() -> (StatusCode, Json<ApiResponse<String>>) {
    match crate::commands::runtime::get_runtime_info().await {
        Ok(rt) => ok(rt),
        Err(e) => err(e),
    }
}

#[derive(serde::Deserialize)]
pub struct MigrationInspectQuery {
    #[serde(alias = "socketPath")]
    pub socket_path: String,
}

pub async fn api_detect_external_engines(
) -> (StatusCode, Json<ApiResponse<Vec<crate::commands::engine_migration::DetectedEngine>>>) {
    match crate::commands::engine_migration::detect_external_engines().await {
        Ok(engines) => ok(engines),
        Err(e) => err(e),
    }
}

pub async fn api_inspect_migration_source(
    Query(q): Query<MigrationInspectQuery>,
) -> (StatusCode, Json<ApiResponse<crate::commands::engine_migration::MigrationInventory>>) {
    match crate::commands::engine_migration::inspect_engine_migration_source(q.socket_path).await {
        Ok(inv) => ok(inv),
        Err(e) => err(e),
    }
}

pub async fn api_execute_migration(
    Json(plan): Json<crate::commands::engine_migration::MigrationPlan>,
) -> (StatusCode, Json<ApiResponse<crate::commands::engine_migration::MigrationReport>>) {
    match crate::commands::engine_migration::migrate_from_external_engine(plan).await {
        Ok(report) => ok(report),
        Err(e) => err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn empty_sys_info() -> system::SystemInfo {
        system::SystemInfo {
            colima_installed: false,
            colima_version: String::new(),
            docker_installed: false,
            docker_version: String::new(),
            lima_installed: false,
            lima_version: String::new(),
        }
    }

    #[test]
    fn cache_if_detected_skips_all_false_and_stores_when_any_tool_present() {
        let cache = Mutex::new(TimedCache::new(std::time::Duration::from_secs(60)));

        let all_false = empty_sys_info();
        assert!(!has_any_tool_detected(&all_false));
        cache_if_detected(&cache, &all_false);
        assert!(cache.lock().unwrap().get_fresh().is_none());

        let mut colima_only = empty_sys_info();
        colima_only.colima_installed = true;
        colima_only.colima_version = "colima version 0.10.3".to_string();
        assert!(has_any_tool_detected(&colima_only));
        cache_if_detected(&cache, &colima_only);

        let cached = cache.lock().unwrap().get_fresh().expect("should be cached");
        assert!(cached.colima_installed);
        assert_eq!(cached.colima_version, "colima version 0.10.3");
    }
}

