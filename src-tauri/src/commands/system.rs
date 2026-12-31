use serde::{Serialize, Deserialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use std::process::Command;
use crate::path_util;

#[derive(Debug, Clone)]
pub struct ResourceSaverState {
    pub enabled: bool,
    pub idle_minutes_threshold: u64,
    pub idle_minutes_count: u64,
}

impl Default for ResourceSaverState {
    fn default() -> Self {
        Self { enabled: false, idle_minutes_threshold: 15, idle_minutes_count: 0 }
    }
}


#[derive(Debug, Clone, Deserialize)]
pub struct PluginsConfig {
    pub plugins: HashMap<String, PluginDef>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PluginDef {
    pub description: String,
    pub command: Option<String>,
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemInfo {
    pub colima_installed: bool,
    pub colima_version: String,
    pub docker_installed: bool,
    pub docker_version: String,
    pub lima_installed: bool,
    pub lima_version: String,
}

/// Probe a tool's version, resolving it through the fixed PATH so it also works
/// when the app was launched from Finder.
///
/// `pub(crate)` so `system_capabilities` can reuse it rather than growing a
/// second, subtly different probe.
pub(crate) fn get_version(cmd: &str, args: &[&str]) -> Option<String> {
    let resolved = path_util::resolve_binary(cmd);
    let mut command = Command::new(&resolved);
    command.args(args);
    path_util::apply_path_to_cmd(&mut command);
    command
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

const SYSTEM_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

pub(crate) fn is_installed_binary_path(resolved: &str) -> bool {
    std::path::Path::new(resolved).is_file()
}

fn build_async_command(program: &str, args: &[&str]) -> tokio::process::Command {
    let mut std_cmd = Command::new(program);
    std_cmd.args(args);
    path_util::apply_path_to_cmd(&mut std_cmd);
    let mut cmd = tokio::process::Command::from(std_cmd);
    cmd.kill_on_drop(true);
    cmd
}

pub(crate) async fn probe_resolved_tool(
    resolved: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> (bool, String) {
    let mut cmd = build_async_command(resolved, args);
    match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
            (true, version)
        }
        Ok(Ok(_)) | Ok(Err(_)) | Err(_) => (is_installed_binary_path(resolved), String::new()),
    }
}

async fn probe_tool(cmd: &str, args: &[&str]) -> (bool, String) {
    let resolved = path_util::resolve_binary(cmd);
    probe_resolved_tool(&resolved, args, SYSTEM_PROBE_TIMEOUT).await
}

fn has_any_tool_detected(info: &SystemInfo) -> bool {
    info.colima_installed || info.docker_installed || info.lima_installed
}

fn cache_if_detected(
    cache: &std::sync::Mutex<crate::helpers::TimedCache<SystemInfo>>,
    info: &SystemInfo,
) {
    if has_any_tool_detected(info) {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(info.clone());
    }
}

/// Cached variant of [`check_system`]. Never caches an all-false detection result.
pub async fn get_cached_system_info() -> SystemInfo {
    let cached = {
        let guard = crate::helpers::SYSTEM_INFO_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.get_fresh()
    };
    if let Some(info) = cached {
        return info;
    }

    let info = match check_system().await {
        Ok(info) => info,
        Err(_) => crate::helpers::run_blocking(|| Ok(crate::helpers::load_system_info()))
            .await
            .unwrap_or_else(|_| crate::helpers::load_system_info()),
    };

    cache_if_detected(&crate::helpers::SYSTEM_INFO_CACHE, &info);
    info
}

/// Check system prerequisites.
/// Runs colima/docker/limactl probes in parallel with an 8s per-tool timeout
/// and falls back to binary-on-disk presence so one slow tool never hides the rest.
#[tauri::command]
pub async fn check_system() -> Result<SystemInfo, crate::error::ColimaError> {
    let (
        (colima_installed, colima_version),
        (docker_installed, docker_version),
        (lima_installed, lima_version),
    ) = tokio::join!(
        probe_tool("colima", &["--version"]),
        // Use --version (not context-dependent) to avoid Docker daemon connection
        probe_tool("docker", &["--version"]),
        probe_tool("limactl", &["--version"]),
    );

    Ok(SystemInfo {
        colima_installed,
        colima_version,
        docker_installed,
        docker_version,
        lima_installed,
        lima_version,
    })
}

/// Get Colima version string
#[tauri::command]
pub async fn get_colima_version() -> Result<String, crate::error::ColimaError> {
    let resolved = path_util::resolve_binary("colima");
    let mut cmd = build_async_command(&resolved, &["--version"]);

    match tokio::time::timeout(SYSTEM_PROBE_TIMEOUT, cmd.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        }
        Ok(Ok(output)) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let msg = if stderr.is_empty() {
                format!("Failed to get colima version: exit status {}", output.status)
            } else {
                format!("Failed to get colima version: {}", stderr)
            };
            Err(crate::error::ColimaError::from(msg))
        }
        Ok(Err(e)) => Err(crate::error::ColimaError::from(format!(
            "Failed to get colima version: {}",
            e
        ))),
        Err(_) => Err(crate::error::ColimaError::from(
            "Colima version check timed out".to_string(),
        )),
    }
}

/// Check if an optional tool is installed
#[tauri::command]
pub async fn check_tool(name: String) -> Result<serde_json::Value, crate::error::ColimaError> {
    async move {
    let allowed = ["kubectl", "kind", "helm", "krunkit", "nerdctl", "qemu-img"];
    if !allowed.contains(&name.as_str()) {
        return Err(format!("Unknown tool: {}", name));
    }
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::task::spawn_blocking(move || {
            let version = if name == "kubectl" {
                get_version(&name, &["version", "--client"])
            } else {
                get_version(&name, &["version"])
                    .or_else(|| get_version(&name, &["--version"]))
            };
            serde_json::json!({
                "installed": version.is_some(),
                "version": version.unwrap_or_default()
            })
        }),
    )
    .await;

    match result {
        Ok(Ok(json)) => Ok(json),
        Ok(Err(e)) => Err(format!("Task join error: {}", e)),
        Err(_) => Ok(serde_json::json!({ "installed": false, "version": "" })),
    }
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

// ===== Dependency setup =====
//
// Both of these were reachable over HTTP but had no `#[tauri::command]`, so the
// setup wizard failed in the desktop build — the same gap that was already fixed
// once for `lima_create`. The logic lives here and the HTTP routes delegate to
// it, so the two transports cannot drift apart again.

#[derive(Debug, Clone, Serialize)]
pub struct HomebrewStatus {
    pub installed: bool,
    pub version: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallResult {
    pub success: bool,
    pub output: String,
}

/// Blocking probe for Homebrew. `brew` lives in `/opt/homebrew/bin` on Apple
/// silicon, which a bundled .app does not inherit — hence `resolve_binary`.
pub fn homebrew_status_blocking() -> HomebrewStatus {
    let brew = path_util::resolve_binary("brew");
    let mut cmd = Command::new(&brew);
    cmd.arg("--version");
    path_util::apply_path_to_cmd(&mut cmd);

    match cmd.output() {
        Ok(o) if o.status.success() => HomebrewStatus {
            installed: true,
            version: String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string(),
        },
        _ => HomebrewStatus {
            installed: false,
            version: String::new(),
        },
    }
}

/// Check whether Homebrew is installed
#[tauri::command]
pub async fn check_homebrew() -> Result<HomebrewStatus, crate::error::ColimaError> {
    tokio::task::spawn_blocking(homebrew_status_blocking)
        .await
        .map_err(|e| crate::error::ColimaError::from(format!("Task join error: {}", e)))
}

/// Blocking install of one of the three dependencies the wizard manages.
///
/// `name` and `method` are both validated against fixed lists before anything is
/// spawned; neither ever reaches a shell.
pub fn install_dependency_blocking(name: &str, method: &str) -> Result<InstallResult, String> {
    const VALID_NAMES: [&str; 3] = ["colima", "docker", "lima"];
    if !VALID_NAMES.contains(&name) {
        return Err(format!("Invalid dependency name: {}", name));
    }

    // Package name per (method, dependency). Only apt renames anything.
    let pkg = match (method, name) {
        ("apt", "docker") => "docker.io".to_string(),
        ("brew" | "apt" | "nix" | "wsl-brew", n) => n.to_string(),
        ("manual", _) => {
            return Ok(InstallResult {
                success: true,
                output: "Manual installation: visit https://github.com/abiosoft/colima".to_string(),
            });
        }
        _ => return Err(format!("Unknown install method: {}", method)),
    };

    let mut cmd = match method {
        "brew" => {
            let mut c = Command::new(path_util::resolve_binary("brew"));
            c.args(["install", &pkg]);
            c
        }
        "apt" => {
            let mut c = Command::new("sudo");
            c.args(["apt-get", "install", "-y", &pkg]);
            c
        }
        "nix" => {
            let mut c = Command::new("nix-env");
            c.args(["-iA", &format!("nixpkgs.{}", pkg)]);
            c
        }
        "wsl-brew" => {
            let mut c = Command::new("wsl");
            c.args(["-e", "brew", "install", &pkg]);
            c
        }
        _ => return Err(format!("Unknown install method: {}", method)),
    };
    path_util::apply_path_to_cmd(&mut cmd);

    let output = cmd
        .output()
        .map_err(|e| format!("{} install failed: {}", method, e))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    if output.status.success() {
        Ok(InstallResult {
            success: true,
            output: if stdout.is_empty() { stderr } else { stdout },
        })
    } else {
        Ok(InstallResult {
            success: false,
            output: format!("Install failed: {}", stderr),
        })
    }
}

/// Install colima, docker, or lima through the chosen package manager
#[tauri::command]
pub async fn install_dependency(
    name: String,
    method: String,
) -> Result<InstallResult, crate::error::ColimaError> {
    tokio::task::spawn_blocking(move || install_dependency_blocking(&name, &method))
        .await
        .map_err(|e| format!("Task join error: {}", e))
        .and_then(|r| r)
        .map_err(crate::error::ColimaError::from)
}

// ===== Host Hardware Specs =====

#[derive(Debug, Clone, Serialize)]
pub struct HostSpecs {
    pub cpu_cores: u32,
    pub memory_gib: u32,
    pub disk_free_gib: u32,
    pub disk_total_gib: u32,
    pub arch: String,
    pub model: String,
}

fn parse_sysctl_u64(key: &str) -> Option<u64> {
    Command::new("sysctl")
        .args(["-n", key])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<u64>()
                .ok()
        })
}

struct StaticHostSpecs {
    cpu_cores: u32,
    memory_gib: u32,
    disk_total_gib: u32,
    arch: String,
    model: String,
}

const DISK_FREE_TTL: std::time::Duration = std::time::Duration::from_secs(30);

static STATIC_HOST_SPECS: std::sync::OnceLock<StaticHostSpecs> = std::sync::OnceLock::new();
static DISK_FREE_CACHE: std::sync::LazyLock<
    std::sync::Mutex<Option<(std::time::Instant, u32)>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

fn detect_disk_free_and_total() -> (u32, u32) {
    let output = Command::new("df")
        .args(["-g", "/"])
        .output()
        .ok()
        .filter(|o| o.status.success());
    if let Some(o) = output {
        let stdout = String::from_utf8_lossy(&o.stdout);
        // Parse second line: Filesystem 1G-blocks Used Available ...
        if let Some(line) = stdout.lines().nth(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            let total = cols.get(1).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            let free = cols.get(3).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            return (free, total);
        }
    }
    (0, 0)
}

fn cached_host_specs_fast() -> Option<HostSpecs> {
    let static_specs = STATIC_HOST_SPECS.get()?;
    let disk_free_gib = (*DISK_FREE_CACHE.lock().unwrap_or_else(|e| e.into_inner()))
        .filter(|(at, _)| at.elapsed() < DISK_FREE_TTL)
        .map(|(_, free)| free)?;
    Some(HostSpecs {
        cpu_cores: static_specs.cpu_cores,
        memory_gib: static_specs.memory_gib,
        disk_free_gib,
        disk_total_gib: static_specs.disk_total_gib,
        arch: static_specs.arch.clone(),
        model: static_specs.model.clone(),
    })
}

fn detect_static_host_specs() -> StaticHostSpecs {
    let arch = std::env::consts::ARCH.to_string();

    // CPU cores
    let cpu_cores = if cfg!(target_os = "macos") {
        parse_sysctl_u64("hw.ncpu").unwrap_or(1) as u32
    } else {
        // Linux: nproc or /proc/cpuinfo
        Command::new("nproc")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().ok())
            .unwrap_or(1)
    };

    // Total memory in GiB
    let memory_gib = if cfg!(target_os = "macos") {
        parse_sysctl_u64("hw.memsize").map_or(8, |bytes| (bytes / 1073741824) as u32)
    } else {
        // Linux: /proc/meminfo
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|content| {
                content
                    .lines()
                    .find(|l| l.starts_with("MemTotal:"))
                    .and_then(|l| {
                        l.split_whitespace()
                            .nth(1)
                            .and_then(|v| v.parse::<u64>().ok())
                            .map(|kb| (kb / 1048576) as u32) // kB -> GiB
                    })
            })
            .unwrap_or(8)
    };

    // Probe root volume once to seed both immutable total and TTL-cached free space.
    let (disk_free_gib, disk_total_gib) = detect_disk_free_and_total();
    *DISK_FREE_CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((std::time::Instant::now(), disk_free_gib));

    // Model name
    let model = if cfg!(target_os = "macos") {
        Command::new("sysctl")
            .args(["-n", "machdep.cpu.brand_string"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            // Apple Silicon doesn't have brand_string — fallback to hw.model
            .or_else(|| {
                Command::new("sysctl")
                    .args(["-n", "hw.model"])
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            })
            .unwrap_or_default()
    } else {
        // Linux: /proc/cpuinfo model name
        std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|c| {
                c.lines()
                    .find(|l| l.starts_with("model name"))
                    .map(|l| l.split(':').nth(1).unwrap_or("").trim().to_string())
            })
            .unwrap_or_default()
    };

    StaticHostSpecs {
        cpu_cores,
        memory_gib,
        disk_total_gib,
        arch,
        model,
    }
}

