//! Image layer history inspection and read-only ephemeral image filesystem browser (`Podbag P1`).
//!
//! - Never executes/starts untrusted images: `image_fs_browse` / `image_fs_preview` create a
//!   stopped container (`docker create`), stream `docker export` up to a 64 MiB cap with `kill_on_drop`,
//!   and always clean up via `docker rm -f`.
//! - Archive inspection reuses the pure-Rust ustar/PAX parser from [`crate::commands::container_fs`]
//!   with symlink-follow blocking, 256 KiB preview truncation, binary screening, and secret redaction.

use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncReadExt;

use crate::commands::container_fs::{
    ContainerFilePreview, ContainerFsEntry, index_tar_dir_entries, normalize_container_path,
    preview_tar_file_entry,
};
use crate::commands::runtime;
use crate::path_util;
use crate::redact::redact;
use crate::validation::is_valid_image_ref;

const MAX_IMAGE_EXPORT_BYTES: usize = 64 * 1024 * 1024;
const IMAGE_EXPORT_TIMEOUT: Duration = Duration::from_secs(45);
const IMAGE_CACHE_TTL: Duration = Duration::from_secs(60);
const IMAGE_CACHE_MAX_ENTRIES: usize = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImageLayerEntry {
    pub id: String,
    pub created_at: String,
    pub created_by: String,
    pub size: String,
    pub size_bytes: u64,
    pub comment: String,
    pub empty_layer: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImageLayersReport {
    pub image: String,
    pub architecture: String,
    pub os: String,
    pub digest: String,
    pub total_size_bytes: u64,
    pub layer_count: usize,
    pub layers: Vec<ImageLayerEntry>,
}

struct CachedImageArchive {
    image: String,
    cached_at: Instant,
    tar_bytes: Vec<u8>,
}

static IMAGE_ARCHIVE_CACHE: LazyLock<tokio::sync::Mutex<VecDeque<CachedImageArchive>>> =
    LazyLock::new(|| tokio::sync::Mutex::new(VecDeque::new()));

struct ContainerCleanupGuard {
    cid: Option<String>,
}

impl Drop for ContainerCleanupGuard {
    fn drop(&mut self) {
        if let Some(cid) = self.cid.take() {
            let mut cmd = runtime::get_runtime_cmd();
            cmd.args(["rm", "-f", "--", &cid])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let _ = cmd.spawn();
        }
    }
}

/// Validate an image name, tag, digest ref, or `sha256:...` ID safely before passing to CLI.
pub fn validate_image_identifier(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || !is_valid_image_ref(trimmed) {
        return Err(format!("Invalid container image reference: {:?}", raw));
    }
    Ok(trimmed.to_owned())
}

/// Parse Docker human-readable sizes (`0B`, `12.4kB`, `45.2MB`, `1.2GB`, `512MiB`) into bytes.
pub fn parse_human_size_to_bytes(raw: &str) -> u64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let split_idx = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let num_part = trimmed[..split_idx].trim();
    let unit_part = trimmed[split_idx..].trim().to_ascii_lowercase();
    let Ok(val) = num_part.parse::<f64>() else {
        return 0;
    };
    if !val.is_finite() || val < 0.0 {
        return 0;
    }

    let mult: f64 = match unit_part.as_str() {
        "" | "b" => 1.0,
        "k" | "kb" => 1_000.0,
        "kib" => 1_024.0,
        "m" | "mb" => 1_000_000.0,
        "mib" => 1_048_576.0,
        "g" | "gb" => 1_000_000_000.0,
        "gib" => 1_073_741_824.0,
        "t" | "tb" => 1_000_000_000_000.0,
        "tib" => 1_099_511_627_776.0,
        _ => 1.0,
    };
    let scaled = val * mult;
    if scaled >= u64::MAX as f64 {
        u64::MAX
    } else {
        scaled.round() as u64
    }
}

fn clean_created_by(raw: &str) -> String {
    let trimmed = raw.trim();
    for prefix in ["/bin/sh -c #(nop) ", "/bin/sh -c #(nop)"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim().to_owned();
        }
    }
    trimmed.to_owned()
}

