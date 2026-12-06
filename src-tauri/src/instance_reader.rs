//! Direct filesystem reader for Colima instance state.
//!
//! Reads instance state directly from `~/.colima/` instead of shelling out
//! to `colima list --json` (which triggers slow macOS system_profiler calls).
//!
//! Structure:
//! ```text
//! ~/.colima/
//! ├── default/colima.yaml          # profile config
//! ├── myprofile/colima.yaml        # another profile
//! ├── _lima/
//! │   ├── colima/                  # lima instance for "default"
//! │   │   ├── ha.sock             # exists = VM running
//! │   │   └── colima.yaml
//! │   └── colima-myprofile/       # lima instance for other profiles
//! └── _store/, _templates/        # internal dirs (ignored)
//! ```

use serde::Deserialize;
use std::path::{Path, PathBuf};

use crate::commands::colima::ColimaInstance;

/// Deserialize a YAML string without coercing numbers or booleans into strings.
/// `serde_norway` coerces scalar numbers/bools when targeting `String` via
/// `deserialize_str`, whereas `deserialize_any` preserves the YAML scalar type.
fn deserialize_strict_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct StrictStringVisitor;
    impl serde::de::Visitor<'_> for StrictStringVisitor {
        type Value = String;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a YAML string")
        }

        fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
            Ok(value.to_owned())
        }

        fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Self::Value, E> {
            Ok(value)
        }

        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(String::new())
        }
    }

    deserializer.deserialize_any(StrictStringVisitor)
}

/// Partial deserialize of colima.yaml — only the fields we need.
#[derive(Deserialize, Default)]
struct ColimaConfig {
    #[serde(default)]
    cpu: u32,
    #[serde(default)]
    memory: u32,
    #[serde(default)]
    disk: u32,
    #[serde(default)]
    arch: String,
    #[serde(default, deserialize_with = "deserialize_strict_string")]
    runtime: String,
    #[serde(default)]
    kubernetes: KubernetesConfig,
    #[serde(default)]
    #[allow(dead_code)]
    hostname: String,
}

#[derive(Deserialize, Default)]
struct KubernetesConfig {
    #[serde(default)]
    enabled: bool,
}

/// Get the colima home directory.
/// Mirrors colima 0.10.x's own XDG resolution (config/files.go):
/// COLIMA_HOME (if the dir exists) > legacy ~/.colima (if it holds state) >
/// $XDG_CONFIG_HOME/colima (or ~/.config/colima, if it exists) > legacy ~/.colima.
/// Modern colima keeps profile configs, _templates and sockets under the
/// XDG config home; older installs keep them under ~/.colima.
pub fn colima_home() -> PathBuf {
    let colima_home_env = std::env::var("COLIMA_HOME").ok();
    let xdg_config_home_env = std::env::var("XDG_CONFIG_HOME").ok();
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    resolve_colima_home_with_xdg(
        colima_home_env.as_deref(),
        xdg_config_home_env.as_deref(),
        &home,
    )
}

/// Returns true when the legacy `~/.colima` directory holds real Colima state
/// (`_store/colima.json`, `_templates/default.yaml`, or `<profile>/colima.yaml`),
/// as opposed to a hollow directory stub.
pub fn legacy_colima_holds_state(home: &str) -> bool {
    let legacy = PathBuf::from(home).join(".colima");
    holds_colima_config_state(&legacy)
}

fn holds_colima_config_state(dir: &std::path::Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    if dir.join("_store").join("colima.json").exists()
        || dir.join("_templates").join("default.yaml").exists()
    {
        return true;
    }
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|e| e.path().is_dir() && e.path().join("colima.yaml").is_file())
    })
}

/// Resolution legs with explicit inputs, so they are testable without
/// mutating process env (tests run in parallel threads; env races forbid
/// `set_var` here).
pub fn resolve_colima_home(colima_home_env: Option<&str>, home: &str) -> PathBuf {
    resolve_colima_home_with_xdg(colima_home_env, None, home)
}