fn detect_disk_free_cached() -> u32 {
    if let Some((at, free)) = *DISK_FREE_CACHE.lock().unwrap_or_else(|e| e.into_inner()) {
        if at.elapsed() < DISK_FREE_TTL {
            return free;
        }
    }
    let (free, _) = detect_disk_free_and_total();
    *DISK_FREE_CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((std::time::Instant::now(), free));
    free
}

pub fn detect_host_specs() -> HostSpecs {
    if let Some(specs) = cached_host_specs_fast() {
        return specs;
    }
    let static_specs = STATIC_HOST_SPECS.get_or_init(detect_static_host_specs);
    let disk_free_gib = detect_disk_free_cached();
    HostSpecs {
        cpu_cores: static_specs.cpu_cores,
        memory_gib: static_specs.memory_gib,
        disk_free_gib,
        disk_total_gib: static_specs.disk_total_gib,
        arch: static_specs.arch.clone(),
        model: static_specs.model.clone(),
    }
}

/// Get host machine hardware specifications
#[tauri::command]
pub async fn host_specs() -> Result<HostSpecs, crate::error::ColimaError> {
    if let Some(specs) = cached_host_specs_fast() {
        return Ok(specs);
    }
    async move {
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio::task::spawn_blocking(detect_host_specs),
        )
        .await;

        match result {
            Ok(Ok(specs)) => Ok(specs),
            Ok(Err(e)) => Err(format!("Task join error: {}", e)),
            Err(_) => Err("Host specs detection timed out".to_string()),
        }
    }
    .await
    .map_err(|e: String| crate::error::ColimaError::from(e))
}