/// Parse NDJSON / JSON array emitted by `docker history --no-trunc --format json`.
pub fn parse_image_history_ndjson(stdout: &str) -> Vec<ImageLayerEntry> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let raw_items: Vec<Value> = if trimmed.starts_with('[') {
        serde_json::from_str(trimmed).unwrap_or_default()
    } else {
        trimmed
            .lines()
            .filter_map(|line| {
                let l = line.trim();
                if l.is_empty() {
                    None
                } else {
                    serde_json::from_str::<Value>(l).ok()
                }
            })
            .collect()
    };

    raw_items
        .into_iter()
        .map(|item| {
            let id = item
                .get("ID")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("<missing>")
                .to_owned();
            let created_at = item
                .get("CreatedAt")
                .or_else(|| item.get("CreatedSince"))
                .or_else(|| item.get("createdAt"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let raw_cmd = item
                .get("CreatedBy")
                .or_else(|| item.get("createdBy"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let size = item
                .get("Size")
                .or_else(|| item.get("size"))
                .and_then(Value::as_str)
                .unwrap_or("0B")
                .to_owned();
            let size_bytes = parse_human_size_to_bytes(&size);
            let comment = item
                .get("Comment")
                .or_else(|| item.get("comment"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            ImageLayerEntry {
                id,
                created_at,
                created_by: redact(&clean_created_by(raw_cmd)),
                size,
                size_bytes,
                comment: redact(&comment),
                empty_layer: size_bytes == 0,
            }
        })
        .collect()
}

/// Inspect Dockerfile layer history and image architecture metadata via `docker history` + `inspect`.
pub async fn image_layers(image_ref: &str) -> Result<ImageLayersReport, String> {
    let clean_ref = validate_image_identifier(image_ref)?;

    let hist_out = runtime::run(
        vec![
            "history".to_owned(),
            "--no-trunc".to_owned(),
            "--format".to_owned(),
            "json".to_owned(),
            "--".to_owned(),
            clean_ref.clone(),
        ],
        runtime::DEFAULT_TIMEOUT,
    )
    .await?;
    if !hist_out.status.success() {
        return Err(format!(
            "docker history `{clean_ref}` failed: {}",
            redact(String::from_utf8_lossy(&hist_out.stderr).trim())
        ));
    }

    let hist_stdout = String::from_utf8_lossy(&hist_out.stdout);
    let layers = parse_image_history_ndjson(&hist_stdout);
    let total_size_bytes: u64 = layers.iter().map(|l| l.size_bytes).sum();
    let layer_count = layers.len();

    let mut architecture = String::new();
    let mut os = String::new();
    let mut digest = String::new();

    if let Ok(insp) = runtime::run(
        vec![
            "image".to_owned(),
            "inspect".to_owned(),
            "--format".to_owned(),
            "json".to_owned(),
            "--".to_owned(),
            clean_ref.clone(),
        ],
        Duration::from_secs(5),
    )
    .await
    {
        if insp.status.success() {
            if let Ok(arr) = serde_json::from_slice::<Vec<Value>>(&insp.stdout) {
                if let Some(first) = arr.first() {
                    architecture = first
                        .get("Architecture")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    os = first
                        .get("Os")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    digest = first
                        .get("Id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                }
            }
        }
    }

    Ok(ImageLayersReport {
        image: clean_ref,
        architecture,
        os,
        digest,
        total_size_bytes,
        layer_count,
        layers,
    })
}

async fn read_bounded_export_stream(cid: &str) -> Result<Vec<u8>, String> {
    let mut base = runtime::get_runtime_cmd();
    base.args(["export", "--", cid]);
    base.stdin(Stdio::null());
    base.stdout(Stdio::piped());
    base.stderr(Stdio::piped());

    let mut cmd = tokio::process::Command::from(base);
    cmd.kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed spawning `docker export`: {e}"))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "docker export stdout unavailable".to_owned())?;
    let mut stderr = child.stderr.take();

    let read_fut = async {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 32 * 1024];
        loop {
            let n = stdout
                .read(&mut chunk)
                .await
                .map_err(|e| format!("Failed reading docker export stream: {e}"))?;
            if n == 0 {
                break;
            }
            if buf.len().saturating_add(n) > MAX_IMAGE_EXPORT_BYTES {
                let _ = child.kill().await;
                return Err(format!(
                    "Image filesystem archive exceeds {} MiB browse limit; use container FS explorer on a running container for larger images",
                    MAX_IMAGE_EXPORT_BYTES / (1024 * 1024)
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
        }

        let status = child
            .wait()
            .await
            .map_err(|e| format!("Failed waiting for docker export: {e}"))?;
        if !status.success() {
            let mut err_buf = Vec::new();
            if let Some(mut se) = stderr.take() {
                let _ = se.read_to_end(&mut err_buf).await;
            }
            return Err(format!(
                "docker export failed: {}",
                redact(String::from_utf8_lossy(&err_buf).trim())
            ));
        }
        Ok(buf)
    };

    tokio::time::timeout(IMAGE_EXPORT_TIMEOUT, read_fut)
        .await
        .map_err(|_| "Timed out exporting image archive after 45s".to_owned())?
}

fn next_temp_inspect_container_name() -> String {
    format!("colimaui-imgfs-{}", path_util::random_hex_u64())
}

/// Export an image's flattened rootfs TAR strictly via `docker create` (never started) + `docker export`,
/// cached briefly in memory so directory traversal stays responsive without re-exporting.
pub async fn export_image_tar_bounded(image_ref: &str) -> Result<Vec<u8>, String> {
    let clean_ref = validate_image_identifier(image_ref)?;

    {
        let mut guard = IMAGE_ARCHIVE_CACHE.lock().await;
        let now = Instant::now();
        guard.retain(|entry| now.duration_since(entry.cached_at) < IMAGE_CACHE_TTL);
        if let Some(hit) = guard.iter().find(|entry| entry.image == clean_ref) {
            return Ok(hit.tar_bytes.clone());
        }
    }

    let temp_name = next_temp_inspect_container_name();
    let create_out = runtime::run(
        vec![
            "create".to_owned(),
            "--name".to_owned(),
            temp_name,
            "--".to_owned(),
            clean_ref.clone(),
        ],
        runtime::DEFAULT_TIMEOUT,
    )
    .await?;
    if !create_out.status.success() {
        return Err(format!(
            "Failed creating temporary inspection container for `{clean_ref}`: {}",
            redact(String::from_utf8_lossy(&create_out.stderr).trim())
        ));
    }

    let cid = String::from_utf8_lossy(&create_out.stdout).trim().to_owned();
    if cid.is_empty() {
        return Err("Runtime returned empty container ID during image inspection".to_owned());
    }

    let mut drop_guard = ContainerCleanupGuard {
        cid: Some(cid.clone()),
    };
    let export_res = read_bounded_export_stream(&cid).await;
    drop_guard.cid = None;
    let _ = runtime::run(
        vec!["rm".to_owned(), "-f".to_owned(), "--".to_owned(), cid],
        Duration::from_secs(10),
    )
    .await;

    let bytes = export_res?;
    {
        let mut guard = IMAGE_ARCHIVE_CACHE.lock().await;
        guard.retain(|entry| entry.image != clean_ref);
        if guard.len() >= IMAGE_CACHE_MAX_ENTRIES {
            guard.pop_front();
        }
        guard.push_back(CachedImageArchive {
            image: clean_ref,
            cached_at: Instant::now(),
            tar_bytes: bytes.clone(),
        });
    }

    Ok(bytes)
}

/// List immediate directory entries inside an unstarted container image at `path`.
pub async fn image_fs_browse(
    image_ref: &str,
    path: &str,
) -> Result<Vec<ContainerFsEntry>, String> {
    let clean_ref = validate_image_identifier(image_ref)?;
    let norm_path = normalize_container_path(path)?;
    let tar = export_image_tar_bounded(&clean_ref).await?;
    index_tar_dir_entries(&tar, &norm_path)
}

/// Preview a bounded, binary-checked, redacted file inside an unstarted container image at `path`.
pub async fn image_fs_preview(
    image_ref: &str,
    path: &str,
) -> Result<ContainerFilePreview, String> {
    let clean_ref = validate_image_identifier(image_ref)?;
    let norm_path = normalize_container_path(path)?;
    let tar = export_image_tar_bounded(&clean_ref).await?;
    preview_tar_file_entry(&tar, &norm_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_human_sizes_and_history_ndjson_cleanly() {
        assert_eq!(parse_human_size_to_bytes("0B"), 0);
        assert_eq!(parse_human_size_to_bytes("12.4kB"), 12_400);
        assert_eq!(parse_human_size_to_bytes("45.2MB"), 45_200_000);
        assert_eq!(parse_human_size_to_bytes("1GiB"), 1_073_741_824);
        assert_eq!(parse_human_size_to_bytes("invalid"), 0);

        let sample = r#"{"ID":"sha256:aaa","CreatedAt":"2026-12-01T10:00:00Z","CreatedBy":"/bin/sh -c #(nop) CMD [\"node\",\"server.js\"]","Size":"0B","Comment":""}
{"ID":"<missing>","CreatedAt":"2026-12-01T09:55:00Z","CreatedBy":"RUN npm ci --omit=dev","Size":"24.5MB","Comment":"buildkit.dockerfile.v0"}"#;

        let layers = parse_image_history_ndjson(sample);
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0].created_by, "CMD [\"node\",\"server.js\"]");
        assert!(layers[0].empty_layer);
        assert_eq!(layers[1].size_bytes, 24_500_000);
        assert!(!layers[1].empty_layer);
    }

    #[test]
    fn validates_image_identifiers_strictly() {
        assert!(validate_image_identifier("nginx:1.27-alpine").is_ok());
        assert!(validate_image_identifier("sha256:eab13e8c63001122").is_ok());
        assert!(validate_image_identifier("-f").is_err());
        assert!(validate_image_identifier("").is_err());
        assert!(validate_image_identifier("../escape:latest").is_err());
        assert!(validate_image_identifier("nginx;id").is_err());
    }

    #[test]
    fn temp_inspect_container_names_are_distinct_back_to_back() {
        let mut seen = std::collections::HashSet::with_capacity(64);
        for _ in 0..64 {
            let name = next_temp_inspect_container_name();
            assert!(
                name.starts_with("colimaui-imgfs-"),
                "unexpected prefix: {name}"
            );
            assert!(seen.insert(name), "temp container name collided within 64 calls");
        }
        assert_eq!(seen.len(), 64);
    }
}
