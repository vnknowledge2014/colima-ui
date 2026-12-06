//! 1-Click Migration Wizard backend: read-only detection, inspection, and
//! zero-temp-file streaming migration from external container engines
//! (Docker Desktop, OrbStack, Podman, Rancher Desktop) into Colima.
//!
//! ## Safety invariants
//! - Source sockets are NEVER mutated, unlinked, or written to.
//! - Images stream directly over an OS pipe (`docker -H unix://<src> save -- <img >`
//!   -> `docker -H unix://<colima> load`) without writing multi-GB TARs to `/tmp`.
//! - Volumes mount read-only on source (`-v <vol>:/src:ro`) and preserve exact
//!   `uid`/`gid` ownership and file permissions via `tar --numeric-owner`.
//! - Every image ref, volume name, profile name, and socket path is strictly
//!   validated before entering any command argv.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::commands::activity;

/// Timeout for Unix domain socket REST API inspection calls.
const SOCKET_HTTP_TIMEOUT: Duration = Duration::from_secs(4);
/// Cap HTTP response bodies from local engine sockets (16 MiB).
const MAX_SOCKET_HTTP_BYTES: usize = 16 * 1024 * 1024;
/// Per-item streaming migration timeout (10 minutes for large images/volumes).
const MIGRATION_ITEM_TIMEOUT: Duration = Duration::from_secs(600);
/// Lightweight utility container image used to stream tar archives across volumes.
const VOLUME_HELPER_IMAGE: &str = "alpine:latest";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalEngineKind {
    #[serde(alias = "docker-desktop", alias = "DockerDesktop")]
    DockerDesktop,
    #[serde(alias = "orbstack", alias = "OrbStack")]
    OrbStack,
    #[serde(alias = "Podman")]
    Podman,
    #[serde(alias = "rancher-desktop", alias = "RancherDesktop")]
    RancherDesktop,
}