/// Same as [`resolve_colima_home`], additionally honoring a custom `XDG_CONFIG_HOME`
/// when set and non-empty (falling back to `{home}/.config/colima` when absent/blank).
pub fn resolve_colima_home_with_xdg(
    colima_home_env: Option<&str>,
    xdg_config_home_env: Option<&str>,
    home: &str,
) -> PathBuf {
    // COLIMA_HOME is honored only when the dir exists (colima's own rule).
    match colima_home_env.map(str::trim) {
        Some(dir) if !dir.is_empty() && std::path::Path::new(dir).is_dir() => {
            return PathBuf::from(dir);
        }
        _ => {}
    }
    let legacy = PathBuf::from(home).join(".colima");
    let xdg = match xdg_config_home_env.map(str::trim) {
        Some(custom_xdg) if !custom_xdg.is_empty() => PathBuf::from(custom_xdg).join("colima"),
        _ => PathBuf::from(home).join(".config").join("colima"),
    };

    // Prefer a candidate that actually contains colima state; the plain
    // existence check would let a hollow stub (created by colima's own
    // mkdir-fallback under a sanitized env) hijack the resolution.
    if legacy.is_dir() && holds_colima_config_state(&legacy) {
        return legacy;
    }
    if xdg.is_dir() {
        return xdg;
    }
    legacy
}

/// Map a profile name to its lima instance directory name.
/// "default" -> "colima", anything else -> "colima-{name}"
fn lima_instance_name(profile: &str) -> String {
    if profile == "default" {
        "colima".to_string()
    } else {
        format!("colima-{}", profile)
    }
}

/// Read the configured runtime from `~/.colima/<profile>/colima.yaml` directly without spawning `colima status`.
pub fn read_profile_runtime(profile: &str) -> String {
    read_profile_runtime_in(&colima_home(), profile)
}

/// Helper that reads profile runtime from a specified colima home directory (used in tests and internal callers).
pub fn read_profile_runtime_in(colima_home: &Path, profile: &str) -> String {
    if !crate::validation::is_valid_profile_name(profile) {
        return "docker".to_string();
    }
    let config_path = colima_home.join(profile).join("colima.yaml");
    if crate::validation::assert_parent_within(colima_home, &config_path).is_err() {
        return "docker".to_string();
    }
    if let Some(runtime) = read_bounded_file(&config_path, MAX_CONFIG_FILE_BYTES)
        .ok()
        .and_then(|content| serde_norway::from_str::<ColimaConfig>(&content).ok())
        .map(|cfg| cfg.runtime)
        .filter(|r| !r.is_empty())
    {
        return runtime;
    }
    "docker".to_string()
}

/// Resolve the accurate 4-tier status of a Colima instance:
/// - `"Stopped"`: Lima process is not alive
/// - `"Running"`: Lima process is alive, and either runtime is non-docker or Docker socket responds with HTTP 200 OK
/// - `"Starting"`: Lima process is alive, Docker socket not yet responding, and instance uptime < 90s
/// - `"Unhealthy"`: Lima process is alive, Docker socket not responding, and instance uptime >= 90s
pub fn resolve_instance_status(
    colima_home: &Path,
    profile: &str,
    lima_dir: &Path,
    runtime: &str,
) -> &'static str {
    if !crate::path_util::is_lima_instance_alive(lima_dir) {
        return "Stopped";
    }

    let is_docker = runtime.is_empty() || runtime == "docker";
    if is_docker {
        let sock = colima_home.join(profile).join("docker.sock");
        let healthy = crate::path_util::probe_docker_socket_cached(&sock)
            || (profile == "default"
                && crate::path_util::probe_docker_socket_cached(&colima_home.join("docker.sock")));
        if healthy {
            return "Running";
        }

        // Socket is not healthy. Determine if Starting (< 90s) or Unhealthy (>= 90s)
        let uptime_secs = std::fs::metadata(lima_dir.join("ha.pid"))
            .or_else(|_| std::fs::metadata(lima_dir.join("ha.sock")))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map_or(0, |d| d.as_secs());

        if uptime_secs < 90 {
            "Starting"
        } else {
            "Unhealthy"
        }
    } else {
        "Running"
    }
}

