//! Bundled `cui` CLI installer and macOS AppTranslocation guard (`Podbag P0`).
//!
//! Resolves the `cui` binary bundled inside `ColimaUI.app/Contents/Resources/...` (or `~/.cargo/bin/cui`),
//! inspects whether `/usr/local/bin/cui` (or `$HOME/.local/bin/cui` on Linux) is already linked,
//! blocks installation when macOS App Translocation (`/AppTranslocation/`) is active, and installs
//! the symlink safely without shell interpolation.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::path_util;
use crate::validation::escape_applescript;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CliInstallStatus {
    /// `"app"` | `"other"` | `"missing"`
    pub status: String,
    pub installed_path: Option<String>,
    pub bundled_path: Option<String>,
    pub target_path: String,
    pub translocated: bool,
    pub can_install: bool,
    pub version: String,
    pub manual_command: String,
    pub hint: Option<String>,
}

/// Returns `true` when `exe_path` is running from a macOS Gatekeeper AppTranslocation mount.
pub fn is_app_translocated(exe_path: &Path) -> bool {
    exe_path
        .to_string_lossy()
        .contains("/AppTranslocation/")
}

fn default_target_path() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/usr/local/bin/cui")
    } else if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join(".local/bin/cui");
        }
        PathBuf::from("/usr/local/bin/cui")
    } else {
        PathBuf::from("/usr/local/bin/cui")
    }
}

/// Candidate paths where a bundled `cui` binary can live relative to the desktop executable or user profile.
pub fn bundled_cui_candidates(exe_path: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(exe) = exe_path {
        if let Some(dir) = exe.parent() {
            // macOS bundle: Contents/MacOS/colima-ui -> Contents/Resources/resources/bin/cui
            out.push(dir.join("../Resources/resources/bin/cui"));
            out.push(dir.join("../Resources/bin/cui"));
            out.push(dir.join("cui"));
        }
    }
    if let Some(h) = home {
        out.push(h.join(".cargo/bin/cui"));
    }
    out
}

fn find_first_existing_candidate(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.is_file()).cloned()
}

fn find_cui_on_path(target_path: &Path) -> Option<PathBuf> {
    let resolved = path_util::resolve_binary("cui");
    let resolved_path = PathBuf::from(&resolved);
    if resolved_path.is_absolute() && resolved_path.exists() {
        return Some(resolved_path);
    }
    if target_path.exists() || std::fs::symlink_metadata(target_path).is_ok() {
        return Some(target_path.to_path_buf());
    }
    None
}

fn posix_single_quote(raw: &str) -> String {
    raw.replace('\'', "'\\''")
}

fn validate_safe_absolute_posix_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("Path must be absolute: {}", path.display()));
    }
    let s = path.to_string_lossy();
    if s.chars().any(|c| c.is_control()) {
        return Err("Control characters are not permitted in CLI installer path".to_owned());
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!("Parent traversal (`..`) not permitted in {}", path.display()));
    }
    Ok(())
}

/// Construct a hardened AppleScript `do shell script ... with administrator privileges` payload.
/// Rejects control chars, relative paths, and `..`, applies POSIX single-quoting AND AppleScript escaping.
pub fn build_macos_osascript_symlink_script(
    source: &Path,
    target: &Path,
) -> Result<String, String> {
    validate_safe_absolute_posix_path(source)?;
    validate_safe_absolute_posix_path(target)?;
    let parent = target
        .parent()
        .ok_or_else(|| format!("Target path '{}' has no parent directory", target.display()))?;

    let sh_cmd = format!(
        "mkdir -p '{}' && ln -sf '{}' '{}'",
        posix_single_quote(&parent.to_string_lossy()),
        posix_single_quote(&source.to_string_lossy()),
        posix_single_quote(&target.to_string_lossy()),
    );
    Ok(format!(
        "do shell script \"{}\" with administrator privileges",
        escape_applescript(&sh_cmd)
    ))
}

fn build_manual_command(bundled: Option<&Path>, target: &Path) -> String {
    let src = bundled.map_or_else(
        || "/Applications/ColimaUI.app/Contents/Resources/resources/bin/cui".to_owned(),
        |p| p.to_string_lossy().into_owned(),
    );
    let parent = target
        .parent()
        .map_or_else(|| "/usr/local/bin".to_owned(), |p| p.to_string_lossy().into_owned());
    format!(
        "sudo mkdir -p '{}' && sudo ln -sf '{}' '{}'",
        posix_single_quote(&parent),
        posix_single_quote(&src),
        posix_single_quote(&target.to_string_lossy()),
    )
}

