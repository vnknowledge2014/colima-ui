//! Read-only container filesystem explorer and host Finder view.
//!
//! Security model:
//! - Container paths are strictly normalized (`normalize_container_path`) to
//!   reject null bytes, control characters, and shell metacharacters while
//!   collapsing `..` safely to an anchored `/...` path.
//! - Subtree snapshots are extracted via a pure-Rust 512-byte ustar/PAX TAR
//!   parser (`extract_tar_readonly_safe`) that rejects `..` traversal,
//!   absolute entry paths, symlink/hardlink escapes outside `dest_dir`, and
//!   special device/FIFO nodes while enforcing file-count and byte caps.
//! - Extracted directories are locked to `0555` and files to `0444` on Unix.
//! - Text file previews are capped at 256 KiB, screened for binary payloads,
//!   and scrubbed with `crate::redact::redact`.
//! - Cache views isolate into `std::env::temp_dir()` during tests and never
//!   spawn Finder/`xdg-open` inside test runs.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

use crate::commands::activity::{self, ActivityEntry, ActivityKind};
use crate::commands::runtime;

/// Maximum bytes read into a text file preview (256 KiB).
pub const MAX_PREVIEW_BYTES: usize = 256 * 1024;
/// Maximum files extracted into a read-only host Finder view.
pub const MAX_FS_VIEW_FILES: usize = 2_000;
/// Maximum total extracted bytes for a read-only host Finder view (50 MiB).
pub const MAX_FS_VIEW_BYTES: u64 = 50 * 1024 * 1024;

const MAX_TAR_STREAM_BYTES: usize = 64 * 1024 * 1024;
const MAX_BROWSE_ENTRIES: usize = 5_000;
const MAX_PAX_HEADER_BYTES: usize = 1024 * 1024;
const MAX_GNU_LONG_BYTES: usize = 64 * 1024;

/// One directory entry returned by [`browse_container_fs`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContainerFsEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub mode: String,
    pub modified: String,
}

/// Redacted, bounded file preview returned by [`preview_container_file`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContainerFilePreview {
    pub path: String,
    pub content: String,
    pub truncated: bool,
    pub is_binary: bool,
    pub size_bytes: u64,
}

/// Metadata for an extracted read-only container subtree opened on the host.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReadOnlyFsView {
    pub container_id: String,
    pub subpath: String,
    pub host_dir: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub opened: bool,
}

/// Root directory for read-only extracted container filesystem views.
///
/// Automatically isolated inside `std::env::temp_dir()` during test runs.
pub fn fs_views_root_dir() -> PathBuf {
    if crate::path_util::is_test_environment() {
        return std::env::temp_dir().join(format!("cui-test-fs-views-{}", std::process::id()));
    }
    crate::path_util::app_data_dir().join("fs-views")
}

/// Strictly normalize a container path.
///
/// Rejects empty strings, null bytes, control characters, and shell
/// metacharacters (`;`, `` ` ``, `$`, `|`, `&`, `<`, `>`, `'`, `"`, `\`),
/// while collapsing `.` and `..` safely to an anchored `/...` path.
pub fn normalize_container_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Container path must not be empty".to_string());
    }
    if trimmed.len() > 4096 {
        return Err("Container path exceeds maximum length".to_string());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("Container path contains control characters".to_string());
    }
    const BANNED_SHELL_CHARS: &[char] = &[';', '`', '$', '|', '&', '<', '>', '\'', '"', '\\', '\0'];
    if trimmed.chars().any(|c| BANNED_SHELL_CHARS.contains(&c)) {
        return Err("Container path contains forbidden shell metacharacters".to_string());
    }

    let mut parts: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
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

fn validate_container_id_arg(container_id: &str) -> Result<(), String> {
    if container_id.starts_with('-') || !crate::validation::is_valid_container_id(container_id) {
        return Err(format!("Invalid container ID format: {container_id:?}"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Pure-Rust Safe USTAR / PAX TAR Extraction (0444 files / 0555 directories)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct PaxOverrides {
    path: Option<String>,
    linkpath: Option<String>,
    size: Option<u64>,
}

fn verify_tar_checksum(header: &[u8; 512]) -> Result<(), String> {
    let expected = parse_octal_u64(&header[148..156])?;
    let mut unsigned_sum: u64 = 0;
    let mut signed_sum: i64 = 0;
    for (idx, &byte) in header.iter().enumerate() {
        let effective = if (148..156).contains(&idx) {
            b' '
        } else {
            byte
        };
        unsigned_sum += effective as u64;
        signed_sum += (effective as i8) as i64;
    }
    if unsigned_sum == expected || (signed_sum >= 0 && signed_sum as u64 == expected) {
        Ok(())
    } else {
        Err("Invalid TAR header checksum".to_string())
    }
}

fn parse_octal_u64(field: &[u8]) -> Result<u64, String> {
    let text = field
        .split(|&b| b == 0)
        .next()
        .unwrap_or(&[])
        .iter()
        .copied()
        .filter(|&b| b != b' ')
        .collect::<Vec<u8>>();
    if text.is_empty() {
        return Ok(0);
    }
    let s = std::str::from_utf8(&text)
        .map_err(|_| "TAR octal field contains non-UTF-8 bytes".to_string())?;
    u64::from_str_radix(s, 8).map_err(|e| format!("Invalid TAR octal number {s:?}: {e}"))
}

fn parse_tar_size(field: &[u8]) -> Result<u64, String> {
    if !field.is_empty() && (field[0] & 0x80) != 0 {
        if field[0] == 0xff {
            return Err("Negative GNU tar size is not supported".to_string());
        }
        let mut val: u64 = (field[0] & 0x7f) as u64;
        for &b in &field[1..] {
            val = val
                .checked_shl(8)
                .ok_or_else(|| "TAR base-256 size overflow".to_string())?
                | (b as u64);
        }
        return Ok(val);
    }
    parse_octal_u64(field)
}

fn read_cstr(slice: &[u8]) -> Result<String, String> {
    let raw = slice.split(|&b| b == 0).next().unwrap_or(&[]);
    let s =
        std::str::from_utf8(raw).map_err(|_| "TAR header field is not valid UTF-8".to_string())?;
    Ok(s.to_string())
}

fn parse_pax_records(payload: &[u8], out: &mut PaxOverrides) -> Result<(), String> {
    let text = std::str::from_utf8(payload)
        .map_err(|_| "PAX extended header is not valid UTF-8".to_string())?;
    let mut rest = text;
    while !rest.is_empty() {
        let Some((len_str, after_len)) = rest.split_once(' ') else {
            break;
        };
        let total_len: usize = len_str
            .trim()
            .parse()
            .map_err(|_| format!("Invalid PAX record length: {len_str:?}"))?;
        if total_len <= len_str.len() + 1 || total_len > rest.len() {
            return Err("Truncated or malformed PAX extended header record".to_string());
        }
        let rec_body_len = total_len - len_str.len() - 1;
        let record = &after_len[..rec_body_len];
        let trimmed = record.strip_suffix('\n').unwrap_or(record);
        if let Some((key, val)) = trimmed.split_once('=') {
            match key {
                "path" => out.path = Some(val.to_string()),
                "linkpath" => out.linkpath = Some(val.to_string()),
                "size" => {
                    if let Ok(parsed) = val.parse::<u64>() {
                        out.size = Some(parsed);
                    }
                }
                _ => {}
            }
        }
        rest = &rest[total_len..];
    }
    Ok(())
}

fn sanitize_tar_rel_path(raw: &str) -> Result<Option<PathBuf>, String> {
    if raw.chars().any(|c| c.is_control() || c == '\0') {
        return Err("TAR entry path contains control or null characters".to_string());
    }
    if raw.contains('\\') {
        return Err(format!(
            "TAR entry path contains forbidden backslash: {raw:?}"
        ));
    }
    if raw.starts_with('/') {
        return Err(format!("TAR entry path must not be absolute: {raw:?}"));
    }

    let mut stripped = raw;
    while let Some(rest) = stripped.strip_prefix("./") {
        stripped = rest;
    }
    if stripped.is_empty() || stripped == "." {
        return Ok(None);
    }

    let mut rel = PathBuf::new();
    for seg in stripped.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                return Err(format!(
                    "TAR entry path contains forbidden traversal '..': {raw:?}"
                ));
            }
            s => rel.push(s),
        }
    }
    if rel.as_os_str().is_empty() {
        Ok(None)
    } else {
        Ok(Some(rel))
    }
}

fn validate_link_target_within_dest(
    entry_rel: &Path,
    raw_link: &str,
    from_archive_root: bool,
) -> Result<PathBuf, String> {
    if raw_link.is_empty() {
        return Err("TAR link target must not be empty".to_string());
    }
    if raw_link.chars().any(|c| c.is_control() || c == '\0') {
        return Err("TAR link target contains control or null characters".to_string());
    }
    if raw_link.contains('\\') {
        return Err(format!(
            "TAR link target contains forbidden backslash: {raw_link:?}"
        ));
    }
    if raw_link.starts_with('/') {
        return Err(format!(
            "TAR link target escapes destination via absolute path: {raw_link:?}"
        ));
    }

    let mut stack: Vec<String> = Vec::new();
    if !from_archive_root {
        if let Some(parent) = entry_rel.parent() {
            for comp in parent.components() {
                if let Component::Normal(s) = comp {
                    stack.push(s.to_string_lossy().into_owned());
                }
            }
        }
    }

    let mut saw_normal = false;
    for seg in raw_link.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if from_archive_root {
                    return Err(format!(
                        "TAR hardlink target {raw_link:?} must not contain '..'"
                    ));
                }
                if saw_normal {
                    return Err(format!(
                        "TAR symlink target {raw_link:?} must not contain '..' after path segments"
                    ));
                }
                if stack.pop().is_none() {
                    return Err(format!(
                        "TAR link target {raw_link:?} escapes destination directory"
                    ));
                }
            }
            s => {
                saw_normal = true;
                stack.push(s.to_string());
            }
        }
    }

    if stack.is_empty() {
        return Err(format!(
            "TAR link target {raw_link:?} resolves to root directory"
        ));
    }

    let mut resolved = PathBuf::new();
    for seg in stack {
        resolved.push(seg);
    }
    Ok(resolved)
}