/// Resource fields of the lima instance colima generates from colima.yaml.
/// Lima writes sizes as strings ("4GiB"), cpus as a plain count.
#[derive(Deserialize, Default)]
struct LimaResources {
    #[serde(default)]
    cpus: u32,
    #[serde(default)]
    memory: String,
    #[serde(default)]
    disk: String,
}

/// Maximum config file size (1 MiB) accepted when reading YAML configs.
pub(crate) const MAX_CONFIG_FILE_BYTES: u64 = 1024 * 1024;

/// Read a regular file (following a symlink if present) up to `max_bytes` so a
/// symlink pointing at a huge or special file (e.g. `/dev/zero`) cannot OOM.
pub(crate) fn read_bounded_file(path: &Path, max_bytes: u64) -> Result<String, String> {
    use std::io::Read;
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("Cannot stat {}: {}", path.display(), e))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if meta.len() > max_bytes {
        return Err(format!(
            "{} exceeds maximum size of {} bytes",
            path.display(),
            max_bytes
        ));
    }
    let file = std::fs::File::open(path)
        .map_err(|e| format!("Cannot open {}: {}", path.display(), e))?;
    let mut buf = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("Cannot read {}: {}", path.display(), e))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "{} exceeds maximum size of {} bytes",
            path.display(),
            max_bytes
        ));
    }
    String::from_utf8(buf)
        .map_err(|e| format!("{} is not valid UTF-8: {}", path.display(), e))
}

/// Read cpus / memory / disk from `_lima/<instance>/lima.yaml`.
/// Returns `(cpus, memory_bytes, disk_bytes)`; any field lima omits comes back 0.
fn read_lima_resources(lima_dir: &Path) -> Option<(u32, u64, u64)> {
    let content = read_bounded_file(&lima_dir.join("lima.yaml"), MAX_CONFIG_FILE_BYTES).ok()?;
    let res: LimaResources = serde_norway::from_str(&content).ok()?;
    Some((
        res.cpus,
        crate::commands::engine_resources::parse_size_to_bytes(&res.memory).unwrap_or(0),
        crate::commands::engine_resources::parse_size_to_bytes(&res.disk).unwrap_or(0),
    ))
}

/// Read a single instance's state from the filesystem.
fn read_instance(colima_home: &Path, profile: &str) -> Option<ColimaInstance> {
    // The profile name becomes a path component. Reject anything that could
    // walk out of ~/.colima before touching the filesystem — this function is
    // also reached from HTTP routes.
    //
    // Log rather than dropping silently: colima permits some names this
    // validator rejects, and a profile vanishing from the dashboard with no
    // explanation reads as "my VM was deleted".
    if !crate::validation::is_valid_profile_name(profile) {
        eprintln!(
            "[instance_reader] skipping profile with unsupported name: {:?}",
            profile
        );
        return None;
    }
    let config_path = colima_home.join(profile).join("colima.yaml");

    // Defence in depth behind the name check: prove the profile directory
    // stays inside `colima_home`, while permitting `colima.yaml` itself to be
    // a symlink (e.g., managed in a dotfiles repository — GitHub #107).
    if let Err(e) = crate::validation::assert_parent_within(colima_home, &config_path) {
        eprintln!("[instance_reader] refusing to read {:?}: {}", profile, e);
        return None;
    }
    let lima_name = lima_instance_name(profile);
    let lima_dir = crate::path_util::lima_home().join(&lima_name);

    // Read and parse the colima.yaml config (bounded, regular-file checked).
    let config: ColimaConfig = match std::fs::symlink_metadata(&config_path) {
        Ok(sym_meta) => {
            if sym_meta.file_type().is_symlink() && std::fs::metadata(&config_path).is_err() {
                eprintln!(
                    "[instance_reader] broken colima.yaml symlink at {:?}, skipping",
                    config_path
                );
                return None;
            }
            let content = match read_bounded_file(&config_path, MAX_CONFIG_FILE_BYTES) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("[instance_reader] cannot read {:?}: {}", config_path, e);
                    return None;
                }
            };
            serde_norway::from_str(&content).unwrap_or_default()
        }
        Err(_) => {
            // No config file — if lima dir also doesn't exist, this is a stale/deleted profile
            if !lima_dir.exists() {
                return None;
            }
            ColimaConfig::default()
        }
    };

    let runtime = if config.runtime.is_empty() {
        "docker".to_string()
    } else {
        config.runtime
    };

    let status = resolve_instance_status(colima_home, profile, &lima_dir, &runtime);

    // Determine the display name (matches colima list output)
    // Colima lowercases profile names internally, so normalize to lowercase
    let name = if profile == "default" {
        "default".to_string()
    } else {
        profile.to_lowercase()
    };

    // Memory and disk are stored in GiB in colima.yaml but our struct uses bytes
    // to match what `colima list --json` returns
    let mut cpus = config.cpu;
    let mut memory_bytes = (config.memory as u64) * 1024 * 1024 * 1024;
    let mut disk_bytes = (config.disk as u64) * 1024 * 1024 * 1024;

    // colima.yaml is not always complete — profiles created by older colima
    // versions, or edited by hand, can omit these. The lima instance colima
    // generated from it always carries the real allocation, so prefer that over
    // inventing a number.
    if cpus == 0 || memory_bytes == 0 || disk_bytes == 0 {
        if let Some(lima) = read_lima_resources(&lima_dir) {
            if cpus == 0 {
                cpus = lima.0;
            }
            if memory_bytes == 0 {
                memory_bytes = lima.1;
            }
            if disk_bytes == 0 {
                disk_bytes = lima.2;
            }
        }
    }

    Some(ColimaInstance {
        name,
        status: status.to_string(),
        arch: if config.arch.is_empty() {
            std::env::consts::ARCH.to_string()
        } else {
            config.arch
        },
        // 0 means "unknown" and the UI renders it as such — a hardcoded 2 CPU /
        // 2 GiB / 60 GiB placeholder here used to be indistinguishable from a
        // real allocation.
        cpus,
        memory: memory_bytes,
        disk: disk_bytes,
        runtime,
        address: String::new(),
        kubernetes: config.kubernetes.enabled,
    })
}