impl ExternalEngineKind {
    /// Stable snake_case identifier.
    pub fn id(&self) -> &'static str {
        match self {
            Self::DockerDesktop => "docker_desktop",
            Self::OrbStack => "orb_stack",
            Self::Podman => "podman",
            Self::RancherDesktop => "rancher_desktop",
        }
    }

    /// Human-readable display name.
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::DockerDesktop => "Docker Desktop",
            Self::OrbStack => "OrbStack",
            Self::Podman => "Podman",
            Self::RancherDesktop => "Rancher Desktop",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DetectedEngine {
    pub kind: ExternalEngineKind,
    pub name: String,
    pub socket_path: String,
    pub available: bool,
    pub image_count: usize,
    pub volume_count: usize,
    pub container_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MigrationImage {
    pub id: String,
    pub repository: String,
    pub tag: String,
    pub reference: String,
    pub size: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MigrationVolume {
    pub name: String,
    pub driver: String,
    pub mountpoint: String,
    pub scope: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MigrationInventory {
    pub engine: DetectedEngine,
    pub images: Vec<MigrationImage>,
    pub volumes: Vec<MigrationVolume>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MigrationPlan {
    pub source_engine: ExternalEngineKind,
    pub target_profile: String,
    pub selected_images: Vec<String>,
    pub selected_volumes: Vec<String>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MigrationReport {
    pub migrated_images: Vec<String>,
    pub migrated_volumes: Vec<String>,
    pub skipped: Vec<String>,
    pub errors: Vec<String>,
    pub dry_run: bool,
    #[serde(default)]
    pub planned_steps: Vec<String>,
}

fn current_home_dir() -> PathBuf {
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
}

/// Returns `true` if `sock` points into Colima's own socket directories
/// (`~/.colima/...`, `~/.config/colima/...`, or `colima_home()`), preventing
/// `/var/run/docker.sock` symlinks managed by Colima from masquerading as an
/// external Docker Desktop engine.
pub(crate) fn is_colima_socket(sock: &Path, home: &Path) -> bool {
    let mut candidates = vec![sock.to_path_buf()];
    if let Ok(target) = std::fs::read_link(sock) {
        let resolved = match sock.parent() {
            Some(p) if target.is_relative() => p.join(&target),
            _ => target,
        };
        candidates.push(resolved);
    }
    if let Ok(canon) = std::fs::canonicalize(sock) {
        candidates.push(canon);
    }

    let colima_roots = [
        home.join(".colima"),
        home.join(".config").join("colima"),
        crate::instance_reader::colima_home(),
    ];

    for cand in &candidates {
        for root in &colima_roots {
            if cand.starts_with(root)
                || std::fs::canonicalize(root).is_ok_and(|canon_root| cand.starts_with(&canon_root))
            {
                return true;
            }
        }
        let s = cand.to_string_lossy().to_ascii_lowercase();
        if s.contains("/.colima/") || s.contains("/.config/colima/") {
            return true;
        }
    }

    false
}

/// Pure path discovery for standard macOS & Linux container engine sockets.
///
/// Checks Docker Desktop, OrbStack, Rancher Desktop, Podman machine sockets,
/// and `/var/run/docker.sock` (only when it does not point at Colima's own
/// socket). Never creates or modifies any socket on disk.
pub fn candidate_engine_sockets(home: &Path) -> Vec<(ExternalEngineKind, PathBuf)> {
    candidate_engine_sockets_with_system(home, Some(Path::new("/var/run/docker.sock")))
}

pub(crate) fn candidate_engine_sockets_with_system(
    home: &Path,
    system_docker_sock: Option<&Path>,
) -> Vec<(ExternalEngineKind, PathBuf)> {
    let mut out = vec![
        (
            ExternalEngineKind::DockerDesktop,
            home.join(".docker").join("run").join("docker.sock"),
        ),
        (
            ExternalEngineKind::DockerDesktop,
            home.join(".docker").join("desktop").join("docker.sock"),
        ),
        (
            ExternalEngineKind::OrbStack,
            home.join(".orbstack").join("run").join("docker.sock"),
        ),
        (
            ExternalEngineKind::RancherDesktop,
            home.join(".rd").join("docker.sock"),
        ),
        (
            ExternalEngineKind::Podman,
            home.join(".local")
                .join("share")
                .join("containers")
                .join("podman")
                .join("machine")
                .join("podman.sock"),
        ),
        (
            ExternalEngineKind::Podman,
            home.join(".local")
                .join("share")
                .join("containers")
                .join("podman")
                .join("machine")
                .join("applehv")
                .join("podman.sock"),
        ),
        (
            ExternalEngineKind::Podman,
            home.join(".local")
                .join("share")
                .join("containers")
                .join("podman")
                .join("machine")
                .join("qemu")
                .join("podman.sock"),
        ),
    ];

    if let Some(sys_sock) = system_docker_sock {
        if !is_colima_socket(sys_sock, home) {
            out.push((ExternalEngineKind::DockerDesktop, sys_sock.to_path_buf()));
        }
    }

    out
}

/// Validate a Docker/OCI image reference for migration argv construction.
pub fn validate_migration_image_ref(image: &str) -> Result<String, String> {
    let trimmed = image.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || crate::validation::contains_shell_injection(trimmed)
        || !crate::validation::is_valid_image_ref(trimmed)
    {
        return Err(format!("Invalid image reference: {:?}", image));
    }
    Ok(trimmed.to_string())
}

/// Validate a Docker volume name strictly (`[A-Za-z0-9_.-]+`, alphanumeric start, non-flag).
pub fn validate_migration_volume_name(volume: &str) -> Result<String, String> {
    let trimmed = volume.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || crate::validation::contains_shell_injection(trimmed)
        || !crate::validation::is_valid_resource_name(trimmed)
    {
        return Err(format!("Invalid volume name: {:?}", volume));
    }
    Ok(trimmed.to_string())
}

fn validate_socket_arg_path(sock: &Path) -> Result<String, String> {
    let raw = sock.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.chars().any(|c| c.is_control())
        || trimmed.contains("..")
        || crate::validation::contains_shell_injection(trimmed)
    {
        return Err(format!("Invalid socket path: {:?}", raw));
    }
    Ok(trimmed.to_string())
}

/// Validate a user-supplied source socket path before inspection.
fn validate_source_socket(raw: &str, home: &Path) -> Result<PathBuf, String> {
    let stripped = raw.trim().strip_prefix("unix://").unwrap_or(raw.trim());
    if stripped.is_empty()
        || stripped.starts_with('-')
        || stripped.chars().any(|c| c.is_control())
        || stripped.contains("..")
        || crate::validation::contains_shell_injection(stripped)
    {
        return Err(format!("Invalid source socket path: {:?}", raw));
    }
    let path = PathBuf::from(stripped);
    if !path.is_absolute() {
        return Err(format!("Source socket path must be absolute: {:?}", raw));
    }
    if is_colima_socket(&path, home) {
        return Err("Refusing to migrate from Colima's own socket".to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        let meta = std::fs::metadata(&path)
            .map_err(|e| format!("Source socket unavailable ({}): {}", path.display(), e))?;
        if !meta.file_type().is_socket() {
            return Err(format!("Path is not a Unix domain socket: {}", path.display()));
        }
    }
    Ok(path)
}

/// Build argv for `docker -H unix://<src> save -- <image>`.
pub fn build_image_save_args(src_socket: &Path, image: &str) -> Result<Vec<String>, String> {
    let sock_str = validate_socket_arg_path(src_socket)?;
    let valid_image = validate_migration_image_ref(image)?;
    Ok(vec![
        "-H".to_string(),
        format!("unix://{sock_str}"),
        "save".to_string(),
        "--".to_string(),
        valid_image,
    ])
}

/// Build argv for `docker -H unix://<dst> load`.
pub fn build_image_load_args(dst_socket: &Path) -> Result<Vec<String>, String> {
    let sock_str = validate_socket_arg_path(dst_socket)?;
    Ok(vec![
        "-H".to_string(),
        format!("unix://{sock_str}"),
        "load".to_string(),
    ])
}

/// Build argv for `docker -H unix://<dst> volume create -- <volume>`.
pub fn build_volume_create_args(dst_socket: &Path, volume: &str) -> Result<Vec<String>, String> {
    let sock_str = validate_socket_arg_path(dst_socket)?;
    let valid_vol = validate_migration_volume_name(volume)?;
    Ok(vec![
        "-H".to_string(),
        format!("unix://{sock_str}"),
        "volume".to_string(),
        "create".to_string(),
        "--".to_string(),
        valid_vol,
    ])
}

/// Build argv for read-only source volume tar export preserving `uid`/`gid`:
/// `docker -H unix://<src> run --rm --network=none -v <vol>:/src:ro alpine:latest tar -cpf - --numeric-owner -C /src .`
pub fn build_volume_export_args(src_socket: &Path, volume: &str) -> Result<Vec<String>, String> {
    let sock_str = validate_socket_arg_path(src_socket)?;
    let valid_vol = validate_migration_volume_name(volume)?;
    Ok(vec![
        "-H".to_string(),
        format!("unix://{sock_str}"),
        "run".to_string(),
        "--rm".to_string(),
        "--network=none".to_string(),
        "-v".to_string(),
        format!("{valid_vol}:/src:ro"),
        VOLUME_HELPER_IMAGE.to_string(),
        "tar".to_string(),
        "-cpf".to_string(),
        "-".to_string(),
        "--numeric-owner".to_string(),
        "-C".to_string(),
        "/src".to_string(),
        ".".to_string(),
    ])
}

/// Build argv for target Colima volume tar import preserving `uid`/`gid`:
/// `docker -H unix://<dst> run --rm -i --network=none -v <vol>:/dst alpine:latest tar -xpf - --numeric-owner -C /dst`
pub fn build_volume_import_args(dst_socket: &Path, volume: &str) -> Result<Vec<String>, String> {
    let sock_str = validate_socket_arg_path(dst_socket)?;
    let valid_vol = validate_migration_volume_name(volume)?;
    Ok(vec![
        "-H".to_string(),
        format!("unix://{sock_str}"),
        "run".to_string(),
        "--rm".to_string(),
        "-i".to_string(),
        "--network=none".to_string(),
        "-v".to_string(),
        format!("{valid_vol}:/dst"),
        VOLUME_HELPER_IMAGE.to_string(),
        "tar".to_string(),
        "-xpf".to_string(),
        "-".to_string(),
        "--numeric-owner".to_string(),
        "-C".to_string(),
        "/dst".to_string(),
    ])
}

// ===== Unix Domain Socket HTTP Client (Read-Only Engine Inspection) =====

fn decode_chunked_body(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;

    loop {
        let Some(rel_end) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            return Err("Malformed chunked HTTP response from engine socket".to_string());
        };
        let line_bytes = &raw[pos..pos + rel_end];
        let line = std::str::from_utf8(line_bytes)
            .map_err(|_| "Non-UTF8 chunk header".to_string())?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let chunk_len = usize::from_str_radix(line, 16)
            .map_err(|_| format!("Invalid chunk length: {:?}", line))?;
        pos += rel_end + 2;

        if chunk_len == 0 {
            break;
        }
        if pos + chunk_len > raw.len() {
            return Err("Truncated chunk body from engine socket".to_string());
        }
        out.extend_from_slice(&raw[pos..pos + chunk_len]);
        pos += chunk_len;
        if raw.get(pos..pos + 2) != Some(b"\r\n") {
            return Err("Missing CRLF after chunk payload".to_string());
        }
        pos += 2;
    }

    Ok(out)
}

#[cfg(unix)]
fn unix_http_get(sock: &Path, path: &str, timeout: Duration) -> Result<String, String> {
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(sock)
        .map_err(|e| format!("Failed to connect to {}: {}", sock.display(), e))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = format!(
        "GET {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nAccept: application/json\r\n\r\n",
        path
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("Failed to query {}: {}", path, e))?;

    let mut buf = Vec::new();
    let mut limited = stream.take((MAX_SOCKET_HTTP_BYTES + 1) as u64);
    limited
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed reading {} from {}: {}", path, sock.display(), e))?;
    if buf.len() > MAX_SOCKET_HTTP_BYTES {
        return Err(format!("Response from {} exceeded size limit", path));
    }

    let Some(hdr_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err(format!("Invalid HTTP response from {}", sock.display()));
    };
    let header_str = String::from_utf8_lossy(&buf[..hdr_end]);
    let status_line = header_str.lines().next().unwrap_or("");
    let status_code = status_line.split_whitespace().nth(1).unwrap_or("");
    if !status_code.starts_with("20") {
        return Err(format!(
            "Engine socket {} returned HTTP {} on {}",
            sock.display(),
            status_line,
            path
        ));
    }

    let is_chunked = header_str.lines().any(|line| {
        line.split_once(':')
            .is_some_and(|(k, v)| {
                k.trim().eq_ignore_ascii_case("transfer-encoding")
                    && v.to_ascii_lowercase().contains("chunked")
            })
    });

    let raw_body = &buf[hdr_end + 4..];
    let body_bytes = if is_chunked {
        decode_chunked_body(raw_body)?
    } else {
        raw_body.to_vec()
    };

    String::from_utf8(body_bytes)
        .map_err(|e| format!("Invalid UTF-8 body from {}: {}", path, e))
}

#[cfg(not(unix))]
fn unix_http_get(_sock: &Path, _path: &str, _timeout: Duration) -> Result<String, String> {
    Err("Unix domain sockets are not supported on this platform".to_string())
}

#[derive(Debug, Deserialize)]
struct ApiImage {
    #[serde(rename = "Id", default)]
    id: String,
    #[serde(rename = "RepoTags", default)]
    repo_tags: Option<Vec<String>>,
    #[serde(rename = "RepoDigests", default)]
    repo_digests: Option<Vec<String>>,
    #[serde(rename = "Size", default)]
    size: i64,
    #[serde(rename = "Created", default)]
    created: i64,
}

#[derive(Debug, Deserialize)]
struct ApiVolumeList {
    #[serde(rename = "Volumes", default)]
    volumes: Option<Vec<ApiVolume>>,
}

#[derive(Debug, Deserialize)]
struct ApiVolume {
    #[serde(rename = "Name", default)]
    name: String,
    #[serde(rename = "Driver", default)]
    driver: String,
    #[serde(rename = "Mountpoint", default)]
    mountpoint: String,
    #[serde(rename = "Scope", default)]
    scope: String,
}

fn format_bytes_human(bytes: i64) -> String {
    if bytes <= 0 {
        return "0 B".to_string();
    }
    let b = bytes as f64;
    const GB: f64 = 1_000_000_000.0;
    const MB: f64 = 1_000_000.0;
    const KB: f64 = 1_000.0;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

fn format_unix_ts(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    chrono::DateTime::from_timestamp(ts, 0)
        .map_or_else(String::new, |dt| dt.to_rfc3339())
}

fn split_repo_tag(reference: &str) -> (String, String) {
    match reference.rsplit_once('/') {
        Some((prefix, leaf)) => match leaf.split_once(':') {
            Some((r, t)) => (format!("{prefix}/{r}"), t.to_string()),
            None => (reference.to_string(), "latest".to_string()),
        },
        None => match reference.split_once(':') {
            Some((r, t)) => (r.to_string(), t.to_string()),
            None => (reference.to_string(), "latest".to_string()),
        },
    }
}

fn query_images_from_socket(sock: &Path) -> Result<Vec<MigrationImage>, String> {
    let body = unix_http_get(sock, "/images/json", SOCKET_HTTP_TIMEOUT)?;
    let raw: Vec<ApiImage> = serde_json::from_str(&body)
        .map_err(|e| format!("Failed to parse images JSON: {}", e))?;

    let mut out = Vec::new();
    for item in raw {
        let size = format_bytes_human(item.size);
        let created_at = format_unix_ts(item.created);
        let tags: Vec<String> = item
            .repo_tags
            .unwrap_or_default()
            .into_iter()
            .filter(|t| !t.is_empty() && t != "<none>:<none>")
            .collect();

        if !tags.is_empty() {
            for reference in tags {
                let (repository, tag) = split_repo_tag(&reference);
                out.push(MigrationImage {
                    id: item.id.clone(),
                    repository,
                    tag,
                    reference,
                    size: size.clone(),
                    created_at: created_at.clone(),
                });
            }
        } else if let Some(digest) = item
            .repo_digests
            .unwrap_or_default()
            .into_iter()
            .find(|d| !d.is_empty() && !d.contains("<none>"))
        {
            let repo = digest.split('@').next().unwrap_or(&digest).to_string();
            out.push(MigrationImage {
                id: item.id,
                repository: repo,
                tag: "<digest>".to_string(),
                reference: digest,
                size,
                created_at,
            });
        }
    }
    Ok(out)
}

fn query_volumes_from_socket(sock: &Path) -> Result<Vec<MigrationVolume>, String> {
    let body = unix_http_get(sock, "/volumes", SOCKET_HTTP_TIMEOUT)?;
    let parsed: ApiVolumeList = serde_json::from_str(&body)
        .map_err(|e| format!("Failed to parse volumes JSON: {}", e))?;

    Ok(parsed
        .volumes
        .unwrap_or_default()
        .into_iter()
        .filter(|v| !v.name.is_empty())
        .map(|v| MigrationVolume {
            name: v.name,
            driver: v.driver,
            mountpoint: v.mountpoint,
            scope: v.scope,
        })
        .collect())
}

fn query_container_count_from_socket(sock: &Path) -> usize {
    let Ok(body) = unix_http_get(sock, "/containers/json?all=true", SOCKET_HTTP_TIMEOUT) else {
        return 0;
    };
    serde_json::from_str::<Vec<serde_json::Value>>(&body).map_or(0, |v| v.len())
}

fn inspect_socket_summary(kind: ExternalEngineKind, sock: &Path) -> DetectedEngine {
    let available = crate::path_util::probe_docker_socket(sock, Duration::from_millis(400));
    let (image_count, volume_count, container_count) = if available {
        let imgs = query_images_from_socket(sock).map_or(0, |v| v.len());
        let vols = query_volumes_from_socket(sock).map_or(0, |v| v.len());
        let ctrs = query_container_count_from_socket(sock);
        (imgs, vols, ctrs)
    } else {
        (0, 0, 0)
    };

    DetectedEngine {
        kind,
        name: kind.display_name().to_string(),
        socket_path: sock.display().to_string(),
        available,
        image_count,
        volume_count,
        container_count,
    }
}

/// Detect installed/running external engines inside `home` (and optional system socket).
pub(crate) fn detect_external_engines_in(
    home: &Path,
    system_docker_sock: Option<&Path>,
) -> Vec<DetectedEngine> {
    let candidates = candidate_engine_sockets_with_system(home, system_docker_sock);
    let mut by_kind: Vec<DetectedEngine> = Vec::new();
    let mut seen_canon: HashSet<PathBuf> = HashSet::new();

    for (kind, sock) in candidates {
        if !sock.exists() {
            continue;
        }
        let canon = std::fs::canonicalize(&sock).unwrap_or_else(|_| sock.clone());
        if !seen_canon.insert(canon) {
            continue;
        }
        let summary = inspect_socket_summary(kind, &sock);
        if let Some(existing) = by_kind.iter_mut().find(|e| e.kind == kind) {
            // Prefer an available live socket over a dormant socket for the same engine kind.
            if !existing.available && summary.available {
                *existing = summary;
            }
        } else {
            by_kind.push(summary);
        }
    }

    by_kind
}

fn kind_for_socket(sock: &Path, home: &Path) -> ExternalEngineKind {
    let candidates = candidate_engine_sockets(home);
    let target_canon = std::fs::canonicalize(sock).unwrap_or_else(|_| sock.to_path_buf());
    for (kind, cand) in candidates {
        let cand_canon = std::fs::canonicalize(&cand).unwrap_or(cand);
        if cand_canon == target_canon {
            return kind;
        }
    }
    let s = sock.to_string_lossy().to_ascii_lowercase();
    if s.contains("orbstack") {
        ExternalEngineKind::OrbStack
    } else if s.contains("podman") {
        ExternalEngineKind::Podman
    } else if s.contains(".rd") {
        ExternalEngineKind::RancherDesktop
    } else {
        ExternalEngineKind::DockerDesktop
    }
}

pub(crate) fn inspect_source_at(sock: &Path, home: &Path) -> Result<MigrationInventory, String> {
    let kind = kind_for_socket(sock, home);
    let available = crate::path_util::probe_docker_socket(sock, Duration::from_millis(400));
    if !available {
        return Err(format!(
            "{} socket at {} is not responding",
            kind.display_name(),
            sock.display()
        ));
    }

    let images = query_images_from_socket(sock)?;
    let volumes = query_volumes_from_socket(sock)?;
    let container_count = query_container_count_from_socket(sock);

    Ok(MigrationInventory {
        engine: DetectedEngine {
            kind,
            name: kind.display_name().to_string(),
            socket_path: sock.display().to_string(),
            available: true,
            image_count: images.len(),
            volume_count: volumes.len(),
            container_count,
        },
        images,
        volumes,
    })
}

/// Resolve the Colima target profile's Docker socket path.
fn resolve_target_colima_socket(target_profile: &str) -> Result<PathBuf, String> {
    crate::validation::ensure_valid_profile(target_profile)?;
    let profile = if target_profile.trim().is_empty() {
        "default"
    } else {
        target_profile.trim()
    };

    let colima_home = crate::instance_reader::colima_home();
    let profile_sock = colima_home.join(profile).join("docker.sock");
    if profile_sock.exists() {
        return Ok(profile_sock);
    }
    if profile == "default" {
        let root_sock = colima_home.join("docker.sock");
        if root_sock.exists() {
            return Ok(root_sock);
        }
    }
    Ok(profile_sock)
}

/// Pure dry-run / pre-flight plan validation & preview builder.
pub fn build_dry_run_report(
    plan: &MigrationPlan,
    src_socket: &Path,
    dst_socket: &Path,
) -> Result<MigrationReport, String> {
    crate::validation::ensure_valid_profile(&plan.target_profile)?;

    let mut seen_images: HashSet<String> = HashSet::new();
    let mut migrated_images = Vec::new();
    let mut skipped = Vec::new();
    let mut planned_steps = Vec::new();

    for raw_img in &plan.selected_images {
        let valid_img = validate_migration_image_ref(raw_img)?;
        if !seen_images.insert(valid_img.clone()) {
            skipped.push(format!("image:{} (duplicate)", valid_img));
            continue;
        }
        let save_args = build_image_save_args(src_socket, &valid_img)?;
        let load_args = build_image_load_args(dst_socket)?;
        planned_steps.push(format!(
            "docker {} | docker {}",
            save_args.join(" "),
            load_args.join(" ")
        ));
        migrated_images.push(valid_img);
    }

    let mut seen_volumes: HashSet<String> = HashSet::new();
    let mut migrated_volumes = Vec::new();

    for raw_vol in &plan.selected_volumes {
        let valid_vol = validate_migration_volume_name(raw_vol)?;
        if !seen_volumes.insert(valid_vol.clone()) {
            skipped.push(format!("volume:{} (duplicate)", valid_vol));
            continue;
        }
        let create_args = build_volume_create_args(dst_socket, &valid_vol)?;
        let export_args = build_volume_export_args(src_socket, &valid_vol)?;
        let import_args = build_volume_import_args(dst_socket, &valid_vol)?;
        planned_steps.push(format!(
            "docker {} && docker {} | docker {}",
            create_args.join(" "),
            export_args.join(" "),
            import_args.join(" ")
        ));
        migrated_volumes.push(valid_vol);
    }

    Ok(MigrationReport {
        migrated_images,
        migrated_volumes,
        skipped,
        errors: Vec::new(),
        dry_run: true,
        planned_steps,
    })
}

fn new_docker_command(args: &[String]) -> Command {
    let docker_bin = crate::path_util::resolve_binary("docker");
    let mut cmd = Command::new(docker_bin);
    crate::path_util::apply_path_to_cmd(&mut cmd);
    cmd.env_remove("DOCKER_HOST");
    cmd.args(args);
    cmd
}

fn run_docker_single(args: &[String], timeout: Duration) -> Result<(), String> {
    let mut child = new_docker_command(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn docker: {}", e))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stderr_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Docker command timed out".to_string());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Failed waiting for docker: {}", e));
            }
        }
    };

    let _ = stdout_handle.join();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();

    if status.success() {
        Ok(())
    } else {
        let msg = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
        Err(crate::redact::redact(&msg))
    }
}

/// Pipe `docker <src_args>` stdout directly into `docker <dst_args>` stdin
/// without writing any temporary archive files to disk.
fn run_piped_docker_commands(
    src_args: &[String],
    dst_args: &[String],
    timeout: Duration,
) -> Result<(), String> {
    let mut src_child = new_docker_command(src_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn source docker process: {}", e))?;

    let src_stdout = src_child
        .stdout
        .take()
        .ok_or_else(|| "Failed to attach stdout pipe from source docker process".to_string())?;
    let src_stderr_pipe = src_child.stderr.take();

    let mut dst_child = match new_docker_command(dst_args)
        .stdin(Stdio::from(src_stdout))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = src_child.kill();
            let _ = src_child.wait();
            return Err(format!("Failed to spawn target docker process: {}", e));
        }
    };

    let dst_stdout_pipe = dst_child.stdout.take();
    let dst_stderr_pipe = dst_child.stderr.take();

    let src_err_h = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = src_stderr_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let dst_out_h = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = dst_stdout_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let dst_err_h = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = dst_stderr_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let mut src_status = None;
    let mut dst_status = None;

    while src_status.is_none() || dst_status.is_none() {
        if src_status.is_none() {
            match src_child.try_wait() {
                Ok(Some(st)) => src_status = Some(st),
                Ok(None) => {}
                Err(e) => {
                    let _ = src_child.kill();
                    let _ = dst_child.kill();
                    let _ = src_child.wait();
                    let _ = dst_child.wait();
                    return Err(format!("Failed polling source docker process: {}", e));
                }
            }
        }
        if dst_status.is_none() {
            match dst_child.try_wait() {
                Ok(Some(st)) => dst_status = Some(st),
                Ok(None) => {}
                Err(e) => {
                    let _ = src_child.kill();
                    let _ = dst_child.kill();
                    let _ = src_child.wait();
                    let _ = dst_child.wait();
                    return Err(format!("Failed polling target docker process: {}", e));
                }
            }
        }
        if Instant::now() >= deadline {
            let _ = src_child.kill();
            let _ = dst_child.kill();
            let _ = src_child.wait();
            let _ = dst_child.wait();
            return Err("Streaming migration timed out".to_string());
        }
        if src_status.is_none() || dst_status.is_none() {
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    let src_err_bytes = src_err_h.join().unwrap_or_default();
    let _ = dst_out_h.join();
    let dst_err_bytes = dst_err_h.join().unwrap_or_default();

    let src_ok = src_status.is_some_and(|s| s.success());
    let dst_ok = dst_status.is_some_and(|s| s.success());

    if src_ok && dst_ok {
        return Ok(());
    }

    let mut errs = Vec::new();
    if !src_ok {
        let msg = String::from_utf8_lossy(&src_err_bytes).trim().to_string();
        errs.push(if msg.is_empty() {
            "source command exited non-zero".to_string()
        } else {
            msg
        });
    }
    if !dst_ok {
        let msg = String::from_utf8_lossy(&dst_err_bytes).trim().to_string();
        errs.push(if msg.is_empty() {
            "target command exited non-zero".to_string()
        } else {
            msg
        });
    }

    Err(crate::redact::redact(&errs.join("; ")))
}

fn find_source_socket_for_engine(
    kind: ExternalEngineKind,
    home: &Path,
) -> Result<PathBuf, String> {
    let detected = detect_external_engines_in(home, Some(Path::new("/var/run/docker.sock")));
    let found = detected
        .into_iter()
        .find(|e| e.kind == kind)
        .ok_or_else(|| format!("{} socket was not found on this machine", kind.display_name()))?;
    Ok(PathBuf::from(found.socket_path))
}

fn execute_migration_blocking(plan: &MigrationPlan) -> Result<MigrationReport, String> {
    let home = current_home_dir();
    let src_socket = find_source_socket_for_engine(plan.source_engine, &home)?;
    let dst_socket = resolve_target_colima_socket(&plan.target_profile)?;

    // Pre-flight validation + plan construction (validates all images, volumes, and profile).
    let preview = build_dry_run_report(plan, &src_socket, &dst_socket)?;
    if plan.dry_run {
        return Ok(preview);
    }

    if !crate::path_util::probe_docker_socket(&src_socket, Duration::from_millis(500)) {
        return Err(format!(
            "{} daemon is not running at {}",
            plan.source_engine.display_name(),
            src_socket.display()
        ));
    }
    if !crate::path_util::probe_docker_socket(&dst_socket, Duration::from_millis(500)) {
        return Err(format!(
            "Target Colima profile '{}' daemon is not running at {}",
            if plan.target_profile.trim().is_empty() {
                "default"
            } else {
                plan.target_profile.trim()
            },
            dst_socket.display()
        ));
    }

    let mut migrated_images = Vec::new();
    let mut migrated_volumes = Vec::new();
    let mut errors = Vec::new();

    for img in &preview.migrated_images {
        let save_args = build_image_save_args(&src_socket, img)?;
        let load_args = build_image_load_args(&dst_socket)?;
        match run_piped_docker_commands(&save_args, &load_args, MIGRATION_ITEM_TIMEOUT) {
            Ok(()) => migrated_images.push(img.clone()),
            Err(e) => errors.push(format!("image '{}': {}", img, e)),
        }
    }

    for vol in &preview.migrated_volumes {
        let create_args = build_volume_create_args(&dst_socket, vol)?;
        if let Err(e) = run_docker_single(&create_args, Duration::from_secs(30)) {
            errors.push(format!("volume '{}' create: {}", vol, e));
            continue;
        }
        let export_args = build_volume_export_args(&src_socket, vol)?;
        let import_args = build_volume_import_args(&dst_socket, vol)?;
        match run_piped_docker_commands(&export_args, &import_args, MIGRATION_ITEM_TIMEOUT) {
            Ok(()) => migrated_volumes.push(vol.clone()),
            Err(e) => errors.push(format!("volume '{}': {}", vol, e)),
        }
    }

    Ok(MigrationReport {
        migrated_images,
        migrated_volumes,
        skipped: preview.skipped,
        errors,
        dry_run: false,
        planned_steps: preview.planned_steps,
    })
}

/// Detect installed/running external container engines (Docker Desktop, OrbStack,
/// Podman, Rancher Desktop) without modifying their sockets.
#[tauri::command]
pub async fn detect_external_engines() -> Result<Vec<DetectedEngine>, String> {
    crate::helpers::run_blocking(|| {
        let home = current_home_dir();
        Ok(detect_external_engines_in(
            &home,
            Some(Path::new("/var/run/docker.sock")),
        ))
    })
    .await
}

/// Inspect available images and volumes from a detected external engine socket.
#[tauri::command]
pub async fn inspect_engine_migration_source(
    socket_path: String,
) -> Result<MigrationInventory, String> {
    crate::helpers::run_blocking(move || {
        let home = current_home_dir();
        let sock = validate_source_socket(&socket_path, &home)?;
        inspect_source_at(&sock, &home)
    })
    .await
}

/// Execute (or preview with `dry_run: true`) a read-only streaming migration from
/// an external engine into a Colima profile, recording live migrations to Activity.
#[tauri::command]
pub async fn migrate_from_external_engine(plan: MigrationPlan) -> Result<MigrationReport, String> {
    let source_id = plan.source_engine.id().to_string();
    let source_name = plan.source_engine.display_name().to_string();
    let target_profile = if plan.target_profile.trim().is_empty() {
        "default".to_string()
    } else {
        plan.target_profile.trim().to_string()
    };
    let is_dry_run = plan.dry_run;
    let started = Instant::now();

    let result = crate::helpers::run_blocking(move || execute_migration_blocking(&plan)).await;

    if !is_dry_run {
        let elapsed_ms = started.elapsed().as_millis() as i64;
        let detail = match &result {
            Ok(rep) => format!(
                "Migrated {} image(s) and {} volume(s) into Colima '{}' ({} error(s))",
                rep.migrated_images.len(),
                rep.migrated_volumes.len(),
                target_profile,
                rep.errors.len()
            ),
            Err(e) => e.clone(),
        };
        crate::commands::activity::record(
            activity::ActivityEntry::new(activity::ActivityKind::Task, "migrate", "engine", &source_id)
                .named(&source_name)
                .detail(detail)
                .took(elapsed_ms)
                .outcome_of(&result),
        );
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = PathBuf::from(format!("/tmp/cui-m-{}-{}-{}", tag, std::process::id(), id));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn candidate_engine_sockets_discovers_all_standard_paths_in_home() {
        let home = Path::new("/Users/tester");
        let fake_sys = Path::new("/tmp/cui-nonexistent-sys-docker.sock");
        let list = candidate_engine_sockets_with_system(home, Some(fake_sys));

        assert!(list.contains(&(
            ExternalEngineKind::DockerDesktop,
            home.join(".docker/run/docker.sock")
        )));
        assert!(list.contains(&(
            ExternalEngineKind::OrbStack,
            home.join(".orbstack/run/docker.sock")
        )));
        assert!(list.contains(&(
            ExternalEngineKind::RancherDesktop,
            home.join(".rd/docker.sock")
        )));
        assert!(list.contains(&(
            ExternalEngineKind::Podman,
            home.join(".local/share/containers/podman/machine/podman.sock")
        )));
        assert!(list.contains(&(
            ExternalEngineKind::DockerDesktop,
            fake_sys.to_path_buf()
        )));
    }

    #[test]
    #[cfg(unix)]
    fn candidate_engine_sockets_excludes_colima_owned_var_run_symlink() {
        let dir = temp_test_dir("colima-sock");
        let colima_sock = dir.join(".colima/default/docker.sock");
        std::fs::create_dir_all(colima_sock.parent().unwrap()).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(&colima_sock).unwrap();

        let sys_link = dir.join("var_run_docker.sock");
        std::os::unix::fs::symlink(&colima_sock, &sys_link).unwrap();

        let list = candidate_engine_sockets_with_system(&dir, Some(&sys_link));
        assert!(
            !list.iter().any(|(_, p)| p == &sys_link),
            "symlink pointing to Colima socket must be excluded"
        );

        drop(listener);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[cfg(unix)]
    fn detect_and_inspect_external_engines_against_mock_unix_socket() {
        let home = temp_test_dir("detect");
        let orb_sock = home.join(".orbstack/run/docker.sock");
        std::fs::create_dir_all(orb_sock.parent().unwrap()).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(&orb_sock).unwrap();

        // Dormant socket that exists on disk but has no listener -> available: false.
        let rd_sock = home.join(".rd/docker.sock");
        std::fs::create_dir_all(rd_sock.parent().unwrap()).unwrap();
        let dormant = std::os::unix::net::UnixListener::bind(&rd_sock).unwrap();
        drop(dormant);

        let server = std::thread::spawn(move || {
            use std::io::Write;
            for _ in 0..8 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut buf = [0u8; 512];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let body = if first_line.contains("/_ping") {
                    "OK"
                } else if first_line.contains("/images/json") {
                    r#"[{"Id":"sha256:1111","RepoTags":["postgres:16-alpine"],"Size":125000000,"Created":1700000000}]"#
                } else if first_line.contains("/volumes") {
                    r#"{"Volumes":[{"Name":"pgdata","Driver":"local","Mountpoint":"/var/lib/docker/volumes/pgdata/_data","Scope":"local"}]}"#
                } else if first_line.contains("/containers/json") {
                    r#"[{"Id":"c1"},{"Id":"c2"}]"#
                } else {
                    "{}"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let detected = detect_external_engines_in(&home, None);
        assert_eq!(detected.len(), 2);

        let orb = detected
            .iter()
            .find(|e| e.kind == ExternalEngineKind::OrbStack)
            .expect("orbstack detected");
        assert!(orb.available);
        assert_eq!(orb.image_count, 1);
        assert_eq!(orb.volume_count, 1);
        assert_eq!(orb.container_count, 2);

        let rd = detected
            .iter()
            .find(|e| e.kind == ExternalEngineKind::RancherDesktop)
            .expect("rancher desktop detected");
        assert!(!rd.available);

        let validated = validate_source_socket(&orb.socket_path, &home).unwrap();
        let inv = inspect_source_at(&validated, &home).expect("inventory");
        assert_eq!(inv.images.len(), 1);
        assert_eq!(inv.images[0].reference, "postgres:16-alpine");
        assert_eq!(inv.images[0].repository, "postgres");
        assert_eq!(inv.images[0].tag, "16-alpine");
        assert_eq!(inv.volumes.len(), 1);
        assert_eq!(inv.volumes[0].name, "pgdata");
        assert_eq!(inv.engine.container_count, 2);

        let _ = server.join();
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn image_ref_validation_rejects_flags_and_shell_injection() {
        assert!(validate_migration_image_ref("postgres:16-alpine").is_ok());
        assert!(validate_migration_image_ref("ghcr.io/org/app:v1.2.3").is_ok());
        assert!(validate_migration_image_ref("localhost:5000/my-svc@sha256:abcdef").is_ok());

        for bad in [
            "",
            "   ",
            "-o",
            "--output=/tmp/x",
            "alpine; rm -rf /",
            "alpine && id",
            "alpine$(whoami)",
            "../escape",
            "alpine latest",
        ] {
            assert!(
                validate_migration_image_ref(bad).is_err(),
                "must reject image ref: {bad:?}"
            );
        }
    }

    #[test]
    fn volume_name_validation_rejects_flags_traversal_and_metachars() {
        assert!(validate_migration_volume_name("pgdata").is_ok());
        assert!(validate_migration_volume_name("app_db-vol.1").is_ok());

        for bad in [
            "",
            "-v",
            "--privileged",
            ".hidden",
            "../etc",
            "vol/sub",
            "vol:ro",
            "vol;id",
            "vol name",
        ] {
            assert!(
                validate_migration_volume_name(bad).is_err(),
                "must reject volume name: {bad:?}"
            );
        }
    }

    #[test]
    fn source_socket_validation_blocks_traversal_flags_and_colima_socket() {
        let home = Path::new("/Users/tester");
        assert!(validate_source_socket("--flag", home).is_err());
        assert!(validate_source_socket("relative/docker.sock", home).is_err());
        assert!(validate_source_socket("/tmp/../etc/docker.sock", home).is_err());
        assert!(validate_source_socket("/tmp/foo;id.sock", home).is_err());
        assert!(validate_source_socket("/Users/tester/.colima/default/docker.sock", home).is_err());
    }

    #[test]
    fn command_builders_verify_ro_mount_numeric_owner_and_flag_terminator() {
        let src = Path::new("/Users/tester/.orbstack/run/docker.sock");
        let dst = Path::new("/Users/tester/.colima/default/docker.sock");

        let save_args = build_image_save_args(src, "redis:7-alpine").unwrap();
        assert_eq!(
            save_args,
            vec![
                "-H",
                "unix:///Users/tester/.orbstack/run/docker.sock",
                "save",
                "--",
                "redis:7-alpine"
            ]
        );

        let load_args = build_image_load_args(dst).unwrap();
        assert_eq!(
            load_args,
            vec!["-H", "unix:///Users/tester/.colima/default/docker.sock", "load"]
        );

        let export_args = build_volume_export_args(src, "pgdata").unwrap();
        assert!(export_args.contains(&"pgdata:/src:ro".to_string()));
        assert!(export_args.contains(&"--network=none".to_string()));
        assert!(export_args.contains(&"--numeric-owner".to_string()));
        assert!(export_args.windows(3).any(|w| w == ["-C", "/src", "."]));

        let import_args = build_volume_import_args(dst, "pgdata").unwrap();
        assert!(import_args.contains(&"-i".to_string()));
        assert!(import_args.contains(&"pgdata:/dst".to_string()));
        assert!(import_args.contains(&"--numeric-owner".to_string()));
        assert!(import_args.windows(2).any(|w| w == ["-C", "/dst"]));

        // Injection attempts must be rejected before argv assembly.
        assert!(build_image_save_args(src, "--help").is_err());
        assert!(build_volume_export_args(src, "vol:/host:rw").is_err());
    }

    #[test]
    fn dry_run_migration_plan_returns_exact_preview_without_executing() {
        let src = Path::new("/Users/tester/.orbstack/run/docker.sock");
        let dst = Path::new("/Users/tester/.colima/default/docker.sock");
        let plan = MigrationPlan {
            source_engine: ExternalEngineKind::OrbStack,
            target_profile: "default".to_string(),
            selected_images: vec![
                "postgres:16".to_string(),
                "redis:7".to_string(),
                "postgres:16".to_string(),
            ],
            selected_volumes: vec!["pgdata".to_string(), "pgdata".to_string()],
            dry_run: true,
        };

        let report = build_dry_run_report(&plan, src, dst).expect("dry run plan");
        assert!(report.dry_run);
        assert!(report.errors.is_empty());
        assert_eq!(report.migrated_images, vec!["postgres:16", "redis:7"]);
        assert_eq!(report.migrated_volumes, vec!["pgdata"]);
        assert_eq!(
            report.skipped,
            vec![
                "image:postgres:16 (duplicate)",
                "volume:pgdata (duplicate)"
            ]
        );
        assert_eq!(report.planned_steps.len(), 3);
        assert!(report.planned_steps[0].contains("save -- postgres:16"));
        assert!(report.planned_steps[2].contains("pgdata:/src:ro"));
        assert!(report.planned_steps[2].contains("--numeric-owner"));
    }

    #[test]
    fn dry_run_migration_rejects_bad_profile_or_injected_targets() {
        let src = Path::new("/Users/tester/.orbstack/run/docker.sock");
        let dst = Path::new("/Users/tester/.colima/default/docker.sock");

        let bad_profile = MigrationPlan {
            source_engine: ExternalEngineKind::DockerDesktop,
            target_profile: "--privileged".to_string(),
            selected_images: vec!["alpine:3.19".to_string()],
            selected_volumes: vec![],
            dry_run: true,
        };
        assert!(build_dry_run_report(&bad_profile, src, dst).is_err());

        let bad_vol = MigrationPlan {
            source_engine: ExternalEngineKind::DockerDesktop,
            target_profile: "default".to_string(),
            selected_images: vec![],
            selected_volumes: vec!["-v/:/host".to_string()],
            dry_run: true,
        };
        assert!(build_dry_run_report(&bad_vol, src, dst).is_err());
    }

    #[test]
    fn decode_chunked_body_parses_chunked_http_payload() {
        let chunked = b"7\r\n{\"ok\": \r\n5\r\ntrue}\r\n0\r\n\r\n";
        let decoded = decode_chunked_body(chunked).expect("valid chunked");
        assert_eq!(String::from_utf8(decoded).unwrap(), "{\"ok\": true}");
    }

    #[test]
    fn split_repo_tag_handles_registry_ports_and_default_tags() {
        assert_eq!(
            split_repo_tag("localhost:5000/org/app:v2"),
            ("localhost:5000/org/app".to_string(), "v2".to_string())
        );
        assert_eq!(
            split_repo_tag("postgres:16"),
            ("postgres".to_string(), "16".to_string())
        );
        assert_eq!(
            split_repo_tag("nginx"),
            ("nginx".to_string(), "latest".to_string())
        );
    }
}