fn ensure_safe_dir_chain(
    dest_dir: &Path,
    rel_dir: &Path,
    created_dirs: &mut Vec<PathBuf>,
) -> Result<PathBuf, String> {
    let mut current = dest_dir.to_path_buf();
    for comp in rel_dir.components() {
        let Component::Normal(name) = comp else {
            return Err("Invalid directory component in TAR path".to_string());
        };
        current.push(name);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "Refusing to traverse symlink directory inside destination: {}",
                        current.display()
                    ));
                }
                if !meta.is_dir() {
                    return Err(format!(
                        "Expected directory at {}, found file",
                        current.display()
                    ));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                create_writable_dir(&current)?;
                created_dirs.push(current.clone());
            }
            Err(e) => {
                return Err(format!(
                    "Failed to inspect directory {}: {e}",
                    current.display()
                ));
            }
        }
    }
    Ok(current)
}

fn create_writable_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("Failed to create directory {}: {e}", dir.display()))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(dir)
            .map_err(|e| format!("Failed to create directory {}: {e}", dir.display()))
    }
}

fn set_readonly_file_mode(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))
            .map_err(|e| format!("Failed to set 0444 permissions on {}: {e}", path.display()))
    }
    #[cfg(not(unix))]
    {
        let mut perms = std::fs::metadata(path)
            .map_err(|e| format!("Failed to inspect {}: {e}", path.display()))?
            .permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(path, perms).map_err(|e| {
            format!(
                "Failed to set read-only permissions on {}: {e}",
                path.display()
            )
        })
    }
}

fn set_readonly_dir_mode(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555))
            .map_err(|e| format!("Failed to set 0555 permissions on {}: {e}", dir.display()))
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

fn write_readonly_regular_file(path: &Path, payload: &[u8]) -> Result<(), String> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || meta.is_dir() {
            return Err(format!(
                "Refusing to overwrite symlink or directory at {}",
                path.display()
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::remove_file(path)
            .map_err(|e| format!("Failed to replace existing file {}: {e}", path.display()))?;
    }

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }

    let mut file = opts
        .open(path)
        .map_err(|e| format!("Failed to create {}: {e}", path.display()))?;
    file.write_all(payload)
        .map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
    file.sync_all()
        .map_err(|e| format!("Failed to sync {}: {e}", path.display()))?;
    drop(file);

    set_readonly_file_mode(path)
}