const K3S_CHECK_TTL: std::time::Duration = std::time::Duration::from_secs(10);

static K3S_CHECK_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, bool)>>,
> = std::sync::OnceLock::new();

fn check_k3s_cached_with<F>(profile: &str, ttl: std::time::Duration, fetch: F) -> bool
where
    F: FnOnce(&str) -> bool,
{
    let cache_mutex =
        K3S_CHECK_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let now = std::time::Instant::now();
    {
        let cache = cache_mutex.lock().unwrap_or_else(|e| e.into_inner());
        match cache.get(profile) {
            Some(&(checked_at, running)) if now.duration_since(checked_at) < ttl => {
                return running;
            }
            _ => {}
        }
    }

    let running = fetch(profile);
    {
        let mut cache = cache_mutex.lock().unwrap_or_else(|e| e.into_inner());
        cache.insert(profile.to_string(), (std::time::Instant::now(), running));
    }
    running
}

/// Check if k3s is actually running for a profile via kubectl context check.
/// This is the fallback when colima.yaml says `kubernetes.enabled: false`
/// but K3s might actually be running (config out of sync).
/// Fix #11: Uses --request-timeout=3s to avoid blocking instance listing,
/// plus a 10-second TTL cache so `list_instances_fast()` does not repeatedly
/// spawn `kubectl` when `kubernetes: false`.
fn check_k3s_via_kubectl(profile: &str) -> bool {
    check_k3s_cached_with(profile, K3S_CHECK_TTL, |prof| {
        let context_name = if prof == "default" {
            "colima".to_string()
        } else {
            format!("colima-{}", prof)
        };

        let mut cmd = std::process::Command::new(crate::path_util::resolve_binary("kubectl"));
        crate::path_util::apply_path_to_cmd(&mut cmd);
        match cmd
            .args([
                "--context",
                &context_name,
                "--request-timeout=3s",
                "get",
                "nodes",
                "-o",
                "jsonpath={.items[0].status.nodeInfo.kubeletVersion}",
            ])
            .stderr(std::process::Stdio::null())
            .output()
        {
            Ok(output) if output.status.success() => {
                let version = String::from_utf8_lossy(&output.stdout);
                version.contains("k3s")
            }
            _ => false,
        }
    })
}