pub fn read_reference_from_dir(base_dir: &std::path::Path, rel_path: &str) -> Result<String, String> {
    let canon_base = base_dir
        .canonicalize()
        .map_err(|e| format!("Cannot resolve base resources dir {:?}: {e}", base_dir))?;

    let clean_rel = rel_path.trim().trim_start_matches('/');
    let clean_rel = clean_rel.strip_prefix("resources/").unwrap_or(clean_rel);

    // Reject absolute-after-strip paths (e.g. `/resources//etc/passwd`), NUL bytes,
    // and any `..` traversal BEFORE touching the host filesystem (prevents 403/404 oracle).
    if clean_rel.is_empty()
        || clean_rel.starts_with('/')
        || clean_rel.contains('\0')
        || !std::path::Path::new(clean_rel)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return Err("Access outside resources directory is denied".to_string());
    }

    let target_path = canon_base.join(clean_rel);
    let canon_target = target_path
        .canonicalize()
        .map_err(|e| format!("Failed to canonicalize reference path {:?}: {e}", target_path))?;

    if !canon_target.starts_with(&canon_base) {
        return Err("Access outside resources directory is denied".to_string());
    }

    if !canon_target.is_file() {
        return Err(format!("Reference target {:?} is not a file", canon_target));
    }

    crate::instance_reader::read_bounded_file(&canon_target, 512 * 1024)
        .map_err(|e| format!("Failed to read reference from {:?}: {e}", canon_target))
}