/// Safely extract an uncompressed POSIX ustar / PAX TAR byte slice into `dest_dir`.
///
/// Enforces:
/// - strict rejection of `..` traversal, backslashes, and absolute entry paths
/// - strict rejection of symlink/hardlink escapes outside `dest_dir`
/// - rejection of device nodes and FIFOs
/// - `max_files` and `max_bytes` upper bounds checked before disk writes
/// - `0444` file and `0555` directory permissions on Unix
pub fn extract_tar_readonly_safe(
    tar_bytes: &[u8],
    dest_dir: &Path,
    max_files: usize,
    max_bytes: u64,
) -> Result<(usize, u64), String> {
    crate::path_util::ensure_private_dir(dest_dir)
        .map_err(|e| format!("Failed to prepare destination {}: {e}", dest_dir.display()))?;
    let dest_meta = std::fs::symlink_metadata(dest_dir)
        .map_err(|e| format!("Failed to inspect destination {}: {e}", dest_dir.display()))?;
    if dest_meta.file_type().is_symlink() || !dest_meta.is_dir() {
        return Err(format!(
            "Extraction destination {} must be a real directory",
            dest_dir.display()
        ));
    }

    let mut created_dirs: Vec<PathBuf> = vec![dest_dir.to_path_buf()];
    let mut file_count: usize = 0;
    let mut total_bytes: u64 = 0;
    let mut total_entries: usize = 0;
    let max_total_entries = max_files.saturating_add(2048);

    let mut pax = PaxOverrides::default();
    let mut gnu_long_name: Option<String> = None;
    let mut gnu_long_link: Option<String> = None;

    let mut offset: usize = 0;
    while offset < tar_bytes.len() {
        if tar_bytes.len() - offset < 512 {
            return Err("Truncated TAR header block".to_string());
        }
        let header: &[u8; 512] = tar_bytes[offset..offset + 512]
            .try_into()
            .map_err(|_| "Invalid TAR header slice".to_string())?;
        offset += 512;

        if header.iter().all(|&b| b == 0) {
            break;
        }

        verify_tar_checksum(header)?;
        let typeflag = header[156];
        let header_size = parse_tar_size(&header[124..136])?;
        let entry_size = pax.size.take().unwrap_or(header_size);

        let padded_u64 = entry_size
            .checked_add(511)
            .ok_or_else(|| "TAR entry size overflow".to_string())?
            / 512
            * 512;
        let padded_len = usize::try_from(padded_u64)
            .map_err(|_| "TAR entry size exceeds addressable memory".to_string())?;
        let size_usize = usize::try_from(entry_size)
            .map_err(|_| "TAR entry size exceeds addressable memory".to_string())?;

        if tar_bytes.len() - offset < padded_len {
            return Err("Truncated TAR entry payload".to_string());
        }
        let payload = &tar_bytes[offset..offset + size_usize];
        offset += padded_len;

        match typeflag {
            b'x' => {
                if size_usize > MAX_PAX_HEADER_BYTES {
                    return Err("PAX extended header exceeds size limit".to_string());
                }
                parse_pax_records(payload, &mut pax)?;
                continue;
            }
            b'g' => {
                // Global PAX header — ignore safely without persisting overrides.
                continue;
            }
            b'L' => {
                if size_usize > MAX_GNU_LONG_BYTES {
                    return Err("GNU long name header exceeds size limit".to_string());
                }
                let raw = payload.split(|&b| b == 0).next().unwrap_or(&[]);
                let s = std::str::from_utf8(raw)
                    .map_err(|_| "GNU long name is not valid UTF-8".to_string())?;
                gnu_long_name = Some(s.to_string());
                continue;
            }
            b'K' => {
                if size_usize > MAX_GNU_LONG_BYTES {
                    return Err("GNU long linkname header exceeds size limit".to_string());
                }
                let raw = payload.split(|&b| b == 0).next().unwrap_or(&[]);
                let s = std::str::from_utf8(raw)
                    .map_err(|_| "GNU long linkname is not valid UTF-8".to_string())?;
                gnu_long_link = Some(s.to_string());
                continue;
            }
            b'V' => continue,
            _ => {}
        }

        total_entries += 1;
        if total_entries > max_total_entries {
            return Err(format!(
                "TAR archive exceeds maximum entry count ({max_total_entries})"
            ));
        }

        let name_part = read_cstr(&header[0..100])?;
        let prefix_part = read_cstr(&header[345..500])?;
        let raw_name = if let Some(p) = pax.path.take() {
            p
        } else if let Some(g) = gnu_long_name.take() {
            g
        } else if prefix_part.is_empty() {
            name_part
        } else {
            format!("{prefix_part}/{name_part}")
        };

        let raw_link = if let Some(lp) = pax.linkpath.take() {
            lp
        } else if let Some(gl) = gnu_long_link.take() {
            gl
        } else {
            read_cstr(&header[157..257])?
        };

        let rel_opt = sanitize_tar_rel_path(&raw_name)?;

        match typeflag {
            b'5' => {
                if let Some(rel) = rel_opt {
                    let _ = ensure_safe_dir_chain(dest_dir, &rel, &mut created_dirs)?;
                }
            }
            b'0' | 0 => {
                let rel =
                    rel_opt.ok_or_else(|| "Regular TAR file entry has empty path".to_string())?;
                if file_count >= max_files {
                    return Err(format!(
                        "TAR archive exceeds maximum file limit ({max_files})"
                    ));
                }
                let next_total = total_bytes
                    .checked_add(entry_size)
                    .ok_or_else(|| "TAR total byte count overflow".to_string())?;
                if next_total > max_bytes {
                    return Err(format!(
                        "TAR archive exceeds maximum extracted size ({max_bytes} bytes)"
                    ));
                }

                let parent_dir = match rel.parent() {
                    Some(p) if !p.as_os_str().is_empty() => {
                        ensure_safe_dir_chain(dest_dir, p, &mut created_dirs)?
                    }
                    _ => dest_dir.to_path_buf(),
                };
                let file_name = rel
                    .file_name()
                    .ok_or_else(|| "TAR entry is missing file name".to_string())?;
                let target_path = parent_dir.join(file_name);
                write_readonly_regular_file(&target_path, payload)?;

                file_count += 1;
                total_bytes = next_total;
            }
            b'2' => {
                let rel = rel_opt.ok_or_else(|| "TAR symlink entry has empty path".to_string())?;
                let _resolved_target = validate_link_target_within_dest(&rel, &raw_link, false)?;
                if file_count >= max_files {
                    return Err(format!(
                        "TAR archive exceeds maximum file limit ({max_files})"
                    ));
                }
                let parent_dir = match rel.parent() {
                    Some(p) if !p.as_os_str().is_empty() => {
                        ensure_safe_dir_chain(dest_dir, p, &mut created_dirs)?
                    }
                    _ => dest_dir.to_path_buf(),
                };
                let link_name = rel
                    .file_name()
                    .ok_or_else(|| "TAR symlink entry is missing file name".to_string())?;
                let link_path = parent_dir.join(link_name);

                #[cfg(unix)]
                {
                    if let Ok(meta) = std::fs::symlink_metadata(&link_path) {
                        if meta.is_dir() {
                            return Err("Refusing to replace directory with symlink".to_string());
                        }
                        let _ = std::fs::remove_file(&link_path);
                    }
                    std::os::unix::fs::symlink(&raw_link, &link_path).map_err(|e| {
                        format!("Failed to create symlink {}: {e}", link_path.display())
                    })?;
                }
                #[cfg(not(unix))]
                {
                    let _ = link_path;
                }
                file_count += 1;
            }
            b'1' => {
                let rel = rel_opt.ok_or_else(|| "TAR hardlink entry has empty path".to_string())?;
                let target_rel = validate_link_target_within_dest(&rel, &raw_link, true)?;
                if file_count >= max_files {
                    return Err(format!(
                        "TAR archive exceeds maximum file limit ({max_files})"
                    ));
                }
                let target_path = dest_dir.join(&target_rel);
                let target_meta = std::fs::symlink_metadata(&target_path).map_err(|_| {
                    format!("TAR hardlink target does not exist inside destination: {raw_link:?}")
                })?;
                if target_meta.file_type().is_symlink() || !target_meta.is_file() {
                    return Err(format!(
                        "TAR hardlink target must be a regular file inside destination: {raw_link:?}"
                    ));
                }

                let parent_dir = match rel.parent() {
                    Some(p) if !p.as_os_str().is_empty() => {
                        ensure_safe_dir_chain(dest_dir, p, &mut created_dirs)?
                    }
                    _ => dest_dir.to_path_buf(),
                };
                let link_name = rel
                    .file_name()
                    .ok_or_else(|| "TAR hardlink entry is missing file name".to_string())?;
                let link_path = parent_dir.join(link_name);
                std::fs::hard_link(&target_path, &link_path).map_err(|e| {
                    format!("Failed to create hardlink {}: {e}", link_path.display())
                })?;
                file_count += 1;
            }
            b'3' | b'4' | b'6' => {
                return Err(format!(
                    "TAR archive contains forbidden special file type '{}' at {raw_name:?}",
                    typeflag as char
                ));
            }
            other => {
                return Err(format!(
                    "Unsupported TAR entry type '{other}' at {raw_name:?}"
                ));
            }
        }
    }

    // Apply read-only 0555 directory permissions deepest-first so writing children
    // inside parent directories succeeds before parents lose write bits.
    let mut unique_dirs: Vec<PathBuf> = created_dirs
        .into_iter()
        .collect::<HashSet<PathBuf>>()
        .into_iter()
        .collect();
    unique_dirs.sort_by(|a, b| {
        b.components()
            .count()
            .cmp(&a.components().count())
            .then_with(|| b.cmp(a))
    });
    for dir in unique_dirs {
        set_readonly_dir_mode(&dir)?;
    }

    Ok((file_count, total_bytes))
}

/// Remove a read-only extracted directory tree (`0555` dirs / `0444` files) safely.
pub fn remove_readonly_tree(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    restore_dir_write_bits_recursive(path)?;
    std::fs::remove_dir_all(path)
        .map_err(|e| format!("Failed to remove directory {}: {e}", path.display()))
}