/// List all Colima instances by reading the filesystem directly.
/// This is ~60,000x faster than `colima list --json` because it avoids
/// spawning a subprocess that triggers macOS system_profiler.
pub fn list_instances_fast() -> Vec<ColimaInstance> {
    let home = colima_home();

    if !home.exists() {
        return vec![];
    }

    let mut instances = Vec::new();

    // Scan profile directories (skip internal dirs starting with "_")
    if let Ok(entries) = std::fs::read_dir(&home) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();

            // Skip internal dirs, files, and hidden entries
            if name.starts_with('_') || name.starts_with('.') {
                continue;
            }

            // Skip non-directories (docker.sock, ssh_config, etc.)
            if !entry.path().is_dir() {
                continue;
            }

            if let Some(instance) = read_instance(&home, &name) {
                instances.push(instance);
            }
        }
    }

    // Enrich: for running instances where config says k8s disabled,
    // check kubectl to see if k3s is actually running (config out of sync)
    for inst in &mut instances {
        if inst.status == "Running" && !inst.kubernetes {
            let profile = if inst.name == "default" {
                "default"
            } else {
                &inst.name
            };
            inst.kubernetes = check_k3s_via_kubectl(profile);
        }
    }

    // Sort: active/starting/unhealthy instances above stopped instances, then by profile name
    instances.sort_by(|a, b| {
        let a_active = a.status != "Stopped";
        let b_active = b.status != "Stopped";
        b_active.cmp(&a_active).then(a.name.cmp(&b.name))
    });

    instances
}

