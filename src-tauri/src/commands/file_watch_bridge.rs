//! Host-to-guest inotify file watch bridge for bind-mounted container folders.
//!
//! macOS VirtioFS / gRPC-FUSE mounts do not always propagate host `kqueue`
//! file-modification events into the Linux guest VM's `inotify` subsystem for
//! dev watchers (Vite, webpack, Next.js, nodemon, cargo-watch).
//!
//! Instead of allocating thousands of global OS file descriptors via `FSEvents`
//! or `inotify` per watched workspace, this bridge runs a lightweight bounded
//! directory snapshotter (`DirectorySnapshot::scan`) with coalesced debouncing
//! and nudges guest inotify via argv-safe:
//! `docker exec -- <container_id> touch -c -h -- <guest_path>`
//! (`-c` = `--no-create`, `-h` = `--no-dereference`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::commands::activity::{self, ActivityEntry, ActivityKind};
use crate::commands::runtime;

/// Directories skipped by default during bounded snapshot scans.
pub const DEFAULT_IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    ".next",
    "__pycache__",
    ".venv",
];

const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(500);
const DEFAULT_DEBOUNCE_WINDOW: Duration = Duration::from_millis(120);
const MAX_SNAPSHOT_ENTRIES: usize = 25_000;
const MAX_SNAPSHOT_DEPTH: usize = 16;
const MAX_WATCH_BRIDGES: usize = 32;
const TOUCH_BATCH_SIZE: usize = 64;

/// A container bind mount discovered from `docker inspect`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BindMountInfo {
    pub container_id: String,
    pub container_name: String,
    pub host_path: String,
    pub guest_path: String,
    pub rw: bool,
}

/// Live status for one active (or recently stopped) file watch bridge.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WatchBridgeStatus {
    pub id: String,
    pub container_id: String,
    pub container_name: String,
    pub host_path: String,
    pub guest_path: String,
    pub running: bool,
    pub events_synced: u64,
    pub last_event_at: Option<String>,
    pub ignored_patterns: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub len: u64,
    pub modified_ns: u128,
}

/// Bounded snapshot of regular files under a watched host directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectorySnapshot {
    pub root: PathBuf,
    pub entries: BTreeMap<PathBuf, FileStamp>,
    pub truncated: bool,
}

impl DirectorySnapshot {
    /// Scan `root` up to `max_entries` files and `max_depth` directory levels.
    ///
    /// `max_depth = 0` scans no files; `max_depth = 1` scans immediate files in
    /// `root` without descending into subdirectories. Symlinks and
    /// [`DEFAULT_IGNORED_DIRS`] are skipped.
    pub fn scan(root: &Path, max_entries: usize, max_depth: usize) -> Result<Self, String> {
        let meta = std::fs::symlink_metadata(root)
            .map_err(|e| format!("Cannot inspect host directory {}: {e}", root.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "Host watch directory {} must not be a symlink",
                root.display()
            ));
        }
        if !meta.is_dir() {
            return Err(format!(
                "Host watch path {} is not a directory",
                root.display()
            ));
        }

        let mut entries = BTreeMap::new();
        let mut truncated = false;
        if max_depth > 0 && max_entries > 0 {
            scan_dir_recursive(
                root,
                1,
                max_depth,
                max_entries,
                &mut entries,
                &mut truncated,
            )?;
        }

        Ok(Self {
            root: root.to_path_buf(),
            entries,
            truncated,
        })
    }
}

fn is_ignored_dir_name(name: &str) -> bool {
    DEFAULT_IGNORED_DIRS.contains(&name)
}

fn scan_dir_recursive(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    max_entries: usize,
    entries: &mut BTreeMap<PathBuf, FileStamp>,
    truncated: &mut bool,
) -> Result<(), String> {
    if entries.len() >= max_entries {
        *truncated = true;
        return Ok(());
    }

    let read_dir = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Ok(()),
        Err(e) => return Err(format!("Failed to read directory {}: {e}", dir.display())),
    };

    let mut subdirs = Vec::new();
    for entry_res in read_dir {
        if entries.len() >= max_entries {
            *truncated = true;
            break;
        }
        let Ok(entry) = entry_res else {
            continue;
        };
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        // Never follow symlinks to avoid loops and host escapes.
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if is_ignored_dir_name(&name_str) {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            if depth < max_depth {
                subdirs.push(path);
            }
        } else if ft.is_file() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let modified_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            entries.insert(
                path,
                FileStamp {
                    len: meta.len(),
                    modified_ns,
                },
            );
        }
    }

    subdirs.sort();
    for subdir in subdirs {
        if entries.len() >= max_entries {
            *truncated = true;
            break;
        }
        scan_dir_recursive(
            &subdir,
            depth + 1,
            max_depth,
            max_entries,
            entries,
            truncated,
        )?;
    }
    Ok(())
}