fn restore_dir_write_bits_recursive(dir: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(dir)
        .map_err(|e| format!("Failed to inspect {}: {e}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Ok(());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }

    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("Failed to read {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            restore_dir_write_bits_recursive(&entry.path())?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Directory Listing & File Preview Pure Helpers
// ---------------------------------------------------------------------------

fn join_container_path(base_dir: &str, name: &str) -> String {
    if base_dir == "/" {
        format!("/{name}")
    } else {
        format!("{base_dir}/{name}")
    }
}

/// Parse `ls -la` output from a container into sorted [`ContainerFsEntry`] items.
pub fn parse_ls_entries(base_dir: &str, ls_stdout: &str) -> Vec<ContainerFsEntry> {
    let mut entries = Vec::new();
    let norm_base = normalize_container_path(base_dir).unwrap_or_else(|_| "/".to_string());

    for raw_line in ls_stdout.lines() {
        let line = raw_line.trim_end();
        if line.is_empty() || line.starts_with("total ") {
            continue;
        }
        let Some(first) = line.chars().next() else {
            continue;
        };
        if !matches!(first, '-' | 'd' | 'l' | 'c' | 'b' | 'p' | 's') {
            continue;
        }

        let Some(entry) = parse_single_ls_line(&norm_base, line) else {
            continue;
        };
        if entry.name == "." || entry.name == ".." {
            continue;
        }
        entries.push(entry);
        if entries.len() >= MAX_BROWSE_ENTRIES {
            break;
        }
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    entries
}

fn parse_single_ls_line(base_dir: &str, line: &str) -> Option<ContainerFsEntry> {
    // Split off the first 5 whitespace-separated fields: mode, links, user, group, size_or_major.
    let mut pos = 0usize;
    let bytes = line.as_bytes();
    let mut tokens: Vec<&str> = Vec::with_capacity(8);

    for _ in 0..5 {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if start == pos {
            return None;
        }
        tokens.push(&line[start..pos]);
    }

    let mode = tokens[0].to_string();
    let is_dir = mode.starts_with('d');
    let is_symlink = mode.starts_with('l');

    // Device nodes (`crw-rw-rw- ... 1, 3 ...`) carry a comma after major number.
    let size = if tokens[4].ends_with(',') {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        0
    } else {
        tokens[4].parse::<u64>().unwrap_or(0)
    };

    // Parse date/time tokens: either ISO (`2026-12-06 12:34` or with `+0000`) or POSIX (`Dec  6 12:34`).
    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    let tok_a = next_token(line, &mut pos)?;
    let tok_b = next_token(line, &mut pos)?;
    let modified = if tok_a.contains('-') && tok_a.len() >= 8 {
        // ISO style: `YYYY-MM-DD HH:MM[:SS[.ns]] [tz]`
        let save_pos = pos;
        if let Some(tok_c) = next_token(line, &mut pos) {
            if tok_c.starts_with('+') || tok_c.starts_with('-') {
                format!("{tok_a} {tok_b} {tok_c}")
            } else {
                pos = save_pos;
                format!("{tok_a} {tok_b}")
            }
        } else {
            format!("{tok_a} {tok_b}")
        }
    } else {
        // POSIX style: `Mon DD HH:MM` or `Mon DD YYYY`
        let tok_c = next_token(line, &mut pos)?;
        format!("{tok_a} {tok_b} {tok_c}")
    };

    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if pos >= line.len() {
        return None;
    }
    let raw_name = &line[pos..];
    let name_part = if is_symlink {
        raw_name.split_once(" -> ").map_or(raw_name, |(lhs, _)| lhs)
    } else {
        raw_name
    };

    let clean_name = if name_part == base_dir {
        Path::new(name_part).file_name().map_or_else(
            || name_part.to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    } else {
        name_part.to_string()
    };
    if clean_name.is_empty() {
        return None;
    }

    let full_path = if name_part == base_dir {
        base_dir.to_string()
    } else {
        join_container_path(base_dir, &clean_name)
    };

    Some(ContainerFsEntry {
        name: clean_name,
        path: full_path,
        is_dir,
        is_symlink,
        size,
        mode,
        modified,
    })
}

fn next_token<'a>(line: &'a str, pos: &mut usize) -> Option<&'a str> {
    let bytes = line.as_bytes();
    while *pos < bytes.len() && bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
    let start = *pos;
    while *pos < bytes.len() && !bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
    if start == *pos {
        None
    } else {
        Some(&line[start..*pos])
    }
}

/// Detect binary payloads (NUL bytes or excessive non-whitespace control bytes).
pub fn is_binary_bytes(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    let sample = &bytes[..bytes.len().min(8192)];
    if sample.contains(&0) {
        return true;
    }
    let control_count = sample
        .iter()
        .filter(|&&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0c | 0x08))
        .count();
    control_count * 10 > sample.len() * 3
}

/// Build a bounded, binary-checked, secret-redacted [`ContainerFilePreview`].
pub fn build_preview_from_bytes(
    path: &str,
    raw_bytes: &[u8],
    total_size_hint: Option<u64>,
) -> ContainerFilePreview {
    let truncated = raw_bytes.len() > MAX_PREVIEW_BYTES
        || total_size_hint.is_some_and(|sz| sz > MAX_PREVIEW_BYTES as u64);
    let slice = &raw_bytes[..raw_bytes.len().min(MAX_PREVIEW_BYTES)];
    let size_bytes = total_size_hint.unwrap_or(raw_bytes.len() as u64);

    if is_binary_bytes(slice) {
        return ContainerFilePreview {
            path: path.to_string(),
            content: String::new(),
            truncated,
            is_binary: true,
            size_bytes,
        };
    }

    let decoded = String::from_utf8_lossy(slice);
    let redacted = crate::redact::redact(&decoded);

    ContainerFilePreview {
        path: path.to_string(),
        content: redacted,
        truncated,
        is_binary: false,
        size_bytes,
    }
}

fn extract_single_file_from_tar(tar_bytes: &[u8]) -> Result<(Vec<u8>, u64), String> {
    let mut offset = 0usize;
    let mut pax = PaxOverrides::default();
    while offset + 512 <= tar_bytes.len() {
        let header: &[u8; 512] = tar_bytes[offset..offset + 512]
            .try_into()
            .map_err(|_| "Invalid TAR header".to_string())?;
        offset += 512;
        if header.iter().all(|&b| b == 0) {
            break;
        }
        verify_tar_checksum(header)?;
        let typeflag = header[156];
        let header_size = parse_tar_size(&header[124..136])?;
        let entry_size = pax.size.take().unwrap_or(header_size);
        let padded_u64 = entry_size.saturating_add(511) / 512 * 512;
        let padded = usize::try_from(padded_u64).unwrap_or(usize::MAX);
        if typeflag == b'x' {
            let take = usize::try_from(entry_size)
                .unwrap_or(usize::MAX)
                .min(tar_bytes.len().saturating_sub(offset));
            if take <= MAX_PAX_HEADER_BYTES {
                let _ = parse_pax_records(&tar_bytes[offset..offset + take], &mut pax);
            }
            offset = offset.saturating_add(padded);
            continue;
        }
        if typeflag == b'L' || typeflag == b'K' || typeflag == b'g' {
            offset = offset.saturating_add(padded);
            continue;
        }
        if typeflag == b'5' {
            return Err("Path is a directory, not a file".to_string());
        }
        if typeflag != b'0' && typeflag != 0 {
            return Err("Path is not a regular file".to_string());
        }
        let available = tar_bytes.len().saturating_sub(offset);
        let desired = usize::try_from(entry_size.min((MAX_PREVIEW_BYTES + 1) as u64))
            .unwrap_or(MAX_PREVIEW_BYTES + 1);
        let take = desired.min(available);
        return Ok((tar_bytes[offset..offset + take].to_vec(), entry_size));
    }
    Err("File not found in container TAR stream".to_string())
}

struct ParsedTarRecord<'a> {
    rel_segs: Vec<String>,
    typeflag: u8,
    size: u64,
    mode_octal: u64,
    mtime_epoch: u64,
    payload: &'a [u8],
}

fn format_tar_mode(mode_octal: u64, is_dir: bool, is_symlink: bool) -> String {
    let prefix = if is_symlink {
        'l'
    } else if is_dir {
        'd'
    } else {
        '-'
    };
    let mut out = String::with_capacity(10);
    out.push(prefix);
    for shift in [6u32, 3, 0] {
        let triad = (mode_octal >> shift) & 0o7;
        out.push(if (triad & 0o4) != 0 { 'r' } else { '-' });
        out.push(if (triad & 0o2) != 0 { 'w' } else { '-' });
        out.push(if (triad & 0o1) != 0 { 'x' } else { '-' });
    }
    out
}

fn walk_tar_entries<'a>(
    tar_bytes: &'a [u8],
    mut on_entry: impl FnMut(ParsedTarRecord<'a>) -> Result<bool, String>,
) -> Result<(), String> {
    let mut pax = PaxOverrides::default();
    let mut gnu_long_name: Option<String> = None;
    let mut gnu_long_link: Option<String> = None;
    let mut offset: usize = 0;

    while offset < tar_bytes.len() {
        if tar_bytes.len() - offset < 512 {
            return Err("Truncated TAR header block".to_string());
        }
        let header: &[u8; 512] = tar_bytes[offset..offset + 512]
            .try_into()
            .map_err(|_| "Invalid TAR header slice".to_string())?;
        offset += 512;

        if header.iter().all(|&b| b == 0) {
            break;
        }

        verify_tar_checksum(header)?;
        let typeflag = header[156];
        let header_size = parse_tar_size(&header[124..136])?;
        let entry_size = pax.size.take().unwrap_or(header_size);
        let mode_octal = parse_octal_u64(&header[100..108]).unwrap_or(0);
        let mtime_epoch = parse_octal_u64(&header[136..148]).unwrap_or(0);

        let padded_u64 = entry_size
            .checked_add(511)
            .ok_or_else(|| "TAR entry size overflow".to_string())?
            / 512
            * 512;
        let padded_len = usize::try_from(padded_u64)
            .map_err(|_| "TAR entry size exceeds addressable memory".to_string())?;
        let size_usize = usize::try_from(entry_size)
            .map_err(|_| "TAR entry size exceeds addressable memory".to_string())?;

        if tar_bytes.len() - offset < padded_len {
            return Err("Truncated TAR entry payload".to_string());
        }
        let payload = &tar_bytes[offset..offset + size_usize];
        offset += padded_len;

        match typeflag {
            b'x' => {
                if size_usize > MAX_PAX_HEADER_BYTES {
                    return Err("PAX extended header exceeds size limit".to_string());
                }
                parse_pax_records(payload, &mut pax)?;
                continue;
            }
            b'g' | b'V' => continue,
            b'L' => {
                if size_usize > MAX_GNU_LONG_BYTES {
                    return Err("GNU long name header exceeds size limit".to_string());
                }
                let raw = payload.split(|&b| b == 0).next().unwrap_or(&[]);
                gnu_long_name = Some(
                    std::str::from_utf8(raw)
                        .map_err(|_| "GNU long name is not valid UTF-8".to_string())?
                        .to_string(),
                );
                continue;
            }
            b'K' => {
                if size_usize > MAX_GNU_LONG_BYTES {
                    return Err("GNU long linkname header exceeds size limit".to_string());
                }
                let raw = payload.split(|&b| b == 0).next().unwrap_or(&[]);
                gnu_long_link = Some(
                    std::str::from_utf8(raw)
                        .map_err(|_| "GNU long linkname is not valid UTF-8".to_string())?
                        .to_string(),
                );
                continue;
            }
            _ => {}
        }

        let _ = gnu_long_link.take();
        let _ = pax.linkpath.take();
        let name_part = read_cstr(&header[0..100])?;
        let prefix_part = read_cstr(&header[345..500])?;
        let raw_name = if let Some(p) = pax.path.take() {
            p
        } else if let Some(g) = gnu_long_name.take() {
            g
        } else if prefix_part.is_empty() {
            name_part
        } else {
            format!("{prefix_part}/{name_part}")
        };

        let Some(rel) = sanitize_tar_rel_path(&raw_name)? else {
            continue;
        };
        let rel_segs: Vec<String> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        if rel_segs.is_empty() {
            continue;
        }

        if !on_entry(ParsedTarRecord {
            rel_segs,
            typeflag,
            size: entry_size,
            mode_octal,
            mtime_epoch,
            payload,
        })? {
            break;
        }
    }

    Ok(())
}

/// Index immediate child entries under `dir_path` inside an in-memory ustar/PAX TAR archive.
pub(crate) fn index_tar_dir_entries(
    tar_bytes: &[u8],
    dir_path: &str,
) -> Result<Vec<ContainerFsEntry>, String> {
    let norm_dir = normalize_container_path(dir_path)?;
    let prefix_segs: Vec<String> = if norm_dir == "/" {
        Vec::new()
    } else {
        norm_dir
            .trim_start_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };

    let mut by_name: std::collections::BTreeMap<String, ContainerFsEntry> =
        std::collections::BTreeMap::new();

    walk_tar_entries(tar_bytes, |rec| {
        if rec.rel_segs.len() <= prefix_segs.len() || !rec.rel_segs.starts_with(&prefix_segs) {
            return Ok(true);
        }
        let child_name = &rec.rel_segs[prefix_segs.len()];
        let has_deeper = rec.rel_segs.len() > prefix_segs.len() + 1;

        if has_deeper {
            by_name.entry(child_name.clone()).or_insert_with(|| {
                ContainerFsEntry {
                    name: child_name.clone(),
                    path: join_container_path(&norm_dir, child_name),
                    is_dir: true,
                    is_symlink: false,
                    size: 0,
                    mode: "drwxr-xr-x".to_owned(),
                    modified: String::new(),
                }
            });
            return Ok(true);
        }

        let is_dir = rec.typeflag == b'5';
        let is_symlink = rec.typeflag == b'2';
        let mode = format_tar_mode(rec.mode_octal, is_dir, is_symlink);
        let modified = chrono::DateTime::<chrono::Utc>::from_timestamp(rec.mtime_epoch as i64, 0)
            .map_or_default(|dt| dt.format("%Y-%m-%d %H:%M").to_string());

        by_name.insert(
            child_name.clone(),
            ContainerFsEntry {
                name: child_name.clone(),
                path: join_container_path(&norm_dir, child_name),
                is_dir,
                is_symlink,
                size: if is_dir { 0 } else { rec.size },
                mode,
                modified,
            },
        );

        Ok(by_name.len() < MAX_BROWSE_ENTRIES)
    })?;

    let mut entries: Vec<ContainerFsEntry> = by_name.into_values().collect();
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

/// Preview a bounded regular file directly from an in-memory ustar/PAX TAR archive.
pub(crate) fn preview_tar_file_entry(
    tar_bytes: &[u8],
    file_path: &str,
) -> Result<ContainerFilePreview, String> {
    let norm_path = normalize_container_path(file_path)?;
    if norm_path == "/" {
        return Err("Cannot preview root directory '/' as a file".to_string());
    }
    let target_segs: Vec<String> = norm_path
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();

    let mut found: Option<ContainerFilePreview> = None;
    walk_tar_entries(tar_bytes, |rec| {
        if rec.rel_segs == target_segs {
            match rec.typeflag {
                b'5' => return Err(format!("Path '{norm_path}' is a directory, not a file")),
                b'2' | b'1' => {
                    return Err(format!(
                        "Refusing to follow symlink/hardlink entry '{norm_path}' during read-only image preview"
                    ));
                }
                b'0' | 0 => {
                    found = Some(build_preview_from_bytes(
                        &norm_path,
                        rec.payload,
                        Some(rec.size),
                    ));
                    return Ok(false);
                }
                _ => {
                    return Err(format!("Unsupported TAR entry type at '{norm_path}'"));
                }
            }
        }
        Ok(true)
    })?;

    found.ok_or_else(|| format!("File '{norm_path}' not found in image archive"))
}

async fn read_bounded_tar_from_cp(
    container_id: &str,
    norm_path: &str,
    max_stream_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut base_cmd = runtime::get_runtime_cmd();
    base_cmd.args([
        "cp".to_string(),
        "--".to_string(),
        format!("{container_id}:{norm_path}"),
        "-".to_string(),
    ]);
    base_cmd.stdout(Stdio::piped());
    base_cmd.stderr(Stdio::piped());

    let mut cmd = tokio::process::Command::from(base_cmd);
    cmd.kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn docker cp: {e}"))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "docker cp stdout unavailable".to_string())?;
    let mut stderr = child.stderr.take();

    let read_fut = async {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            let n = stdout
                .read(&mut chunk)
                .await
                .map_err(|e| format!("Failed reading docker cp output: {e}"))?;
            if n == 0 {
                break;
            }
            if buf.len().saturating_add(n) > max_stream_bytes {
                let _ = child.kill().await;
                return Err(format!(
                    "Container archive stream exceeded {max_stream_bytes} byte limit"
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
        }

        let status = child
            .wait()
            .await
            .map_err(|e| format!("docker cp wait failed: {e}"))?;
        if !status.success() {
            let mut err_buf = Vec::new();
            if let Some(mut se) = stderr.take() {
                let _ = se.read_to_end(&mut err_buf).await;
            }
            return Err(format!(
                "docker cp failed: {}",
                String::from_utf8_lossy(&err_buf).trim()
            ));
        }
        Ok(buf)
    };

    tokio::time::timeout(runtime::LONG_OP_TIMEOUT, read_fut)
        .await
        .map_err(|_| "docker cp timed out".to_string())?
}

async fn read_preview_via_cp(
    container_id: &str,
    norm_path: &str,
) -> Result<(Vec<u8>, u64), String> {
    let mut base_cmd = runtime::get_runtime_cmd();
    base_cmd.args([
        "cp".to_string(),
        "--".to_string(),
        format!("{container_id}:{norm_path}"),
        "-".to_string(),
    ]);
    base_cmd.stdout(Stdio::piped());
    base_cmd.stderr(Stdio::piped());

    let mut cmd = tokio::process::Command::from(base_cmd);
    cmd.kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn docker cp: {e}"))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "docker cp stdout unavailable".to_string())?;
    let mut stderr = child.stderr.take();

    // Header (<= 64 KiB including PAX/GNU long names) + 256 KiB + 1 byte for truncation detection.
    let preview_stream_cap = 64 * 1024 + MAX_PREVIEW_BYTES + 1024;
    let mut buf = Vec::with_capacity(64 * 1024);
    let mut chunk = [0u8; 8192];
    let mut hit_cap = false;

    let read_res = tokio::time::timeout(runtime::DEFAULT_TIMEOUT, async {
        loop {
            let n = stdout
                .read(&mut chunk)
                .await
                .map_err(|e| format!("Failed reading docker cp preview: {e}"))?;
            if n == 0 {
                break;
            }
            let remaining = preview_stream_cap.saturating_sub(buf.len());
            if remaining == 0 {
                hit_cap = true;
                break;
            }
            let take = n.min(remaining);
            buf.extend_from_slice(&chunk[..take]);
            if buf.len() >= preview_stream_cap {
                hit_cap = true;
                break;
            }
        }
        Ok::<(), String>(())
    })
    .await
    .map_err(|_| "docker cp preview timed out".to_string())?;

    read_res?;

    if hit_cap {
        let _ = child.kill().await;
    } else {
        let status = child
            .wait()
            .await
            .map_err(|e| format!("docker cp wait failed: {e}"))?;
        if !status.success() && buf.is_empty() {
            let mut err_buf = Vec::new();
            if let Some(mut se) = stderr.take() {
                let _ = se.read_to_end(&mut err_buf).await;
            }
            return Err(format!(
                "docker cp failed: {}",
                String::from_utf8_lossy(&err_buf).trim()
            ));
        }
    }

    extract_single_file_from_tar(&buf)
}

fn sanitize_view_id_prefix(container_id: &str) -> String {
    let cleaned: String = container_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(32)
        .collect();
    if cleaned.is_empty() {
        "container".to_string()
    } else {
        cleaned
    }
}

fn open_dir_in_os_file_manager(host_dir: &Path) -> bool {
    if crate::path_util::is_test_environment() {
        return false;
    }
    let dir_str = host_dir.to_string_lossy();
    if !host_dir.is_absolute() || dir_str.starts_with('-') {
        return false;
    }

    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(target_os = "macos"))]
    let program = "xdg-open";

    std::process::Command::new(program)
        .arg(host_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

// ---------------------------------------------------------------------------
// Tauri Commands (also reused by HTTP routes, CLI engine, and MCP server)
// ---------------------------------------------------------------------------

/// Browse a directory inside a running container without modifying container state.
#[tauri::command]
pub async fn browse_container_fs(
    container_id: String,
    path: String,
) -> Result<Vec<ContainerFsEntry>, String> {
    validate_container_id_arg(&container_id)?;
    let norm_path = normalize_container_path(&path)?;

    let output = runtime::run(
        vec![
            "exec".to_string(),
            "--".to_string(),
            container_id,
            "ls".to_string(),
            "-la".to_string(),
            "--".to_string(),
            norm_path.clone(),
        ],
        runtime::DEFAULT_TIMEOUT,
    )
    .await?;

    if !output.status.success() {
        return Err(format!(
            "Failed to list container path {norm_path}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_ls_entries(&norm_path, &stdout))
}

/// Read-only preview of a container file (256 KiB cap, binary check, redacted secrets).
#[tauri::command]
pub async fn preview_container_file(
    container_id: String,
    path: String,
) -> Result<ContainerFilePreview, String> {
    validate_container_id_arg(&container_id)?;
    let norm_path = normalize_container_path(&path)?;
    if norm_path == "/" {
        return Err("Cannot preview root directory '/' as a file".to_string());
    }

    // Prefer bounded `head -c` on running containers, falling back to bounded
    // `docker cp` for stopped or distroless containers.
    let head_cap = (MAX_PREVIEW_BYTES + 1).to_string();
    let head_out = runtime::run(
        vec![
            "exec".to_string(),
            "--".to_string(),
            container_id.clone(),
            "head".to_string(),
            "-c".to_string(),
            head_cap,
            "--".to_string(),
            norm_path.clone(),
        ],
        runtime::DEFAULT_TIMEOUT,
    )
    .await;

    if let Ok(output) = head_out {
        if output.status.success() {
            return Ok(build_preview_from_bytes(&norm_path, &output.stdout, None));
        }
    }

    let (bytes, total_size) = read_preview_via_cp(&container_id, &norm_path).await?;
    Ok(build_preview_from_bytes(
        &norm_path,
        &bytes,
        Some(total_size),
    ))
}

/// Materialize a read-only (`0444`/`0555`) snapshot of a container subpath on the
/// host (capped at 50 MiB / 2,000 files) and open it in Finder / file manager.
#[tauri::command]
pub async fn open_container_fs_readonly(
    container_id: String,
    subpath: String,
) -> Result<ReadOnlyFsView, String> {
    let logged_cid = container_id.clone();
    let logged_subpath = subpath.clone();

    let result: Result<ReadOnlyFsView, String> = async move {
        validate_container_id_arg(&container_id)?;
        let norm_subpath = normalize_container_path(&subpath)?;

        let tar_bytes =
            read_bounded_tar_from_cp(&container_id, &norm_subpath, MAX_TAR_STREAM_BYTES).await?;

        let view_dir = fs_views_root_dir().join(format!(
            "{}-{}",
            sanitize_view_id_prefix(&container_id),
            crate::path_util::random_hex_u64()
        ));

        let extract_dir = view_dir.clone();
        let (file_count, total_bytes) = crate::helpers::run_blocking(move || {
            match extract_tar_readonly_safe(
                &tar_bytes,
                &extract_dir,
                MAX_FS_VIEW_FILES,
                MAX_FS_VIEW_BYTES,
            ) {
                Ok(stats) => Ok(stats),
                Err(e) => {
                    let _ = remove_readonly_tree(&extract_dir);
                    Err(e)
                }
            }
        })
        .await?;

        let open_target = view_dir.clone();
        let opened =
            crate::helpers::run_blocking(move || Ok(open_dir_in_os_file_manager(&open_target)))
                .await?;

        Ok(ReadOnlyFsView {
            container_id,
            subpath: norm_subpath,
            host_dir: view_dir.to_string_lossy().to_string(),
            file_count,
            total_bytes,
            opened,
        })
    }
    .await;

    activity::record(
        ActivityEntry::new(
            ActivityKind::Task,
            "open_fs_readonly",
            "container",
            &logged_cid,
        )
        .detail(format!(
            "Open read-only container filesystem view for {logged_subpath}"
        ))
        .outcome_of(&result),
    );

    result
}

/// Remove all cached read-only container filesystem view directories.
#[tauri::command]
pub async fn cleanup_container_fs_views() -> Result<usize, String> {
    crate::helpers::run_blocking(|| {
        let root = fs_views_root_dir();
        if !root.exists() {
            return Ok(0);
        }
        let entries = std::fs::read_dir(&root)
            .map_err(|e| format!("Failed to read fs-views dir {}: {e}", root.display()))?;
        let mut removed = 0usize;
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(meta) = std::fs::symlink_metadata(&p) {
                if meta.file_type().is_symlink() {
                    let _ = std::fs::remove_file(&p);
                    removed += 1;
                    continue;
                }
                if meta.is_dir() {
                    remove_readonly_tree(&p)?;
                    removed += 1;
                } else {
                    let _ = std::fs::remove_file(&p);
                    removed += 1;
                }
            }
        }
        Ok(removed)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ReadonlyTreeGuard(PathBuf);

    impl ReadonlyTreeGuard {
        fn new(prefix: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "{prefix}-{}-{}",
                std::process::id(),
                crate::path_util::random_hex_u64()
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for ReadonlyTreeGuard {
        fn drop(&mut self) {
            let _ = remove_readonly_tree(&self.0);
        }
    }

    enum TestTarKind<'a> {
        File(&'a [u8]),
        Dir,
        Symlink(&'a str),
        Hardlink(&'a str),
    }

    fn build_ustar_archive(entries: &[(&str, TestTarKind<'_>)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, kind) in entries {
            let mut header = [0u8; 512];
            let name_bytes = name.as_bytes();
            let copy_len = name_bytes.len().min(100);
            header[..copy_len].copy_from_slice(&name_bytes[..copy_len]);

            let (mode_str, typeflag, size, linkname, payload): (&str, u8, usize, &str, &[u8]) =
                match kind {
                    TestTarKind::File(data) => ("0000644\0", b'0', data.len(), "", data),
                    TestTarKind::Dir => ("0000755\0", b'5', 0, "", &[]),
                    TestTarKind::Symlink(target) => ("0000777\0", b'2', 0, target, &[]),
                    TestTarKind::Hardlink(target) => ("0000644\0", b'1', 0, target, &[]),
                };

            header[100..108].copy_from_slice(mode_str.as_bytes());
            header[108..116].copy_from_slice(b"0000000\0");
            header[116..124].copy_from_slice(b"0000000\0");
            let size_str = format!("{:011o}\0", size);
            header[124..136].copy_from_slice(size_str.as_bytes());
            header[136..148].copy_from_slice(b"00000000000\0");
            header[148..156].copy_from_slice(b"        ");
            header[156] = typeflag;

            let link_bytes = linkname.as_bytes();
            let link_len = link_bytes.len().min(100);
            header[157..157 + link_len].copy_from_slice(&link_bytes[..link_len]);

            header[257..263].copy_from_slice(b"ustar\0");
            header[263..265].copy_from_slice(b"00");

            let sum: u32 = header.iter().map(|&b| b as u32).sum();
            let chk = format!("{:06o}\0 ", sum);
            header[148..156].copy_from_slice(chk.as_bytes());

            out.extend_from_slice(&header);
            if !payload.is_empty() {
                out.extend_from_slice(payload);
                let rem = payload.len() % 512;
                if rem != 0 {
                    out.extend(std::iter::repeat_n(0u8, 512 - rem));
                }
            }
        }
        // End-of-archive: two 512-byte zero blocks.
        out.extend(std::iter::repeat_n(0u8, 1024));
        out
    }

    #[test]
    fn normalize_container_path_collapses_parent_and_rejects_bad_chars() {
        assert_eq!(normalize_container_path("/").unwrap(), "/");
        assert_eq!(
            normalize_container_path("/etc/nginx/").unwrap(),
            "/etc/nginx"
        );
        assert_eq!(normalize_container_path("/a/b/../c").unwrap(), "/a/c");
        assert_eq!(
            normalize_container_path("/../../etc/passwd").unwrap(),
            "/etc/passwd"
        );
        assert_eq!(normalize_container_path("/a/b/../../..").unwrap(), "/");
        assert_eq!(
            normalize_container_path("var/log/app").unwrap(),
            "/var/log/app"
        );

        for bad in [
            "",
            "   ",
            "/etc\0/passwd",
            "/app\nid",
            "/app;rm -rf /",
            "/app/$(whoami)",
            "/app`id`",
            "/app|cat",
            "/app&bg",
            "/app>out",
        ] {
            assert!(
                normalize_container_path(bad).is_err(),
                "must reject container path: {bad:?}"
            );
        }
    }

    #[test]
    fn extract_tar_readonly_safe_rejects_dotdot_and_absolute_paths() {
        let dir = ReadonlyTreeGuard::new("cui-fs-traversal");

        let dotdot_tar = build_ustar_archive(&[("../escape.txt", TestTarKind::File(b"pwn"))]);
        assert!(extract_tar_readonly_safe(&dotdot_tar, dir.path(), 100, 1024 * 1024).is_err());

        let nested_dotdot =
            build_ustar_archive(&[("sub/../../escape.txt", TestTarKind::File(b"pwn"))]);
        assert!(extract_tar_readonly_safe(&nested_dotdot, dir.path(), 100, 1024 * 1024).is_err());

        let abs_tar = build_ustar_archive(&[("/etc/passwd", TestTarKind::File(b"pwn"))]);
        assert!(extract_tar_readonly_safe(&abs_tar, dir.path(), 100, 1024 * 1024).is_err());
    }

    #[test]
    fn extract_tar_readonly_safe_rejects_symlink_and_hardlink_escapes() {
        let dir = ReadonlyTreeGuard::new("cui-fs-symlink");

        let abs_sym = build_ustar_archive(&[("leak", TestTarKind::Symlink("/etc/passwd"))]);
        assert!(extract_tar_readonly_safe(&abs_sym, dir.path(), 100, 1024 * 1024).is_err());

        let rel_escape_sym =
            build_ustar_archive(&[("sub/leak", TestTarKind::Symlink("../../secret"))]);
        assert!(extract_tar_readonly_safe(&rel_escape_sym, dir.path(), 100, 1024 * 1024).is_err());

        let hardlink_escape =
            build_ustar_archive(&[("hard", TestTarKind::Hardlink("../outside.txt"))]);
        assert!(extract_tar_readonly_safe(&hardlink_escape, dir.path(), 100, 1024 * 1024).is_err());

        let hardlink_mid_dotdot = build_ustar_archive(&[
            ("a/file.txt", TestTarKind::File(b"ok")),
            ("hard", TestTarKind::Hardlink("a/../outside.txt")),
        ]);
        assert!(
            extract_tar_readonly_safe(&hardlink_mid_dotdot, dir.path(), 100, 1024 * 1024).is_err()
        );
    }

    #[test]
    fn extract_tar_readonly_safe_rejects_chained_relative_symlink_escape() {
        let dir = ReadonlyTreeGuard::new("cui-fs-chained-symlink");
        let chained_escape = build_ustar_archive(&[
            ("a/b/c/d/e/f/x", TestTarKind::Symlink("../../../../../../z")),
            (
                "a/b/c/d/e/f/escape",
                TestTarKind::Symlink("x/../../../../../../etc/passwd"),
            ),
        ]);
        assert!(
            extract_tar_readonly_safe(&chained_escape, dir.path(), 100, 1024 * 1024).is_err(),
            "chained relative symlink escape must be rejected"
        );

        let safe_dir = ReadonlyTreeGuard::new("cui-fs-safe-symlink");
        let benign_rel = build_ustar_archive(&[
            ("target.txt", TestTarKind::File(b"hello")),
            ("sub/link.txt", TestTarKind::Symlink("../target.txt")),
        ]);
        assert!(extract_tar_readonly_safe(&benign_rel, safe_dir.path(), 100, 1024 * 1024).is_ok());
    }

    #[test]
    fn extract_tar_readonly_safe_enforces_file_and_byte_caps() {
        let dir = ReadonlyTreeGuard::new("cui-fs-caps");

        let many = build_ustar_archive(&[
            ("a.txt", TestTarKind::File(b"1")),
            ("b.txt", TestTarKind::File(b"2")),
            ("c.txt", TestTarKind::File(b"3")),
        ]);
        assert!(extract_tar_readonly_safe(&many, dir.path(), 2, 1024 * 1024).is_err());

        let big = build_ustar_archive(&[("big.bin", TestTarKind::File(b"1234567890"))]);
        assert!(extract_tar_readonly_safe(&big, dir.path(), 10, 5).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn extract_tar_readonly_safe_sets_0444_files_and_0555_dirs() {
        use std::os::unix::fs::PermissionsExt;

        let dir = ReadonlyTreeGuard::new("cui-fs-perms");
        let tar = build_ustar_archive(&[
            ("./", TestTarKind::Dir),
            ("app/", TestTarKind::Dir),
            ("app/config.json", TestTarKind::File(b"{\"port\":8080}\n")),
        ]);

        let (count, bytes) =
            extract_tar_readonly_safe(&tar, dir.path(), 100, 1024 * 1024).expect("extract ok");
        assert_eq!(count, 1);
        assert_eq!(bytes, 14);

        let file_mode = std::fs::metadata(dir.path().join("app/config.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let sub_mode = std::fs::metadata(dir.path().join("app"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let root_mode = std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777;

        assert_eq!(file_mode, 0o444);
        assert_eq!(sub_mode, 0o555);
        assert_eq!(root_mode, 0o555);
    }

    #[test]
    fn extract_tar_readonly_safe_rejects_corrupt_checksum() {
        let dir = ReadonlyTreeGuard::new("cui-fs-chk");
        let mut tar = build_ustar_archive(&[("hello.txt", TestTarKind::File(b"hi"))]);
        tar[10] ^= 0xff;
        assert!(extract_tar_readonly_safe(&tar, dir.path(), 10, 1024).is_err());
    }

    #[test]
    fn preview_enforces_256k_cap_and_redacts_secrets() {
        let secret_text = "DATABASE_URL=postgres://user:supersecret@db:5432/app\n\
                           OPENAI_API_KEY=sk-proj-1234567890abcdefghijklmnop\n";
        let preview = build_preview_from_bytes("/app/.env", secret_text.as_bytes(), None);
        assert!(!preview.is_binary);
        assert!(!preview.truncated);
        assert!(!preview.content.contains("supersecret"));
        assert!(!preview.content.contains("sk-proj-1234567890"));
        assert!(preview.content.contains("<redacted>"));

        let oversized = vec![b'a'; MAX_PREVIEW_BYTES + 100];
        let capped = build_preview_from_bytes("/var/log/app.log", &oversized, None);
        assert!(!capped.is_binary);
        assert!(capped.truncated);
        assert_eq!(capped.content.len(), MAX_PREVIEW_BYTES);
        assert_eq!(capped.size_bytes as usize, MAX_PREVIEW_BYTES + 100);
    }

    #[test]
    fn preview_detects_binary_payloads() {
        let elf = b"\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00";
        let preview = build_preview_from_bytes("/usr/local/bin/app", elf, Some(4096));
        assert!(preview.is_binary);
        assert!(preview.content.is_empty());
        assert_eq!(preview.size_bytes, 4096);
    }

    #[test]
    fn parse_ls_entries_handles_dirs_files_symlinks_and_spaces() {
        let sample = "\
total 24
drwxr-xr-x 1 root root 4096 Dec  6 12:34 .
drwxr-xr-x 1 root root 4096 Dec  6 12:34 ..
-rw-r--r-- 1 app  app   512 Dec  6 12:30 my config.json
lrwxrwxrwx 1 root root   11 Dec  6 12:31 current -> releases/v2
drwxr-xr-x 2 root root 4096 2026-12-06 09:15 logs
";
        let entries = parse_ls_entries("/app", sample);
        assert_eq!(entries.len(), 3);
        // Directories sorted first.
        assert_eq!(entries[0].name, "logs");
        assert!(entries[0].is_dir);
        assert_eq!(entries[0].path, "/app/logs");

        assert_eq!(entries[1].name, "current");
        assert!(entries[1].is_symlink);
        assert_eq!(entries[1].path, "/app/current");

        assert_eq!(entries[2].name, "my config.json");
        assert!(!entries[2].is_dir);
        assert_eq!(entries[2].size, 512);
        assert_eq!(entries[2].path, "/app/my config.json");
    }

    #[test]
    fn fs_views_root_dir_is_isolated_in_temp_dir_under_tests() {
        let root = fs_views_root_dir();
        assert!(
            root.starts_with(std::env::temp_dir()),
            "test fs-views root {} must live inside temp_dir",
            root.display()
        );
        assert!(!root.to_string_lossy().contains(".colima-ui"));
    }

    #[tokio::test]
    async fn cleanup_container_fs_views_removes_readonly_trees_in_temp_dir() {
        let root = fs_views_root_dir();
        let sample_view = root.join(format!("test-clean-{}", crate::path_util::random_hex_u64()));
        let tar = build_ustar_archive(&[("sub/note.txt", TestTarKind::File(b"readonly"))]);
        extract_tar_readonly_safe(&tar, &sample_view, 10, 1024).expect("extract ok");
        assert!(sample_view.exists());

        let removed = cleanup_container_fs_views().await.expect("cleanup ok");
        assert!(removed >= 1);
        assert!(!sample_view.exists());
    }

    #[test]
    fn in_memory_tar_index_and_preview_browse_nested_trees_safely() {
        let long_payload = "x".repeat(MAX_PREVIEW_BYTES + 128);
        let tar = build_ustar_archive(&[
            ("app/", TestTarKind::Dir),
            ("app/config.env", TestTarKind::File(b"API_KEY=sk-1234567890abcdefghijklmnop\nPORT=8080\n")),
            ("app/bin.dat", TestTarKind::File(b"\x00\x01\x02ELF")),
            ("app/big.txt", TestTarKind::File(long_payload.as_bytes())),
            ("app/link", TestTarKind::Symlink("config.env")),
        ]);

        let root_entries = index_tar_dir_entries(&tar, "/").expect("index /");
        assert_eq!(root_entries.len(), 1);
        assert_eq!(root_entries[0].name, "app");
        assert!(root_entries[0].is_dir);

        let app_entries = index_tar_dir_entries(&tar, "/app").expect("index /app");
        assert_eq!(app_entries.len(), 4);
        assert!(app_entries.iter().any(|e| e.name == "link" && e.is_symlink));

        let env_preview = preview_tar_file_entry(&tar, "/app/config.env").expect("preview config");
        assert!(!env_preview.is_binary);
        assert!(!env_preview.content.contains("sk-1234567890"));
        assert!(env_preview.content.contains("PORT=8080"));

        let bin_preview = preview_tar_file_entry(&tar, "/app/bin.dat").expect("preview bin");
        assert!(bin_preview.is_binary);
        assert!(bin_preview.content.is_empty());

        let big_preview = preview_tar_file_entry(&tar, "/app/big.txt").expect("preview big");
        assert!(big_preview.truncated);
        assert_eq!(big_preview.content.len(), MAX_PREVIEW_BYTES);

        assert!(preview_tar_file_entry(&tar, "/app/link").is_err());
        assert!(index_tar_dir_entries(&tar, "/etc;rm -rf /").is_err());

        let evil = build_ustar_archive(&[("../escape", TestTarKind::File(b"pwnd"))]);
        assert!(index_tar_dir_entries(&evil, "/").is_err());
    }
}