/// Resolve bundled `resources/` dir across Desktop, macOS `.app`, and dev/CLI runs.
pub fn resolve_resources_dir_auto() -> std::path::PathBuf {
    if let Some(app) = crate::docker_state::global_app_handle() {
        use tauri::Manager;
        if let Ok(dir) = app.path().resource_dir() {
            let sub = dir.join("resources");
            if sub.exists() {
                return sub;
            }
            if dir.exists() {
                return dir;
            }
        }
    }
    let exe_path = std::env::current_exe().unwrap_or_default();
    let bundled = exe_path
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("Resources").join("resources"));
    match bundled {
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
    }
}

pub fn read_reference_auto(rel_path: &str) -> Result<String, String> {
    let dir = resolve_resources_dir_auto();
    read_reference_from_dir(&dir, rel_path)
}

pub fn get_app_context_auto() -> String {
    let dir = resolve_resources_dir_auto();
    let home = std::env::var("HOME").ok().map(std::path::PathBuf::from);
    build_app_context_from_dir(&dir, home)
}

/// Read the bundled reference file and return its contents.
/// Used by the AI agent to inject authoritative ColimaUI + Colima knowledge
/// into the chat context (Tier 1 injection).
#[tauri::command]
pub async fn read_reference(app: tauri::AppHandle, path: String) -> Result<String, crate::error::ColimaError> {
    async move {
        use tauri::Manager;
        let resources_dir = app
            .path()
            .resource_dir()
            .map_err(|e| format!("Cannot resolve resource dir: {e}"))?
            .join("resources");
        read_reference_from_dir(&resources_dir, &path)
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

pub fn build_app_context_from_dir(resources_dir: &std::path::Path, home_dir: Option<std::path::PathBuf>) -> String {
    let mut context = String::new();

    if let Ok(sys) = std::fs::read_to_string(resources_dir.join("system_prompt.md")) {
        context.push_str(&sys);
        context.push_str("\n\n");
    }

    if let Ok(router) = std::fs::read_to_string(resources_dir.join("router.md")) {
        context.push_str(&router);
        context.push_str("\n\n");
    }

    let core_skill = resources_dir.join("skills").join("colima_ui").join("SKILL.md");
    if let Ok(skill_content) = std::fs::read_to_string(&core_skill) {
        context.push_str(&skill_content);
        context.push_str("\n\n");
    }

    if let Some(home) = home_dir {
        let plugins_file = home.join(".colima-ui").join("plugins.yaml");
        if let Ok(content) = std::fs::read_to_string(&plugins_file) {
            if let Ok(config) = serde_norway::from_str::<PluginsConfig>(&content) {
                if !config.plugins.is_empty() {
                    context.push_str("## Custom User Plugins / Skills\n\n");
                    context.push_str("The user has defined the following custom skills/shortcuts in their `~/.colima-ui/plugins.yaml`. You MUST prioritize them when applicable.\n\n");

                    for (name, plugin) in config.plugins {
                        context.push_str(&format!("### {}\n", name));
                        context.push_str(&format!("- **Description**: {}\n", plugin.description));

                        if let Some(prompt) = plugin.prompt {
                            context.push_str(&format!("- **Prompt/Trigger**: {}\n", prompt));
                        }

                        if let Some(cmd) = plugin.command {
                            let parts: Vec<&str> = cmd.split_whitespace().collect();
                            if !parts.is_empty() {
                                let c = parts[0];
                                let a: Vec<String> = parts[1..].iter().map(|s| format!("\"{}\"", s)).collect();
                                let args_str = format!("[{}]", a.join(", "));
                                context.push_str(&format!(
                                    "- **Action**: `{}` (Run via `[EVENT_APPROVE: cli-exec | {{\"command\": \"{}\", \"args\": {}}}]`)\n",
                                    cmd, c, args_str
                                ));
                            }
                        }
                        context.push('\n');
                    }
                }
            }
        }
    }

    context
}

#[tauri::command]
pub async fn get_app_context(app: tauri::AppHandle) -> Result<String, crate::error::ColimaError> {
    async move {
        use tauri::Manager;
        let resources_dir = app
            .path()
            .resource_dir()
            .map_err(|e| format!("Cannot resolve resource dir: {e}"))?
            .join("resources");
        let home_dir = app.path().home_dir().ok();
        Ok(build_app_context_from_dir(&resources_dir, home_dir))
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

static GLOBAL_RESOURCE_SAVER_STATE: std::sync::LazyLock<
    std::sync::Mutex<Arc<RwLock<ResourceSaverState>>>,
> = std::sync::LazyLock::new(|| {
    std::sync::Mutex::new(Arc::new(RwLock::new(ResourceSaverState::default())))
});

pub async fn set_resource_saver_shared(
    enabled: bool,
    threshold: u64,
) -> Result<String, crate::error::ColimaError> {
    let shared = {
        let guard = GLOBAL_RESOURCE_SAVER_STATE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Arc::clone(&*guard)
    };
    let mut s = shared.write().await;
    s.enabled = enabled;
    s.idle_minutes_threshold = threshold;
    s.idle_minutes_count = 0;
    Ok("Resource saver updated".to_string())
}

#[tauri::command]
pub async fn set_resource_saver(     enabled: bool,     threshold: u64,     state: tauri::State<'_, Arc<RwLock<ResourceSaverState>>> ) -> Result<(), crate::error::ColimaError> {
    async move {
    let mut s = state.write().await;
    s.enabled = enabled;
    s.idle_minutes_threshold = threshold;
    s.idle_minutes_count = 0; // reset on setting change
    Ok(())
    }
    .await.map_err(|e: String| crate::error::ColimaError::from(e))
}

pub fn start_resource_saver_daemon(state: Arc<RwLock<ResourceSaverState>>) {
    {
        let mut guard = GLOBAL_RESOURCE_SAVER_STATE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = Arc::clone(&state);
    }
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(tokio::time::Duration::from_secs(60)).await;

            let (enabled, threshold) = {
                let s = state.read().await;
                (s.enabled, s.idle_minutes_threshold)
            };
            if !enabled {
                continue;
            }

            let stats_res = crate::commands::runtime::run(
                vec![
                    "stats".into(),
                    "--no-stream".into(),
                    "--format".into(),
                    "{{.CPUPerc}}".into(),
                ],
                crate::commands::runtime::DEFAULT_TIMEOUT,
            )
            .await;

            let is_idle = match stats_res {
                Ok(output) if output.status.success() => {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    let mut total_cpu = 0.0;
                    for line in stdout.lines() {
                        let clean = line.replace('%', "").trim().to_string();
                        if let Ok(val) = clean.parse::<f64>() {
                            total_cpu += val;
                        }
                    }
                    total_cpu <= 1.0
                }
                _ => false,
            };

            let should_stop = {
                let mut s = state.write().await;
                if !s.enabled {
                    false
                } else if is_idle {
                    s.idle_minutes_count += 1;
                    if s.idle_minutes_count >= threshold {
                        s.idle_minutes_count = 0;
                        true
                    } else {
                        false
                    }
                } else {
                    s.idle_minutes_count = 0;
                    false
                }
            };

            if should_stop {
                let (_, profile, _) = crate::commands::runtime::detect_runtime();
                let _ = crate::commands::colima::stop_instance_cli(profile, false).await;
            }
        }
    });
}

/// Summary of the latest ColimaUI GitHub release check (fallback when signed `latest.json` is absent).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseUpdateCheck {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub release_name: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub has_signed_manifest: bool,
    pub no_published_release: bool,
    pub source: String,
}