/// Evaluate CLI installation status from explicit paths (pure helper, testable on any host).
pub fn evaluate_install_status(
    exe_path: Option<&Path>,
    bundled_path: Option<&Path>,
    target_path: &Path,
    existing_on_path: Option<&Path>,
) -> CliInstallStatus {
    let translocated = exe_path.is_some_and(is_app_translocated);
    let canon_bundled = bundled_path.and_then(|p| std::fs::canonicalize(p).ok());

    let effective_installed = if std::fs::symlink_metadata(target_path).is_ok() {
        Some(target_path.to_path_buf())
    } else {
        existing_on_path.map(Path::to_path_buf)
    };

    let status = match (&effective_installed, &canon_bundled) {
        (Some(inst), Some(bundled_canon)) => {
            if std::fs::canonicalize(inst)
                .ok()
                .is_some_and(|c| c == *bundled_canon)
            {
                "app".to_owned()
            } else {
                "other".to_owned()
            }
        }
        (Some(_), None) => "other".to_owned(),
        (None, _) => "missing".to_owned(),
    };

    let hint = if translocated {
        Some(
            "ColimaUI is running under macOS App Translocation. Move ColimaUI.app into /Applications and reopen it before installing `cui`.".to_owned(),
        )
    } else if bundled_path.is_none() {
        Some("Bundled `cui` binary not found alongside app executable; build or download the `cui` binary release.".to_owned())
    } else {
        None
    };

    CliInstallStatus {
        status,
        installed_path: effective_installed.map(|p| p.to_string_lossy().into_owned()),
        bundled_path: bundled_path.map(|p| p.to_string_lossy().into_owned()),
        target_path: target_path.to_string_lossy().into_owned(),
        translocated,
        can_install: !translocated && bundled_path.is_some(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        manual_command: build_manual_command(bundled_path, target_path),
        hint,
    }
}

/// Inspect current bundled `cui` CLI status (`cliInstallStatus`).
pub fn cli_install_status() -> Result<CliInstallStatus, String> {
    let exe = std::env::current_exe().ok();
    let home = std::env::var("HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let candidates = bundled_cui_candidates(exe.as_deref(), home.as_deref());
    let bundled = find_first_existing_candidate(&candidates);
    let target = default_target_path();
    let on_path = find_cui_on_path(&target);
    Ok(evaluate_install_status(
        exe.as_deref(),
        bundled.as_deref(),
        &target,
        on_path.as_deref(),
    ))
}

/// Create or atomically update symlink `target -> bundled`, falling back to `osascript` on macOS permission denial.
pub fn install_cli_symlink_at(
    bundled: &Path,
    target: &Path,
    allow_privileged_prompt: bool,
) -> Result<(), String> {
    let canon_bundled = std::fs::canonicalize(bundled)
        .map_err(|e| format!("Bundled `cui` binary '{}' is unavailable: {e}", bundled.display()))?;
    validate_safe_absolute_posix_path(&canon_bundled)?;
    validate_safe_absolute_posix_path(target)?;

    let parent = target
        .parent()
        .ok_or_else(|| format!("Target path '{}' has no parent directory", target.display()))?;
    match std::fs::create_dir_all(parent) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && allow_privileged_prompt => {
            return run_privileged_macos_symlink(&canon_bundled, target);
        }
        Err(e) => return Err(format!("Failed creating '{}': {e}", parent.display())),
    }

    let tmp_name = format!(".cui.tmp.{}", path_util::random_hex_u64());
    let tmp_link = parent.join(tmp_name);

    #[cfg(unix)]
    let link_res = std::os::unix::fs::symlink(&canon_bundled, &tmp_link);
    #[cfg(not(unix))]
    let link_res: std::io::Result<()> = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Symlink CLI installer requires Unix",
    ));

    match link_res {
        Ok(()) => {
            if let Err(rename_err) = std::fs::rename(&tmp_link, target) {
                let _ = std::fs::remove_file(&tmp_link);
                if rename_err.kind() == std::io::ErrorKind::PermissionDenied && allow_privileged_prompt
                {
                    return run_privileged_macos_symlink(&canon_bundled, target);
                }
                return Err(format!("Failed replacing '{}': {rename_err}", target.display()));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && allow_privileged_prompt => {
            run_privileged_macos_symlink(&canon_bundled, target)
        }
        Err(e) => Err(format!(
            "Failed creating symlink '{}': {e}",
            target.display()
        )),
    }
}

fn run_privileged_macos_symlink(bundled: &Path, target: &Path) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err(format!(
            "Permission denied writing '{}'. Run: {}",
            target.display(),
            build_manual_command(Some(bundled), target)
        ));
    }
    let script = build_macos_osascript_symlink_script(bundled, target)?;
    let out = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .map_err(|e| format!("Failed invoking osascript administrator prompt: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Administrator symlink install canceled or failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

/// 1-click CLI installer action (`cliInstall`). Refuses AppTranslocation bundles and prompts safely when needed.
pub fn cli_install() -> Result<CliInstallStatus, String> {
    if path_util::is_test_environment() {
        return Err(
            "cli_install() system path mutation is disabled in test environment; use install_cli_symlink_at in unit tests"
                .to_owned(),
        );
    }
    let exe = std::env::current_exe().ok();
    if exe.as_deref().is_some_and(is_app_translocated) {
        return Err(
            "Refusing to install `cui`: ColimaUI is running from macOS AppTranslocation. Move ColimaUI.app into /Applications first."
                .to_owned(),
        );
    }

    let home = std::env::var("HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let candidates = bundled_cui_candidates(exe.as_deref(), home.as_deref());
    let bundled = find_first_existing_candidate(&candidates).ok_or_else(|| {
        "No bundled `cui` binary found beside ColimaUI.app or in ~/.cargo/bin/cui".to_owned()
    })?;
    let target = default_target_path();

    install_cli_symlink_at(&bundled, &target, true)?;
    cli_install_status()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_macos_app_translocation() {
        assert!(is_app_translocated(Path::new(
            "/private/var/folders/xx/yy/T/AppTranslocation/1234-ABCD/d/ColimaUI.app/Contents/MacOS/colima-ui"
        )));
        assert!(!is_app_translocated(Path::new(
            "/Applications/ColimaUI.app/Contents/MacOS/colima-ui"
        )));
    }

    #[test]
    fn osascript_builder_escapes_quotes_and_blocks_control_chars() {
        let src = Path::new("/Applications/Colima's UI.app/Contents/Resources/resources/bin/cui");
        let dst = Path::new("/usr/local/bin/cui");
        let script = build_macos_osascript_symlink_script(src, dst).expect("valid script");
        assert!(script.starts_with("do shell script \"mkdir -p '/usr/local/bin'"));
        assert!(script.contains("'\\\\''"));
        assert!(script.ends_with("with administrator privileges"));

        assert!(build_macos_osascript_symlink_script(
            Path::new("/tmp/bad\nrm -rf /"),
            dst
        )
        .is_err());
        assert!(build_macos_osascript_symlink_script(
            Path::new("/tmp/../evil/cui"),
            dst
        )
        .is_err());
    }

    #[test]
    fn install_symlink_and_status_transitions_missing_to_app_and_other() {
        let dir = std::env::temp_dir().join(format!(
            "cui-test-cli-install-{}",
            uuid::Uuid::now_v7().simple()
        ));
        let bin_dir = dir.join("app");
        let target_dir = dir.join("usr_local_bin");
        std::fs::create_dir_all(&bin_dir).expect("create bin_dir");
        std::fs::create_dir_all(&target_dir).expect("create target_dir");

        let bundled = bin_dir.join("cui");
        let other = dir.join("other_cui");
        let target = target_dir.join("cui");
        std::fs::write(&bundled, b"#!/bin/sh\necho bundled\n").expect("write bundled");
        std::fs::write(&other, b"#!/bin/sh\necho other\n").expect("write other");

        // 1. Missing
        let s_missing = evaluate_install_status(
            Some(Path::new("/Applications/ColimaUI.app/Contents/MacOS/colima-ui")),
            Some(&bundled),
            &target,
            None,
        );
        assert_eq!(s_missing.status, "missing");
        assert!(s_missing.can_install);
        assert!(!s_missing.translocated);

        // 2. Other binary installed
        let s_other = evaluate_install_status(None, Some(&bundled), &target, Some(&other));
        assert_eq!(s_other.status, "other");

        // 3. Install symlink -> Status becomes "app"
        install_cli_symlink_at(&bundled, &target, false).expect("install symlink");
        let s_app = evaluate_install_status(None, Some(&bundled), &target, Some(&target));
        assert_eq!(s_app.status, "app");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