/// Return all created, modified, or deleted file paths between `old` and `new`.
pub fn diff_snapshots(old: &DirectorySnapshot, new: &DirectorySnapshot) -> Vec<PathBuf> {
    let mut changed = BTreeSet::new();

    for (path, new_stamp) in &new.entries {
        match old.entries.get(path) {
            None => {
                changed.insert(path.clone());
            }
            Some(old_stamp) if old_stamp != new_stamp => {
                changed.insert(path.clone());
            }
            Some(_) => {}
        }
    }

    for path in old.entries.keys() {
        if !new.entries.contains_key(path) {
            changed.insert(path.clone());
        }
    }

    changed.into_iter().collect()
}

/// Parse bind mounts from `docker inspect` (array or single object JSON).
pub fn parse_bind_mounts_from_inspect(
    container_id: &str,
    container_name: &str,
    json: &str,
) -> Result<Vec<BindMountInfo>, String> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|e| format!("Failed to parse container inspect JSON: {e}"))?;

    let obj = if let Some(arr) = value.as_array() {
        if arr.is_empty() {
            return Ok(Vec::new());
        }
        if !container_id.is_empty() {
            arr.iter()
                .find(|item| {
                    item.get("Id")
                        .and_then(|v| v.as_str())
                        .is_some_and(|id| id == container_id || id.starts_with(container_id))
                })
                .unwrap_or(&arr[0])
        } else {
            &arr[0]
        }
    } else if value.is_object() {
        &value
    } else {
        return Err("Container inspect JSON must be an object or array".to_string());
    };

    let resolved_id = if container_id.trim().is_empty() {
        obj.get("Id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    } else {
        container_id.trim().to_string()
    };

    let resolved_name = if container_name.trim().is_empty() {
        obj.get("Name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim_start_matches('/')
            .to_string()
    } else {
        container_name.trim().trim_start_matches('/').to_string()
    };

    let Some(mounts) = obj.get("Mounts").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };

    let mut out = Vec::new();
    for mount in mounts {
        let mount_type = mount.get("Type").and_then(|v| v.as_str()).unwrap_or("");
        if !mount_type.eq_ignore_ascii_case("bind") {
            continue;
        }
        let host_path = mount
            .get("Source")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let guest_path = mount
            .get("Destination")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if host_path.is_empty() || guest_path.is_empty() {
            continue;
        }
        let rw = mount
            .get("RW")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| {
                let mode = mount.get("Mode").and_then(|v| v.as_str()).unwrap_or("rw");
                !mode
                    .split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case("ro"))
            });

        out.push(BindMountInfo {
            container_id: resolved_id.clone(),
            container_name: resolved_name.clone(),
            host_path,
            guest_path,
            rw,
        });
    }

    Ok(out)
}

fn lexically_normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn is_broad_root_path(path: &Path) -> bool {
    let norm = lexically_normalize_path(path);
    let s = norm.to_string_lossy();
    let trimmed = if s.len() > 1 {
        s.trim_end_matches('/')
    } else {
        s.as_ref()
    };

    if matches!(
        trimmed,
        "/" | "/Users" | "/home" | "/System/Volumes/Data/Users" | "/System/Volumes/Data/home"
    ) {
        return true;
    }

    if let Ok(home) = std::env::var("HOME") {
        let home_trimmed = home.trim();
        if !home_trimmed.is_empty() {
            let home_norm = lexically_normalize_path(Path::new(home_trimmed));
            if norm == home_norm {
                return true;
            }
            if Path::new(home_trimmed)
                .canonicalize()
                .is_ok_and(|home_canon| norm == home_canon)
            {
                return true;
            }
        }
    }

    false
}

fn normalize_guest_watch_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Guest path must not be empty".to_string());
    }
    if trimmed.len() > 4096 {
        return Err("Guest path exceeds maximum length".to_string());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("Guest path contains control characters".to_string());
    }
    const BANNED_SHELL_CHARS: &[char] = &[';', '`', '$', '|', '&', '<', '>', '\'', '"', '\\', '\0'];
    if trimmed.chars().any(|c| BANNED_SHELL_CHARS.contains(&c)) {
        return Err("Guest path contains forbidden characters".to_string());
    }
    if !trimmed.starts_with('/') {
        return Err(format!("Guest path must be absolute: {trimmed:?}"));
    }

    let mut parts: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                return Err("Guest path must not contain '..' traversal".to_string());
            }
            s => parts.push(s),
        }
    }

    if parts.is_empty() {
        Ok("/".to_string())
    } else {
        Ok(format!("/{}", parts.join("/")))
    }
}