const GITHUB_RELEASES_PAGE_URL: &str = "https://github.com/vnknowledge2014/omni-colima-ui/releases";
const GITHUB_RELEASES_LATEST_API_URL: &str =
    "https://api.github.com/repos/vnknowledge2014/omni-colima-ui/releases/latest";

fn parse_semver(raw: &str) -> (u64, u64, u64, Option<String>) {
    let trimmed = raw
        .trim()
        .strip_prefix('v')
        .or_else(|| raw.trim().strip_prefix('V'))
        .unwrap_or_else(|| raw.trim());
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p.trim().to_owned()).filter(|s| !s.is_empty())),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    (major, minor, patch, pre)
}

fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    let a_parts: Vec<&str> = a.split('.').collect();
    let b_parts: Vec<&str> = b.split('.').collect();
    for (pa, pb) in a_parts.iter().zip(b_parts.iter()) {
        let ord = match (pa.parse::<u64>(), pb.parse::<u64>()) {
            (Ok(na), Ok(nb)) => na.cmp(&nb),
            (Ok(_), Err(_)) => std::cmp::Ordering::Less,
            (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
            (Err(_), Err(_)) => pa.cmp(pb),
        };
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    a_parts.len().cmp(&b_parts.len())
}

/// Compare two SemVer strings (with optional leading `v`/`V` and prerelease suffix).
pub fn compare_semver(current: &str, latest: &str) -> std::cmp::Ordering {
    let (cmaj, cmin, cpat, cpre) = parse_semver(current);
    let (lmaj, lmin, lpat, lpre) = parse_semver(latest);
    match (cmaj, cmin, cpat).cmp(&(lmaj, lmin, lpat)) {
        std::cmp::Ordering::Equal => match (cpre, lpre) {
            (None, None) => std::cmp::Ordering::Equal,
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(a), Some(b)) => compare_prerelease(&a, &b),
        },
        other => other,
    }
}