/// Return the names of any *running* Colima profiles that use the containerd runtime.
///
/// The Docker state watcher uses this to explain why the Docker socket is missing
/// even though a Colima VM is running. ColimaUI currently communicates through the
/// Docker REST API only, so a profile started with `--runtime containerd` leaves the
/// UI without a usable socket.
pub fn running_containerd_profiles() -> Vec<String> {
    let home = colima_home();
    let mut profiles = Vec::new();
    if !home.exists() {
        return profiles;
    }

    if let Ok(entries) = std::fs::read_dir(&home) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('_') || name.starts_with('.') {
                continue;
            }
            if !entry.path().is_dir() {
                continue;
            }
            let lima_name = lima_instance_name(&name);
            let lima_dir = crate::path_util::lima_home().join(lima_name);
            if !crate::path_util::is_lima_instance_alive(&lima_dir) {
                continue;
            }
            if let Some(inst) = read_instance(&home, &name) {
                if inst.runtime == "containerd" {
                    profiles.push(name);
                }
            }
        }
    }
    profiles
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_test_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(format!(
            "/tmp/cui-ir-test-{}-{}-{}",
            name,
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    struct DirCleanup(PathBuf);
    impl Drop for DirCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_read_profile_runtime() {
        let home = temp_test_dir("runtime");
        let _guard = DirCleanup(home.clone());

        // Profile 1: runtime containerd
        let prof1_dir = home.join("containerd_prof");
        std::fs::create_dir_all(&prof1_dir).unwrap();
        std::fs::write(
            prof1_dir.join("colima.yaml"),
            "cpu: 2\nruntime: containerd\n",
        )
        .unwrap();

        // Profile 2: default docker when empty or missing
        let prof2_dir = home.join("docker_prof");
        std::fs::create_dir_all(&prof2_dir).unwrap();
        std::fs::write(prof2_dir.join("colima.yaml"), "cpu: 4\n").unwrap();

        assert_eq!(
            read_profile_runtime_in(&home, "containerd_prof"),
            "containerd"
        );
        assert_eq!(read_profile_runtime_in(&home, "docker_prof"), "docker");
        assert_eq!(read_profile_runtime_in(&home, "nonexistent"), "docker");
    }

    #[test]
    #[cfg(unix)]
    fn test_resolve_instance_status_transitions() {
        let _guard = crate::path_util::test_probe_exclusive();
        crate::path_util::invalidate_probe_cache();

        let home = temp_test_dir("status");
        let _dir_guard = DirCleanup(home.clone());

        let profile = "testprof";
        let profile_dir = home.join(profile);
        std::fs::create_dir_all(&profile_dir).unwrap();

        let lima_dir = home.join("_lima").join("colima-testprof");
        std::fs::create_dir_all(&lima_dir).unwrap();

        // 1. Stopped: no ha.pid or ha.sock
        let status = resolve_instance_status(&home, profile, &lima_dir, "docker");
        assert_eq!(status, "Stopped");

        // 2. Starting: ha.pid with live PID, recent mtime (< 90s), but socket not responding
        let ha_pid = lima_dir.join("ha.pid");
        std::fs::write(&ha_pid, format!("{}\n", std::process::id())).unwrap();
        crate::path_util::invalidate_probe_cache();
        let status = resolve_instance_status(&home, profile, &lima_dir, "docker");
        assert_eq!(status, "Starting");

        // 3. Unhealthy: ha.pid with live PID, mtime >= 90s ago, socket not responding
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let old_time = (now - 120) as libc::time_t;
        let c_path = std::ffi::CString::new(ha_pid.to_str().unwrap()).unwrap();
        let times = [
            libc::timeval {
                tv_sec: old_time,
                tv_usec: 0,
            },
            libc::timeval {
                tv_sec: old_time,
                tv_usec: 0,
            },
        ];
        unsafe {
            libc::utimes(c_path.as_ptr(), times.as_ptr());
        }

        crate::path_util::invalidate_probe_cache();
        let status = resolve_instance_status(&home, profile, &lima_dir, "docker");
        assert_eq!(status, "Unhealthy");

        // 4. Running: Docker socket responds 200 OK.
        // Use distinct profile (testprof_running) so socket paths do not collide.
        let run_profile = "testprof_running";
        let run_profile_dir = home.join(run_profile);
        std::fs::create_dir_all(&run_profile_dir).unwrap();

        let run_lima_dir = home.join("_lima").join("colima-testprof_running");
        std::fs::create_dir_all(&run_lima_dir).unwrap();
        let run_ha_pid = run_lima_dir.join("ha.pid");
        std::fs::write(&run_ha_pid, format!("{}\n", std::process::id())).unwrap();

        let sock_path = run_profile_dir.join("docker.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock_path).unwrap();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                use std::io::{Read, Write};
                let mut buf = [0u8; 128];
                let _ = stream.read(&mut buf);
                let resp = b"HTTP/1.1 200 OK\r\n\r\nOK";
                let _ = stream.write_all(resp);
            }
        });

        crate::path_util::invalidate_probe_cache();
        let status = resolve_instance_status(&home, run_profile, &run_lima_dir, "docker");
        assert_eq!(status, "Running");
        let _ = handle.join();

        // 5. Non-docker runtime (e.g. containerd) returns Running when Lima is alive
        let status_containerd = resolve_instance_status(&home, profile, &lima_dir, "containerd");
        assert_eq!(status_containerd, "Running");
    }

    #[test]
    fn test_list_instances_sort_order() {
        let mut instances = [
            ColimaInstance {
                name: "zebra".to_string(),
                status: "Stopped".to_string(),
                arch: "aarch64".to_string(),
                cpus: 2,
                memory: 1024,
                disk: 1024,
                runtime: "docker".to_string(),
                address: String::new(),
                kubernetes: false,
            },
            ColimaInstance {
                name: "alpha".to_string(),
                status: "Stopped".to_string(),
                arch: "aarch64".to_string(),
                cpus: 2,
                memory: 1024,
                disk: 1024,
                runtime: "docker".to_string(),
                address: String::new(),
                kubernetes: false,
            },
            ColimaInstance {
                name: "beta".to_string(),
                status: "Starting".to_string(),
                arch: "aarch64".to_string(),
                cpus: 2,
                memory: 1024,
                disk: 1024,
                runtime: "docker".to_string(),
                address: String::new(),
                kubernetes: false,
            },
            ColimaInstance {
                name: "gamma".to_string(),
                status: "Running".to_string(),
                arch: "aarch64".to_string(),
                cpus: 2,
                memory: 1024,
                disk: 1024,
                runtime: "docker".to_string(),
                address: String::new(),
                kubernetes: false,
            },
        ];

        instances.sort_by(|a, b| {
            let a_active = a.status != "Stopped";
            let b_active = b.status != "Stopped";
            b_active.cmp(&a_active).then(a.name.cmp(&b.name))
        });

        let names: Vec<&str> = instances.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["beta", "gamma", "alpha", "zebra"]);
    }

    // --- colima home resolution (see resolve_colima_home) ---

    #[test]
    fn test_resolve_colima_home_env_dir_wins() {
        // COLIMA_HOME with an existing dir outranks both filesystem legs
        let temp_home = temp_test_dir("res-env");
        let env_dir = temp_test_dir("res-env-dir");
        std::fs::create_dir_all(temp_home.join(".config").join("colima")).unwrap();
        assert_eq!(
            resolve_colima_home(Some(env_dir.to_str().unwrap()), temp_home.to_str().unwrap()),
            env_dir
        );
    }

    #[test]
    fn test_resolve_colima_home_env_nonexistent_is_ignored() {
        // COLIMA_HOME pointing at a missing dir must NOT poison the result:
        // colima itself only honors the var when the dir exists (verified
        // against colima 0.10.x behavior on 2026-10-28).
        let temp_home = temp_test_dir("res-env-missing");
        let xdg = temp_home.join(".config").join("colima");
        std::fs::create_dir_all(&xdg).unwrap();
        let bogus = "/tmp/colima-ui-no-such-dir-12345";
        assert_eq!(
            resolve_colima_home(Some(bogus), temp_home.to_str().unwrap()),
            xdg
        );
    }

    #[test]
    fn test_resolve_colima_home_legacy_preferred_over_xdg() {
        let temp_home = temp_test_dir("res-legacy");
        let legacy = temp_home.join(".colima");
        let legacy_default = legacy.join("default");
        std::fs::create_dir_all(&legacy_default).unwrap();
        std::fs::write(legacy_default.join("colima.yaml"), "cpu: 2\n").unwrap();
        std::fs::create_dir_all(temp_home.join(".config").join("colima")).unwrap();
        assert_eq!(
            resolve_colima_home(None, temp_home.to_str().unwrap()),
            legacy
        );
    }

    #[test]
    fn test_resolve_colima_home_xdg_when_legacy_missing() {
        // the case this patch exists for: modern XDG-relocated colima install
        let temp_home = temp_test_dir("res-xdg");
        let xdg = temp_home.join(".config").join("colima");
        std::fs::create_dir_all(&xdg).unwrap();
        assert_eq!(resolve_colima_home(None, temp_home.to_str().unwrap()), xdg);
    }

    #[test]
    fn test_resolve_colima_home_defaults_legacy_when_nothing_exists() {
        let temp_home = temp_test_dir("res-none");
        assert_eq!(
            resolve_colima_home(None, temp_home.to_str().unwrap()),
            temp_home.join(".colima")
        );
    }

    #[test]
    fn test_resolve_colima_home_hollow_stub_is_skipped() {
        // a hollow legacy dir (colima's mkdir-fallback stub: empty _lima/
        // _store/default, no config anywhere) must not hijack the resolution
        // away from an XDG home that actually holds state — this was the
        // recurring "colima is ignored but the stub keeps coming back" bug.
        let temp_home = temp_test_dir("res-hollow");
        std::fs::create_dir_all(temp_home.join(".colima").join("default")).unwrap();
        std::fs::create_dir_all(temp_home.join(".colima").join("_store")).unwrap();
        std::fs::create_dir_all(temp_home.join(".colima").join("_lima")).unwrap();
        let xdg_home = temp_home.join(".config").join("colima");
        let xdg_default = xdg_home.join("default");
        std::fs::create_dir_all(&xdg_default).unwrap();
        std::fs::write(xdg_default.join("colima.yaml"), "cpu: 4\n").unwrap();
        assert_eq!(
            resolve_colima_home(None, temp_home.to_str().unwrap()),
            xdg_home
        );
    }

    #[test]
    fn test_profile_runtime_read_from_xdg_home() {
        // end-to-end over the resolution: instance reading works against an
        // XDG-layout colima home, not just the legacy one — the exact shape
        // of a relocated colima 0.10 install
        let temp_home = temp_test_dir("res-xdg-runtime");
        let profile_dir = temp_home.join(".config").join("colima").join("default");
        std::fs::create_dir_all(&profile_dir).unwrap();
        std::fs::write(
            profile_dir.join("colima.yaml"),
            "cpu: 4\nruntime: containerd\n",
        )
        .unwrap();
        assert_eq!(
            read_profile_runtime_in(
                &resolve_colima_home(None, temp_home.to_str().unwrap()),
                "default"
            ),
            "containerd"
        );
    }

    #[test]
    fn test_resolve_colima_home_custom_xdg_config_home() {
        let temp_home = temp_test_dir("res-custom-xdg-home");
        let custom_xdg = temp_test_dir("res-custom-xdg-root");
        let _g1 = DirCleanup(temp_home.clone());
        let _g2 = DirCleanup(custom_xdg.clone());

        let custom_colima = custom_xdg.join("colima");
        std::fs::create_dir_all(&custom_colima).unwrap();
        // Default ~/.config/colima also exists — custom XDG_CONFIG_HOME must win over it.
        std::fs::create_dir_all(temp_home.join(".config").join("colima")).unwrap();

        assert_eq!(
            resolve_colima_home_with_xdg(
                None,
                Some(custom_xdg.to_str().unwrap()),
                temp_home.to_str().unwrap()
            ),
            custom_colima
        );

        // Blank/whitespace XDG_CONFIG_HOME falls back to {home}/.config/colima.
        assert_eq!(
            resolve_colima_home_with_xdg(None, Some("   "), temp_home.to_str().unwrap()),
            temp_home.join(".config").join("colima")
        );
    }

    #[test]
    fn test_k3s_check_cache_ttl() {
        use std::sync::atomic::AtomicUsize;

        let calls = AtomicUsize::new(0);
        let prof = format!("cache-test-{}", std::process::id());

        let first = check_k3s_cached_with(&prof, std::time::Duration::from_secs(10), |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            true
        });
        assert!(first);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Within TTL: cached result returned without invoking fetch closure.
        let second = check_k3s_cached_with(&prof, std::time::Duration::from_secs(10), |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            false
        });
        assert!(second);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Zero TTL forces cache miss and updates cached value.
        let third = check_k3s_cached_with(&prof, std::time::Duration::ZERO, |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            false
        });
        assert!(!third);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    #[cfg(unix)]
    fn test_read_instance_follows_symlinked_colima_yaml() {
        let home = temp_test_dir("symlink-home");
        let dotfiles = temp_test_dir("symlink-dotfiles");
        let _g1 = DirCleanup(home.clone());
        let _g2 = DirCleanup(dotfiles.clone());

        let profile_dir = home.join("default");
        std::fs::create_dir_all(&profile_dir).unwrap();
        let target_yaml = dotfiles.join("colima.yaml");
        std::fs::write(
            &target_yaml,
            "cpu: 6\nmemory: 8\ndisk: 80\nruntime: docker\narch: aarch64\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(&target_yaml, profile_dir.join("colima.yaml")).unwrap();

        let inst = read_instance(&home, "default")
            .expect("profile with symlinked colima.yaml must be readable");
        assert_eq!(inst.name, "default");
        assert_eq!(inst.cpus, 6);
        assert_eq!(inst.memory, 8 * 1024 * 1024 * 1024);
        assert_eq!(inst.runtime, "docker");
    }

    #[test]
    #[cfg(unix)]
    fn test_read_instance_rejects_symlinked_profile_dir() {
        let home = temp_test_dir("symlink-dir-home");
        let external = temp_test_dir("symlink-dir-ext");
        let _g1 = DirCleanup(home.clone());
        let _g2 = DirCleanup(external.clone());

        std::fs::write(external.join("colima.yaml"), "cpu: 2\nmemory: 2\n").unwrap();
        std::os::unix::fs::symlink(&external, home.join("escaped")).unwrap();

        assert!(
            read_instance(&home, "escaped").is_none(),
            "profile directory symlinked outside colima_home must be refused"
        );
    }
}