/// Validate container ID, host directory, and guest path for file watch bridging.
///
/// Rejects sensitive host paths (`crate::validation::is_sensitive_host_path`),
/// `/`, `/Users`, `/home`, and `$HOME` root itself, and requires an existing
/// non-symlink host directory.
pub fn validate_watch_mount(
    container_id: &str,
    host_path: &str,
    guest_path: &str,
) -> Result<(PathBuf, String), String> {
    if container_id.starts_with('-') || !crate::validation::is_valid_container_id(container_id) {
        return Err(format!("Invalid container ID: {container_id:?}"));
    }

    let trimmed_host = host_path.trim();
    if trimmed_host.is_empty() {
        return Err("Host path must not be empty".to_string());
    }
    if trimmed_host.chars().any(|c| c.is_control()) {
        return Err("Host path contains control characters".to_string());
    }

    let raw_host = Path::new(trimmed_host);
    if is_broad_root_path(raw_host) {
        return Err(format!(
            "Watching broad root directory '{trimmed_host}' is not permitted"
        ));
    }
    if crate::validation::is_sensitive_host_path(raw_host) {
        return Err(format!(
            "Watching sensitive host path '{trimmed_host}' is not permitted"
        ));
    }

    let meta = std::fs::symlink_metadata(raw_host)
        .map_err(|e| format!("Host directory does not exist ({trimmed_host}): {e}"))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "Host watch path '{trimmed_host}' must not be a symlink"
        ));
    }
    if !meta.is_dir() {
        return Err(format!(
            "Host watch path '{trimmed_host}' is not a directory"
        ));
    }

    let canon_host = raw_host
        .canonicalize()
        .map_err(|e| format!("Failed to resolve host path '{trimmed_host}': {e}"))?;
    if !canon_host.is_dir() {
        return Err(format!(
            "Resolved host watch path '{}' is not a directory",
            canon_host.display()
        ));
    }
    if is_broad_root_path(&canon_host) {
        return Err(format!(
            "Watching broad root directory '{}' is not permitted",
            canon_host.display()
        ));
    }
    if crate::validation::is_sensitive_host_path(&canon_host) {
        return Err(format!(
            "Watching sensitive host path '{}' is not permitted",
            canon_host.display()
        ));
    }

    let norm_guest = normalize_guest_watch_path(guest_path)?;
    Ok((canon_host, norm_guest))
}

fn resolve_deepest_existing_for_prefix(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    let mut remainder: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = path;
    while let Some(name) = cursor.file_name() {
        remainder.push(name.to_os_string());
        match cursor.parent() {
            Some(parent) => {
                if let Ok(mut canon) = parent.canonicalize() {
                    for seg in remainder.into_iter().rev() {
                        canon.push(seg);
                    }
                    return lexically_normalize_path(&canon);
                }
                cursor = parent;
            }
            None => break,
        }
    }
    lexically_normalize_path(path)
}