fn normalize_version_display(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
        .to_owned()
}

/// Check the latest published ColimaUI release via GitHub Releases API using merged TLS roots.
pub async fn check_github_release_update() -> Result<ReleaseUpdateCheck, String> {
    check_github_release_update_at(GITHUB_RELEASES_LATEST_API_URL, env!("CARGO_PKG_VERSION")).await
}

/// Testable helper that fetches a GitHub Releases JSON endpoint and compares against `current_version`.
pub async fn check_github_release_update_at(
    api_url: &str,
    current_version: &str,
) -> Result<ReleaseUpdateCheck, String> {
    let current = normalize_version_display(current_version);
    let client = crate::tls_roots::client_builder()
        .timeout(std::time::Duration::from_secs(8))
        .user_agent(format!("ColimaUI/{current}"))
        .build()
        .map_err(|e| format!("failed to build update check HTTP client: {e}"))?;

    let resp = client
        .get(api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("error sending request for url ({api_url}): {e}"))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(ReleaseUpdateCheck {
            current_version: current.clone(),
            latest_version: current,
            update_available: false,
            release_url: GITHUB_RELEASES_PAGE_URL.to_owned(),
            release_name: String::new(),
            release_notes: String::new(),
            published_at: None,
            has_signed_manifest: false,
            no_published_release: true,
            source: "github_releases_api".to_owned(),
        });
    }

    if !resp.status().is_success() {
        return Err(format!(
            "GitHub Releases API returned HTTP {}",
            resp.status().as_u16()
        ));
    }

    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("invalid GitHub Releases JSON payload: {e}"))?;

    let tag_name = body
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim();
    if tag_name.is_empty() {
        return Ok(ReleaseUpdateCheck {
            current_version: current.clone(),
            latest_version: current,
            update_available: false,
            release_url: GITHUB_RELEASES_PAGE_URL.to_owned(),
            release_name: String::new(),
            release_notes: String::new(),
            published_at: None,
            has_signed_manifest: false,
            no_published_release: true,
            source: "github_releases_api".to_owned(),
        });
    }

    let latest = normalize_version_display(tag_name);
    let release_url = body
        .get("html_url")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| s.starts_with("https://"))
        .unwrap_or(GITHUB_RELEASES_PAGE_URL)
        .to_owned();
    let release_name = body
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(tag_name)
        .trim()
        .to_owned();
    let release_notes = body
        .get("body")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .chars()
        .take(4000)
        .collect::<String>();
    let published_at = body
        .get("published_at")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let has_signed_manifest = body
        .get("assets")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|assets| {
            assets.iter().any(|a| {
                a.get("name")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|n| n == "latest.json")
            })
        });

    let update_available = compare_semver(&current, &latest) == std::cmp::Ordering::Less;

    Ok(ReleaseUpdateCheck {
        current_version: current,
        latest_version: latest,
        update_available,
        release_url,
        release_name,
        release_notes,
        published_at,
        has_signed_manifest,
        no_published_release: false,
        source: "github_releases_api".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_read_reference_from_dir_security_and_stripping() {
        let temp = std::env::temp_dir().join(format!("colima_ui_test_ref_{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();

        let sub_dir = temp.join("subdir");
        fs::create_dir_all(&sub_dir).unwrap();

        let test_file = temp.join("sample.md");
        fs::write(&test_file, "Sample reference content").unwrap();

        // 1. Normal relative path
        let content = read_reference_from_dir(&temp, "sample.md").unwrap();
        assert_eq!(content, "Sample reference content");

        // 2. Path with resources/ prefix
        let content = read_reference_from_dir(&temp, "resources/sample.md").unwrap();
        assert_eq!(content, "Sample reference content");

        // 3. Path with leading slash and resources/ prefix
        let content = read_reference_from_dir(&temp, "/resources/sample.md").unwrap();
        assert_eq!(content, "Sample reference content");

        // 4. Directory traversal attempt
        let err = read_reference_from_dir(&temp, "../outside.txt").unwrap_err();
        assert!(err.contains("Access outside resources directory is denied") || err.contains("Failed to canonicalize"));

        // 5. Target is a directory, not a file
        let err = read_reference_from_dir(&temp, "subdir").unwrap_err();
        assert!(err.contains("is not a file"));

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn test_build_app_context_from_dir_deterministic_loading() {
        let temp = std::env::temp_dir().join(format!("colima_ui_test_ctx_{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(temp.join("skills").join("colima_ui")).unwrap();
        fs::create_dir_all(temp.join("skills").join("random_skill")).unwrap();

        fs::write(temp.join("system_prompt.md"), "PROMPT_HEADER").unwrap();
        fs::write(temp.join("router.md"), "ROUTER_HEADER").unwrap();
        fs::write(temp.join("skills").join("colima_ui").join("SKILL.md"), "COLIMA_UI_CORE_SKILL").unwrap();
        fs::write(temp.join("skills").join("random_skill").join("SKILL.md"), "SHOULD_NOT_BE_LOADED").unwrap();

        let home_temp = std::env::temp_dir().join(format!("colima_ui_test_home_{}", std::process::id()));
        let _ = fs::remove_dir_all(&home_temp);
        fs::create_dir_all(home_temp.join(".colima-ui")).unwrap();
        fs::write(
            home_temp.join(".colima-ui").join("plugins.yaml"),
            "plugins:\n  my_plugin:\n    description: Custom tool\n    command: my-tool run\n",
        ).unwrap();

        let context = build_app_context_from_dir(&temp, Some(home_temp.clone()));

        assert!(context.contains("PROMPT_HEADER"));
        assert!(context.contains("ROUTER_HEADER"));
        assert!(context.contains("COLIMA_UI_CORE_SKILL"));
        assert!(!context.contains("SHOULD_NOT_BE_LOADED"));
        assert!(context.contains("Custom User Plugins / Skills"));
        assert!(context.contains("my_plugin"));

        let _ = fs::remove_dir_all(&temp);
        let _ = fs::remove_dir_all(&home_temp);
    }

    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn unique_temp_dir(label: &str) -> TempDirGuard {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "colima_ui_sys_test_{}_{}_{}",
            label,
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDirGuard(dir)
    }

    #[test]
    fn is_installed_binary_path_checks_regular_files() {
        let dir = unique_temp_dir("is_file");
        let bin_path = dir.0.join("colima");
        fs::write(&bin_path, "#!/bin/sh\n").unwrap();

        assert!(is_installed_binary_path(bin_path.to_str().unwrap()));
        assert!(!is_installed_binary_path(dir.0.to_str().unwrap()));
        assert!(!is_installed_binary_path("colima-nonexistent-binary-name"));
        assert!(!is_installed_binary_path(
            dir.0.join("missing").to_str().unwrap()
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_resolved_tool_returns_stdout_on_success() {
        let (installed, version) = probe_resolved_tool(
            "/bin/echo",
            &["colima version 0.10.3"],
            std::time::Duration::from_secs(2),
        )
        .await;
        assert!(installed);
        assert_eq!(version, "colima version 0.10.3");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_resolved_tool_falls_back_to_disk_when_probe_fails() {
        use std::os::unix::fs::PermissionsExt;

        let dir = unique_temp_dir("fail_fallback");
        let script = dir.0.join("failing-colima");
        fs::write(&script, "#!/bin/sh\necho 'daemon error' >&2\nexit 1\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let (installed, version) = probe_resolved_tool(
            script.to_str().unwrap(),
            &["--version"],
            std::time::Duration::from_secs(2),
        )
        .await;
        assert!(
            installed,
            "existing binary on disk must report installed=true even on non-zero exit"
        );
        assert_eq!(version, "");

        let (missing_installed, missing_version) = probe_resolved_tool(
            dir.0.join("does-not-exist").to_str().unwrap(),
            &["--version"],
            std::time::Duration::from_secs(2),
        )
        .await;
        assert!(!missing_installed);
        assert_eq!(missing_version, "");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_resolved_tool_falls_back_to_disk_when_probe_times_out() {
        let start = std::time::Instant::now();
        let (installed, version) = probe_resolved_tool(
            "/bin/sleep",
            &["5"],
            std::time::Duration::from_millis(80),
        )
        .await;
        let elapsed = start.elapsed();

        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "timed-out probe must terminate promptly via kill_on_drop, took {:?}",
            elapsed
        );
        assert!(
            installed,
            "existing binary on disk must remain installed=true when probe times out"
        );
        assert_eq!(version, "");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_resolved_tool_runs_in_parallel_and_isolates_slow_probes() {
        let start = std::time::Instant::now();
        let (r1, r2, r3) = tokio::join!(
            probe_resolved_tool(
                "/bin/sh",
                &["-c", "sleep 0.35; printf 'tool-1'"],
                std::time::Duration::from_secs(2),
            ),
            probe_resolved_tool(
                "/bin/sh",
                &["-c", "sleep 0.35; printf 'tool-2'"],
                std::time::Duration::from_secs(2),
            ),
            probe_resolved_tool(
                "/bin/sh",
                &["-c", "sleep 0.35; printf 'tool-3'"],
                std::time::Duration::from_secs(2),
            ),
        );
        let parallel_elapsed = start.elapsed();

        assert_eq!(r1, (true, "tool-1".to_string()));
        assert_eq!(r2, (true, "tool-2".to_string()));
        assert_eq!(r3, (true, "tool-3".to_string()));
        assert!(
            parallel_elapsed < std::time::Duration::from_millis(850),
            "parallel probes took {:?}; expected max(probe) rather than sum (~1.05s)",
            parallel_elapsed
        );

        let iso_start = std::time::Instant::now();
        let (slow, docker, lima) = tokio::join!(
            probe_resolved_tool("/bin/sleep", &["5"], std::time::Duration::from_millis(80)),
            probe_resolved_tool(
                "/bin/echo",
                &["Docker version 29.10.1"],
                std::time::Duration::from_secs(2),
            ),
            probe_resolved_tool(
                "/bin/echo",
                &["limactl version 2.3.0"],
                std::time::Duration::from_secs(2),
            ),
        );
        assert!(iso_start.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(slow, (true, String::new()));
        assert_eq!(docker, (true, "Docker version 29.10.1".to_string()));
        assert_eq!(lima, (true, "limactl version 2.3.0".to_string()));
    }

    #[test]
    fn cache_if_detected_skips_all_false_and_stores_when_any_tool_present() {
        let cache = std::sync::Mutex::new(crate::helpers::TimedCache::new(
            std::time::Duration::from_secs(60),
        ));

        let all_false = SystemInfo {
            colima_installed: false,
            colima_version: String::new(),
            docker_installed: false,
            docker_version: String::new(),
            lima_installed: false,
            lima_version: String::new(),
        };
        assert!(!has_any_tool_detected(&all_false));
        cache_if_detected(&cache, &all_false);
        assert!(cache.lock().unwrap().get_fresh().is_none());

        let mut colima_only = all_false;
        colima_only.colima_installed = true;
        colima_only.colima_version = "colima version 0.10.3".to_string();
        assert!(has_any_tool_detected(&colima_only));
        cache_if_detected(&cache, &colima_only);

        let cached = cache.lock().unwrap().get_fresh().expect("should be cached");
        assert!(cached.colima_installed);
        assert_eq!(cached.colima_version, "colima version 0.10.3");
    }

    #[test]
    fn compare_semver_handles_prefixes_bumps_and_prereleases() {
        use std::cmp::Ordering;
        assert_eq!(compare_semver("0.4.0", "0.4.0"), Ordering::Equal);
        assert_eq!(compare_semver("0.4.0", "v0.4.0"), Ordering::Equal);
        assert_eq!(compare_semver("v0.4.0", "V0.4.0"), Ordering::Equal);
        assert_eq!(compare_semver("0.4.0", "0.4.1"), Ordering::Less);
        assert_eq!(compare_semver("0.4.0", "v0.5.0"), Ordering::Less);
        assert_eq!(compare_semver("0.4.0", "1.0.0"), Ordering::Less);
        assert_eq!(compare_semver("0.4.0", "0.3.13"), Ordering::Greater);
        assert_eq!(compare_semver("0.4.0-rc.1", "0.4.0"), Ordering::Less);
        assert_eq!(compare_semver("0.4.0", "0.4.0-beta.1"), Ordering::Greater);
        assert_eq!(compare_semver("0.4.0-rc.2", "0.4.0-rc.10"), Ordering::Less);
    }

    #[test]
    fn detect_host_specs_serves_warm_cache_fast_and_consistently() {
        let first = detect_host_specs();
        let warm_start = std::time::Instant::now();
        let second = detect_host_specs();
        let elapsed = warm_start.elapsed();
        assert_eq!(first.cpu_cores, second.cpu_cores);
        assert_eq!(first.memory_gib, second.memory_gib);
        assert_eq!(first.disk_total_gib, second.disk_total_gib);
        assert_eq!(first.arch, second.arch);
        assert_eq!(first.model, second.model);
        assert!(cached_host_specs_fast().is_some());
        assert!(
            elapsed < std::time::Duration::from_millis(5),
            "warm detect_host_specs took {:?}; expected sub-millisecond cached hit",
            elapsed
        );
    }
}