/// Map a changed host path inside `host_root` to its corresponding path inside
/// `guest_root`, rejecting any `..` traversal or prefix escape.
pub fn map_host_to_guest_path(
    host_root: &Path,
    guest_root: &str,
    changed_host_path: &Path,
) -> Result<String, String> {
    let norm_guest_root = normalize_guest_watch_path(guest_root)?;

    let changed_str = changed_host_path.to_string_lossy();
    if changed_str.is_empty() || changed_str.chars().any(|c| c.is_control()) {
        return Err("Changed host path is empty or contains control characters".to_string());
    }

    for comp in changed_host_path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(format!(
                "Path traversal '..' is not permitted in host path: {}",
                changed_host_path.display()
            ));
        }
    }

    let norm_root = resolve_deepest_existing_for_prefix(host_root);
    let candidate = if changed_host_path.is_absolute() {
        // Reject symlinks that resolve outside host_root if the target still exists.
        if let Ok(meta) = std::fs::symlink_metadata(changed_host_path) {
            if meta.file_type().is_symlink() {
                let target_canon = changed_host_path.canonicalize().map_err(|e| {
                    format!(
                        "Cannot resolve symlink {}: {e}",
                        changed_host_path.display()
                    )
                })?;
                if !target_canon.starts_with(&norm_root) {
                    return Err(format!(
                        "Symlink {} escapes host root {}",
                        changed_host_path.display(),
                        norm_root.display()
                    ));
                }
            }
        }
        resolve_deepest_existing_for_prefix(changed_host_path)
    } else {
        let joined = norm_root.join(changed_host_path);
        resolve_deepest_existing_for_prefix(&joined)
    };

    let rel = candidate.strip_prefix(&norm_root).map_err(|_| {
        format!(
            "Host path {} escapes watch root {}",
            candidate.display(),
            norm_root.display()
        )
    })?;

    let mut rel_segments = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(s) => {
                let part = s.to_string_lossy();
                if !part.is_empty() {
                    rel_segments.push(part.into_owned());
                }
            }
            Component::CurDir => {}
            _ => {
                return Err(format!(
                    "Unexpected path component while mapping {}",
                    changed_host_path.display()
                ));
            }
        }
    }

    if rel_segments.is_empty() {
        Ok(norm_guest_root)
    } else if norm_guest_root == "/" {
        Ok(format!("/{}", rel_segments.join("/")))
    } else {
        Ok(format!("{norm_guest_root}/{}", rel_segments.join("/")))
    }
}

/// Build argv for `docker exec -- <container_id> touch -c -h -- <guest_paths...>`.
pub fn build_touch_nudge_args(
    container_id: &str,
    guest_paths: &[String],
) -> Result<Vec<String>, String> {
    if container_id.starts_with('-') || !crate::validation::is_valid_container_id(container_id) {
        return Err(format!("Invalid container ID: {container_id:?}"));
    }
    if guest_paths.is_empty() {
        return Err("At least one guest path is required".to_string());
    }

    let mut args = vec![
        "exec".to_string(),
        "--".to_string(),
        container_id.to_string(),
        "touch".to_string(),
        "-c".to_string(),
        "-h".to_string(),
        "--".to_string(),
    ];
    for p in guest_paths {
        let normalized = normalize_guest_watch_path(p)?;
        args.push(normalized);
    }
    Ok(args)
}

// ---------------------------------------------------------------------------
// Global Watch Bridge Registry & Background Poller Task
// ---------------------------------------------------------------------------

struct BridgeRecord {
    status: Arc<Mutex<WatchBridgeStatus>>,
    shutdown_tx: watch::Sender<bool>,
    task: JoinHandle<()>,
}

static WATCH_REGISTRY: LazyLock<Mutex<HashMap<String, BridgeRecord>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

static CONTAINER_NAME_CACHE: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn default_ignored_patterns() -> Vec<String> {
    DEFAULT_IGNORED_DIRS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

fn cache_container_name(container_id: &str, container_name: &str) {
    if container_id.is_empty() || container_name.is_empty() {
        return;
    }
    if let Ok(mut guard) = CONTAINER_NAME_CACHE.lock() {
        if guard.len() > 256 {
            guard.clear();
        }
        guard.insert(container_id.to_string(), container_name.to_string());
    }
}

fn cached_container_name(container_id: &str) -> String {
    CONTAINER_NAME_CACHE
        .lock()
        .ok()
        .and_then(|g| g.get(container_id).cloned())
        .unwrap_or_else(|| container_id.to_string())
}

/// Synchronous snapshot of all active watch bridges.
pub fn list_file_watch_bridges_snapshot() -> Vec<WatchBridgeStatus> {
    let Ok(guard) = WATCH_REGISTRY.lock() else {
        return Vec::new();
    };
    let mut list: Vec<WatchBridgeStatus> = guard
        .values()
        .filter_map(|rec| rec.status.lock().ok().map(|s| s.clone()))
        .collect();
    list.sort_by(|a, b| a.id.cmp(&b.id));
    list
}

/// Synchronously abort and reap all active watch bridges on app shutdown.
pub fn reap_all_watch_bridges() {
    let drained: Vec<BridgeRecord> = match WATCH_REGISTRY.lock() {
        Ok(mut guard) => guard.drain().map(|(_, rec)| rec).collect(),
        Err(_) => return,
    };

    for rec in drained {
        let _ = rec.shutdown_tx.send(true);
        if let Ok(mut st) = rec.status.lock() {
            st.running = false;
        }
        rec.task.abort();
    }
}

async fn run_watch_bridge_loop(
    container_id: String,
    host_root: PathBuf,
    guest_root: String,
    initial_snapshot: DirectorySnapshot,
    status: Arc<Mutex<WatchBridgeStatus>>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut prev = initial_snapshot;

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            _ = tokio::time::sleep(DEFAULT_POLL_INTERVAL) => {}
        }

        if *shutdown_rx.borrow() {
            break;
        }

        let scan_root = host_root.clone();
        let next = match tokio::task::spawn_blocking(move || {
            DirectorySnapshot::scan(&scan_root, MAX_SNAPSHOT_ENTRIES, MAX_SNAPSHOT_DEPTH)
        })
        .await
        {
            Ok(Ok(snap)) => snap,
            _ => continue,
        };

        let mut changed = diff_snapshots(&prev, &next);
        if changed.is_empty() {
            continue;
        }

        // Brief debounce window to coalesce rapid multi-file writes.
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            _ = tokio::time::sleep(DEFAULT_DEBOUNCE_WINDOW) => {}
        }
        if *shutdown_rx.borrow() {
            break;
        }

        let rescan_root = host_root.clone();
        let settled = match tokio::task::spawn_blocking(move || {
            DirectorySnapshot::scan(&rescan_root, MAX_SNAPSHOT_ENTRIES, MAX_SNAPSHOT_DEPTH)
        })
        .await
        {
            Ok(Ok(snap)) => {
                changed = diff_snapshots(&prev, &snap);
                snap
            }
            _ => next,
        };
        prev = settled;

        if changed.is_empty() {
            continue;
        }

        let mut guest_paths = Vec::with_capacity(changed.len());
        for host_changed in &changed {
            if let Ok(mapped) = map_host_to_guest_path(&host_root, &guest_root, host_changed) {
                guest_paths.push(mapped);
            }
        }
        if guest_paths.is_empty() {
            continue;
        }

        let mut synced_this_tick: u64 = 0;
        for chunk in guest_paths.chunks(TOUCH_BATCH_SIZE) {
            if *shutdown_rx.borrow() {
                break;
            }
            let Ok(args) = build_touch_nudge_args(&container_id, chunk) else {
                continue;
            };
            if let Ok(output) = runtime::run(args, runtime::DEFAULT_TIMEOUT).await {
                if output.status.success() {
                    synced_this_tick += chunk.len() as u64;
                }
            }
        }

        if synced_this_tick == 0 {
            continue;
        }
        if let Ok(mut st) = status.lock() {
            st.events_synced = st.events_synced.saturating_add(synced_this_tick);
            st.last_event_at = Some(chrono::Utc::now().to_rfc3339());
        }
    }

    if let Ok(mut st) = status.lock() {
        st.running = false;
    }
}

// ---------------------------------------------------------------------------
// Tauri Commands (also reused by HTTP routes, CLI engine, and MCP server)
// ---------------------------------------------------------------------------

/// Inspect `container_id` and return all Docker/Podman/nerdctl bind mounts.
#[tauri::command]
pub async fn detect_container_bind_mounts(
    container_id: String,
) -> Result<Vec<BindMountInfo>, String> {
    if container_id.starts_with('-') || !crate::validation::is_valid_container_id(&container_id) {
        return Err(format!("Invalid container ID format: {container_id:?}"));
    }

    let output = runtime::run(
        vec![
            "inspect".to_string(),
            "--".to_string(),
            container_id.clone(),
        ],
        runtime::DEFAULT_TIMEOUT,
    )
    .await?;

    if !output.status.success() {
        return Err(format!(
            "docker inspect failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mounts = parse_bind_mounts_from_inspect(&container_id, "", &stdout)?;
    if let Some(first) = mounts.first() {
        cache_container_name(&container_id, &first.container_name);
    }
    Ok(mounts)
}

/// List currently active host-to-guest file watch bridges.
#[tauri::command]
pub async fn list_file_watch_bridges() -> Result<Vec<WatchBridgeStatus>, String> {
    crate::helpers::run_blocking(|| Ok(list_file_watch_bridges_snapshot())).await
}

/// Start a debounced host-to-guest inotify bridge for a validated bind mount.
#[tauri::command]
pub async fn start_file_watch_bridge(
    container_id: String,
    host_path: String,
    guest_path: String,
) -> Result<WatchBridgeStatus, String> {
    let logged_container_id = container_id.clone();
    let logged_host_path = host_path.clone();
    let logged_guest_path = guest_path.clone();

    let result: Result<WatchBridgeStatus, String> = async move {
        let cid = container_id.clone();
        let (canon_host, norm_guest) = crate::helpers::run_blocking(move || {
            validate_watch_mount(&container_id, &host_path, &guest_path)
        })
        .await?;

        let canon_host_str = canon_host.to_string_lossy().to_string();

        // Deduplicate: return existing running bridge for the same mount tuple.
        {
            let guard = WATCH_REGISTRY
                .lock()
                .map_err(|_| "Watch bridge registry lock poisoned".to_string())?;
            for rec in guard.values() {
                if let Ok(st) = rec.status.lock() {
                    if st.running
                        && st.container_id == cid
                        && st.host_path == canon_host_str
                        && st.guest_path == norm_guest
                    {
                        return Ok(st.clone());
                    }
                }
            }
            if guard.len() >= MAX_WATCH_BRIDGES {
                return Err(format!(
                    "Maximum active file watch bridges ({MAX_WATCH_BRIDGES}) reached"
                ));
            }
        }

        let scan_root = canon_host.clone();
        let initial_snapshot = crate::helpers::run_blocking(move || {
            DirectorySnapshot::scan(&scan_root, MAX_SNAPSHOT_ENTRIES, MAX_SNAPSHOT_DEPTH)
        })
        .await?;

        let id = format!("wb-{}", crate::path_util::random_hex_u64());
        let initial_status = WatchBridgeStatus {
            id: id.clone(),
            container_id: cid.clone(),
            container_name: cached_container_name(&cid),
            host_path: canon_host_str,
            guest_path: norm_guest.clone(),
            running: true,
            events_synced: 0,
            last_event_at: None,
            ignored_patterns: default_ignored_patterns(),
        };

        let status_arc = Arc::new(Mutex::new(initial_status.clone()));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let task = tokio::spawn(run_watch_bridge_loop(
            cid,
            canon_host,
            norm_guest,
            initial_snapshot,
            status_arc.clone(),
            shutdown_rx,
        ));

        let mut guard = WATCH_REGISTRY
            .lock()
            .map_err(|_| "Watch bridge registry lock poisoned".to_string())?;
        guard.insert(
            id,
            BridgeRecord {
                status: status_arc,
                shutdown_tx,
                task,
            },
        );

        Ok(initial_status)
    }
    .await;

    activity::record(
        ActivityEntry::new(
            ActivityKind::Lifecycle,
            "start",
            "watch_bridge",
            &logged_container_id,
        )
        .named(&logged_host_path)
        .detail(format!(
            "Start file watch bridge {logged_host_path} -> {logged_guest_path}"
        ))
        .outcome_of(&result),
    );

    result
}

/// Stop a running host-to-guest file watch bridge by ID.
#[tauri::command]
pub async fn stop_file_watch_bridge(bridge_id: String) -> Result<WatchBridgeStatus, String> {
    let trimmed = bridge_id.trim().to_string();
    let result: Result<WatchBridgeStatus, String> = if trimmed.is_empty() {
        Err("Bridge ID must not be empty".to_string())
    } else {
        let removed = {
            let mut guard = WATCH_REGISTRY
                .lock()
                .map_err(|_| "Watch bridge registry lock poisoned".to_string())?;
            guard.remove(&trimmed)
        };

        match removed {
            Some(rec) => {
                let _ = rec.shutdown_tx.send(true);
                rec.task.abort();
                let _ = rec.task.await;
                let mut st = rec
                    .status
                    .lock()
                    .map_err(|_| "Watch bridge status lock poisoned".to_string())?;
                st.running = false;
                Ok(st.clone())
            }
            None => Err(format!("Watch bridge not found: {trimmed}")),
        }
    };

    activity::record(
        ActivityEntry::new(ActivityKind::Lifecycle, "stop", "watch_bridge", &trimmed)
            .detail("Stop host-to-guest file watch bridge")
            .outcome_of(&result),
    );

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "{prefix}-{}-{}",
                std::process::id(),
                crate::path_util::random_hex_u64()
            ));
            std::fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn parse_bind_mounts_filters_non_bind_and_reads_rw_flags() {
        let json = r#"[
          {
            "Id": "abc123def456",
            "Name": "/web-dev",
            "Mounts": [
              {
                "Type": "bind",
                "Source": "/Users/dev/project",
                "Destination": "/app",
                "Mode": "rw",
                "RW": true
              },
              {
                "Type": "bind",
                "Source": "/Users/dev/config.yml",
                "Destination": "/etc/app/config.yml",
                "Mode": "ro",
                "RW": false
              },
              {
                "Type": "volume",
                "Name": "pg_data",
                "Source": "/var/lib/docker/volumes/pg_data/_data",
                "Destination": "/var/lib/postgresql/data",
                "RW": true
              },
              {
                "Type": "tmpfs",
                "Destination": "/tmp"
              }
            ]
          }
        ]"#;

        let mounts = parse_bind_mounts_from_inspect("abc123def456", "", json).expect("parse ok");
        assert_eq!(mounts.len(), 2);
        assert_eq!(mounts[0].container_name, "web-dev");
        assert_eq!(mounts[0].host_path, "/Users/dev/project");
        assert_eq!(mounts[0].guest_path, "/app");
        assert!(mounts[0].rw);
        assert_eq!(mounts[1].host_path, "/Users/dev/config.yml");
        assert!(!mounts[1].rw);
    }

    #[test]
    fn parse_bind_mounts_rejects_malformed_json() {
        assert!(parse_bind_mounts_from_inspect("c1", "web", "{not-json").is_err());
    }

    #[test]
    fn validate_watch_mount_rejects_sensitive_and_broad_root_paths() {
        assert!(validate_watch_mount("web-1", "/", "/app").is_err());
        assert!(validate_watch_mount("web-1", "/Users", "/app").is_err());
        assert!(validate_watch_mount("web-1", "/home", "/app").is_err());
        assert!(validate_watch_mount("web-1", "/etc", "/app").is_err());
        assert!(validate_watch_mount("web-1", "~/.ssh", "/app").is_err());

        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() && Path::new(&home).exists() {
                assert!(
                    validate_watch_mount("web-1", &home, "/app").is_err(),
                    "$HOME root must be rejected"
                );
            }
        }
    }

    #[test]
    fn validate_watch_mount_rejects_invalid_container_id_and_missing_dir() {
        let dir = TempDirGuard::new("cui-watch-valid");
        let host = dir.path().to_string_lossy().to_string();

        assert!(validate_watch_mount("-evil", &host, "/app").is_err());
        assert!(validate_watch_mount("../evil", &host, "/app").is_err());
        assert!(validate_watch_mount("web-1", &host, "/app;id").is_err());
        assert!(validate_watch_mount("web-1", &host, "relative/path").is_err());
        assert!(validate_watch_mount(
            "web-1",
            &dir.path().join("nonexistent").to_string_lossy(),
            "/app"
        )
        .is_err());

        let (canon, guest) = validate_watch_mount("web-1", &host, "/app/").expect("valid mount");
        assert!(canon.is_dir());
        assert_eq!(guest, "/app");
    }

    #[test]
    fn snapshot_scan_skips_ignored_directories_and_respects_bounds() {
        let dir = TempDirGuard::new("cui-watch-ignore");
        let root = dir.path();

        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/index.ts"), "console.log(1);").unwrap();

        for ignored in DEFAULT_IGNORED_DIRS {
            let p = root.join(ignored);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("skip.txt"), "ignored").unwrap();
        }

        let snap = DirectorySnapshot::scan(root, 100, 8).expect("scan ok");
        assert_eq!(snap.entries.len(), 1);
        assert!(snap.entries.contains_key(&root.join("src/index.ts")));
        assert!(!snap.truncated);

        // Enforce max_entries bound.
        std::fs::write(root.join("src/two.ts"), "2").unwrap();
        std::fs::write(root.join("src/three.ts"), "3").unwrap();
        let capped = DirectorySnapshot::scan(root, 2, 8).expect("capped scan ok");
        assert_eq!(capped.entries.len(), 2);
        assert!(capped.truncated);
    }

    #[test]
    fn snapshot_scan_respects_max_depth() {
        let dir = TempDirGuard::new("cui-watch-depth");
        let root = dir.path();
        std::fs::write(root.join("top.txt"), "top").unwrap();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/mid.txt"), "mid").unwrap();
        std::fs::write(root.join("a/b/deep.txt"), "deep").unwrap();

        let d1 = DirectorySnapshot::scan(root, 100, 1).expect("depth 1");
        assert_eq!(d1.entries.len(), 1);
        assert!(d1.entries.contains_key(&root.join("top.txt")));

        let d2 = DirectorySnapshot::scan(root, 100, 2).expect("depth 2");
        assert_eq!(d2.entries.len(), 2);
        assert!(d2.entries.contains_key(&root.join("a/mid.txt")));
        assert!(!d2.entries.contains_key(&root.join("a/b/deep.txt")));
    }

    #[test]
    fn diff_snapshots_detects_create_modify_and_delete() {
        let dir = TempDirGuard::new("cui-watch-diff");
        let root = dir.path();
        let stay = root.join("stay.txt");
        let modify = root.join("modify.txt");
        let remove = root.join("remove.txt");
        let create = root.join("create.txt");

        std::fs::write(&stay, "same").unwrap();
        std::fs::write(&modify, "v1").unwrap();
        std::fs::write(&remove, "bye").unwrap();

        let s1 = DirectorySnapshot::scan(root, 100, 8).expect("s1");

        std::fs::write(&modify, "version-2-longer").unwrap();
        std::fs::remove_file(&remove).unwrap();
        std::fs::write(&create, "hello").unwrap();

        let s2 = DirectorySnapshot::scan(root, 100, 8).expect("s2");
        let diff = diff_snapshots(&s1, &s2);

        assert_eq!(diff.len(), 3);
        assert!(diff.contains(&create));
        assert!(diff.contains(&modify));
        assert!(diff.contains(&remove));
        assert!(!diff.contains(&stay));
    }

    #[test]
    fn map_host_to_guest_maps_nested_paths_and_rejects_traversal() {
        let dir = TempDirGuard::new("cui-watch-map");
        let host_root = dir.path();
        std::fs::create_dir_all(host_root.join("src")).unwrap();
        let changed = host_root.join("src/main.ts");
        std::fs::write(&changed, "export {};").unwrap();

        let mapped = map_host_to_guest_path(host_root, "/workspace", &changed).expect("mapped");
        assert_eq!(mapped, "/workspace/src/main.ts");

        // Deleted files (no longer on disk) still map cleanly inside host_root.
        let deleted = host_root.join("src/deleted.ts");
        let mapped_del = map_host_to_guest_path(host_root, "/workspace/", &deleted).expect("del");
        assert_eq!(mapped_del, "/workspace/src/deleted.ts");

        // Reject traversal and out-of-root escapes.
        assert!(
            map_host_to_guest_path(host_root, "/workspace", &host_root.join("../escape.txt"))
                .is_err()
        );
        assert!(
            map_host_to_guest_path(host_root, "/workspace", Path::new("../../etc/passwd")).is_err()
        );
        assert!(map_host_to_guest_path(host_root, "/workspace", Path::new("/etc/passwd")).is_err());
    }

    #[test]
    fn build_touch_nudge_args_uses_safe_argv_boundaries() {
        let args = build_touch_nudge_args(
            "web-app-1",
            &[
                "/app/src/index.ts".to_string(),
                "/app/package.json".to_string(),
            ],
        )
        .expect("valid touch args");
        assert_eq!(
            args,
            vec![
                "exec",
                "--",
                "web-app-1",
                "touch",
                "-c",
                "-h",
                "--",
                "/app/src/index.ts",
                "/app/package.json",
            ]
        );

        assert!(build_touch_nudge_args("-flag", &["/app/a".to_string()]).is_err());
        assert!(build_touch_nudge_args("web-app-1", &["/app/a;rm".to_string()]).is_err());
        assert!(build_touch_nudge_args("web-app-1", &[]).is_err());
    }

    #[tokio::test]
    async fn start_list_stop_and_reap_bridge_lifecycle() {
        let dir = TempDirGuard::new("cui-watch-life");
        let host = dir.path().to_string_lossy().to_string();

        let started = start_file_watch_bridge(
            "test-container-bridge-1".to_string(),
            host.clone(),
            "/app".to_string(),
        )
        .await
        .expect("start bridge");
        assert!(started.running);
        assert_eq!(started.guest_path, "/app");
        assert_eq!(started.events_synced, 0);

        // Idempotent start for the same tuple returns the same bridge ID.
        let again = start_file_watch_bridge(
            "test-container-bridge-1".to_string(),
            host,
            "/app".to_string(),
        )
        .await
        .expect("idempotent start");
        assert_eq!(again.id, started.id);

        let listed = list_file_watch_bridges().await.expect("list");
        assert!(listed.iter().any(|b| b.id == started.id && b.running));

        let stopped = stop_file_watch_bridge(started.id.clone())
            .await
            .expect("stop");
        assert!(!stopped.running);
        assert!(stop_file_watch_bridge(started.id).await.is_err());

        let reaped_bridge = start_file_watch_bridge(
            "test-container-bridge-reap".to_string(),
            dir.path().to_string_lossy().to_string(),
            "/workspace".to_string(),
        )
        .await
        .expect("start second bridge");
        reap_all_watch_bridges();
        let after_reap = list_file_watch_bridges().await.expect("list after reap");
        assert!(!after_reap.iter().any(|b| b.id == reaped_bridge.id));
    }
}
