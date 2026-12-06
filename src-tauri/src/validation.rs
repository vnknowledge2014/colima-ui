//! Security validation utilities.
//!
//! Input sanitization for shell commands, container IDs, Kubernetes resource names,
//! and AppleScript injection prevention.

/// Banned shell metacharacters for container/VM exec commands (Fix #2, hardened).
pub fn contains_shell_injection(input: &str) -> bool {
    let banned_chars = [';', '`', '$', '|', '&', '\n', '\r', '<', '>', '\0'];
    let banned_seqs = ["&&", "||", "$(", "${", "..", ">/"];
    for ch in &banned_chars {
        if input.contains(*ch) {
            return true;
        }
    }
    for seq in &banned_seqs {
        if input.contains(seq) {
            return true;
        }
    }
    false
}

/// Validate container_id format (alphanumeric leading char, 1-128 chars).
/// Rejects leading `-` or `.` so a container ID can never be parsed as a CLI flag.
pub fn is_valid_container_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && !id.contains("..")
        && id.chars().all(|c| {
            c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' || c == '/' || c == ':'
        })
}

/// Validate an OCI/Docker image reference (rejects empty, leading `-`, traversal, whitespace).
pub fn is_valid_image_ref(image: &str) -> bool {
    let trimmed = image.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 256
        && trimmed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && !trimmed.contains("..")
        && trimmed.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '@')
        })
}

/// Validate a Docker port mapping specification (e.g. `8080:80`, `127.0.0.1:8080:80/tcp`).
pub fn is_valid_port_spec(spec: &str) -> bool {
    !spec.is_empty()
        && spec.len() <= 128
        && !spec.starts_with('-')
        && spec.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, ':' | '.' | '/' | '-' | '[' | ']')
        })
}

/// Validate a CIDR or subnet specification (e.g. `172.20.0.0/16`, `fd00::/64`).
pub fn is_valid_subnet(subnet: &str) -> bool {
    !subnet.is_empty()
        && subnet.len() <= 64
        && !subnet.starts_with('-')
        && subnet
            .chars()
            .all(|c| c.is_ascii_hexdigit() || matches!(c, '.' | ':' | '/'))
}

/// Validate a Lima built-in template identifier (e.g. `default`, `docker`, `ubuntu-lts`).
/// Rejects URLs (`://`), leading flags (`-`), and path traversal (`..`).
pub fn is_valid_lima_template(template: &str) -> bool {
    !template.is_empty()
        && template.len() <= 128
        && template
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && !template.contains("..")
        && !template.contains("://")
        && template
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

/// Dangerous docker run flags that could lead to container escape (Fix #10)
pub const BANNED_DOCKER_FLAGS: &[&str] = &[
    "--privileged",
    "--pid=host",
    "--pid",
    "host",
    "--net=host",
    "--network=host",
    "--ipc=host",
    "--uts=host",
    "--userns=host",
    "--cgroupns=host",
    "--cap-add=SYS_ADMIN",
    "--cap-add=ALL",
    "--security-opt=apparmor:unconfined",
    "--security-opt=seccomp:unconfined",
    "--security-opt=apparmor=unconfined",
    "--security-opt=seccomp=unconfined",
];

/// Validate `extra_args` passed to `docker run` against both combined (`--flag=val`)
/// and split (`["--flag", "val"]`) container-escape, host-namespace, device, and mount flags.
pub fn validate_docker_extra_args(extra_args: &[String]) -> Result<(), String> {
    const ALWAYS_BANNED_FLAGS: &[&str] = &[
        "--privileged",
        "--cap-add",
        "--security-opt",
        "--device",
        "--gpus",
        "--mount",
        "-v",
        "--volume",
        "--volumes-from",
        "--volume-driver",
        "--env-file",
        "--cidfile",
        "--cgroup-parent",
        "--group-add",
        "--sysctl",
    ];
    const NAMESPACE_FLAGS: &[&str] = &[
        "--pid",
        "--net",
        "--network",
        "--ipc",
        "--uts",
        "--userns",
        "--cgroupns",
    ];

    let mut i = 0;
    while i < extra_args.len() {
        let raw = extra_args[i].trim();
        if raw.chars().any(|c| c.is_control()) {
            return Err("Control characters are not allowed in docker extra_args".to_string());
        }
        let lower = raw.to_ascii_lowercase();

        for banned in ALWAYS_BANNED_FLAGS {
            if lower == *banned || lower.starts_with(&format!("{banned}=")) {
                return Err(format!("Flag '{}' is blocked for security reasons", raw));
            }
        }
        // Catch combined short flags like `-v/:/mnt`
        if raw.starts_with("-v") && raw.len() > 2 && !raw.starts_with("--") {
            return Err(format!("Flag '{}' is blocked for security reasons", raw));
        }

        for ns_flag in NAMESPACE_FLAGS {
            if let Some(val) = lower.strip_prefix(&format!("{ns_flag}=")) {
                if val == "host" || val.starts_with("container:") {
                    return Err(format!("Flag '{}' is blocked for security reasons", raw));
                }
            } else if lower == *ns_flag {
                if let Some(next) = extra_args.get(i + 1) {
                    let next_l = next.trim().to_ascii_lowercase();
                    if next_l == "host" || next_l.starts_with("container:") {
                        return Err(format!(
                            "Flag '{} {}' is blocked for security reasons",
                            raw, next
                        ));
                    }
                }
            }
        }
        i += 1;
    }
    Ok(())
}

/// Normalize a host path lexically (resolving `.` and `..`) and canonicalizing
/// when it already exists on disk, expanding a leading `~` against `$HOME`.
fn normalize_host_path(raw: &str) -> std::path::PathBuf {
    let expanded = if raw == "~" {
        std::env::var("HOME").unwrap_or_else(|_| raw.to_string())
    } else if let Some(rest) = raw.strip_prefix("~/") {
        match std::env::var("HOME") {
            Ok(home) if !home.is_empty() => format!("{home}/{rest}"),
            _ => raw.to_string(),
        }
    } else {
        raw.to_string()
    };

    let p = std::path::PathBuf::from(&expanded);
    if let Ok(canon) = p.canonicalize() {
        return canon;
    }
    let mut normalized = std::path::PathBuf::new();
    for comp in p.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Returns `true` if `path` points at the root filesystem, a sensitive OS directory,
/// a runtime socket, or a sensitive user credential directory (`~/.ssh`, `~/.aws`, etc.).
pub fn is_sensitive_host_path(path: &std::path::Path) -> bool {
    let resolved = normalize_host_path(&path.to_string_lossy());
    let s = resolved.to_string_lossy();

    if resolved == std::path::Path::new("/") || s == "/" {
        return true;
    }
    if s.ends_with(".sock") || s.contains("/docker.sock") || s.contains("/containerd.sock") {
        return true;
    }

    const FORBIDDEN_SYSTEM_PREFIXES: &[&str] = &[
        "/etc",
        "/private/etc",
        "/var",
        "/private/var",
        "/System",
        "/Library",
        "/proc",
        "/sys",
        "/dev",
        "/boot",
        "/root",
    ];
    for prefix in FORBIDDEN_SYSTEM_PREFIXES {
        let pp = std::path::Path::new(prefix);
        if resolved == pp || resolved.starts_with(pp) {
            // Allow /var/folders and /private/var/folders (macOS user temp dirs)
            if resolved.starts_with("/var/folders")
                || resolved.starts_with("/private/var/folders")
            {
                continue;
            }
            return true;
        }
    }

    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            let home_norm = normalize_host_path(&home);
            const SENSITIVE_HOME_DIRS: &[&str] = &[
                ".ssh",
                ".gnupg",
                ".aws",
                ".kube",
                ".colima-ui",
                ".config/gcloud",
                ".docker",
                "Library/Keychains",
                "Library/LaunchAgents",
            ];
            for rel in SENSITIVE_HOME_DIRS {
                let forbidden = home_norm.join(rel);
                if resolved == forbidden || resolved.starts_with(&forbidden) {
                    return true;
                }
            }
        }
    }

    false
}

/// Validate a Docker `-v` or Colima `--mount` specification (blocks root, OS dirs,
/// runtime sockets, and sensitive user credential directories).
pub fn validate_bind_mount_spec(spec: &str) -> Result<(), String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.chars().any(|c| c.is_control()) {
        return Err(format!("Invalid mount specification: {:?}", spec));
    }

    // Extract the host path before the first ':' (for both `host:container[:opts]`
    // and Colima's `host[:w]`).
    let host_part = trimmed.split(':').next().unwrap_or("");
    if host_part.is_empty() {
        return Err(format!("Invalid mount specification: {:?}", spec));
    }

    // Named Docker volumes have no path separators or home-tilde prefix.
    let looks_like_host_path = host_part.starts_with('/')
        || host_part.starts_with('~')
        || host_part.starts_with('.')
        || host_part.contains('/');

    if looks_like_host_path && is_sensitive_host_path(std::path::Path::new(host_part)) {
        return Err(format!(
            "Mounting sensitive host path '{}' is not permitted",
            host_part
        ));
    }
    Ok(())
}

/// Whitelist of resource types allowed for deletion (Fix #5)
pub const K8S_DELETABLE_RESOURCES: &[&str] = &[
    "pods",
    "pod",
    "deployments",
    "deployment",
    "services",
    "service",
    "configmaps",
    "configmap",
    "secrets",
    "secret",
    "statefulsets",
    "statefulset",
    "daemonsets",
    "daemonset",
    "replicasets",
    "replicaset",
    "jobs",
    "job",
    "cronjobs",
    "cronjob",
    "ingresses",
    "ingress",
    "persistentvolumeclaims",
    "pvc",
    "endpoints",
    "serviceaccounts",
    "serviceaccount",
    "networkpolicies",
    "networkpolicy",
    "poddisruptionbudgets",
    "pdb",
    "horizontalpodautoscalers",
    "hpa",
];

/// Validate a Kubernetes resource name (namespace, pod, container, cluster, node).
/// Must be alphanumeric, hyphens, dots, underscores only, and must not start with
/// `-` (which kubectl/kind would interpret as an argv flag).
pub fn is_valid_k8s_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_')
}

/// Escape a string for embedding inside AppleScript double-quoted strings (Fix #3).
/// Escapes backslashes and double quotes to prevent injection.
pub fn escape_applescript(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Maximum profile name length. The lima instance name is `colima-{profile}`,
/// and that becomes a directory name and a hostname component.
const MAX_PROFILE_NAME_LEN: usize = 63;

/// Validate a Colima profile / instance name.
///
/// A profile name reaches two dangerous places: it is pushed into argv after
/// `--profile`, and it is joined into a filesystem path under `~/.colima`.
/// So the rules here are about *safety*, not about Colima compatibility:
///
///   - must start with an alphanumeric — this is what stops `-rf` being read as
///     a flag rather than a value, and stops `.`/`..` path tricks;
///   - allows `-`, `_`, `.` inside, because Colima accepts them today
///     (underscores are accepted by Colima and only break later, at Kubernetes
///     node registration — see abiosoft/colima#745). Rejecting them here would
///     break existing users' profiles to fix a problem that isn't ours.
///   - rejects `..` outright, path separators, control characters and
///     whitespace.
///
/// Empty is rejected; call sites that treat empty as "use the default profile"
/// should use [`ensure_valid_profile`] instead.
pub fn is_valid_profile_name(name: &str) -> bool {
    is_safe_cli_name(name, MAX_PROFILE_NAME_LEN)
}

/// Maximum length for docker/lima resource names (volumes, networks, VMs).
const MAX_RESOURCE_NAME_LEN: usize = 128;

/// Validate a docker or lima resource name (volume, network, VM instance).
///
/// Same hazard as a profile name: these are pushed into argv, so a value
/// starting with `-` is read as a flag. Note this is deliberately stricter than
/// [`is_valid_k8s_name`], which permits a leading dash and is used for values
/// that are not passed positionally.
pub fn is_valid_resource_name(name: &str) -> bool {
    is_safe_cli_name(name, MAX_RESOURCE_NAME_LEN)
}

/// Shared rule behind [`is_valid_profile_name`] and [`is_valid_resource_name`].
fn is_safe_cli_name(name: &str, max_len: usize) -> bool {
    if name.is_empty() || name.len() > max_len {
        return false;
    }
    // Leading character carries the argv- and path-injection risk.
    if !name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    if name.contains("..") {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// Call-site helper: validate a profile argument, accepting empty as "default".
///
/// Every command in `commands/colima.rs` treats an empty profile as the default
/// one, so folding that case in here keeps each call site to a single line and
/// removes the chance of getting the empty check wrong at one of them.
pub fn ensure_valid_profile(profile: &str) -> Result<(), String> {
    if profile.is_empty() || is_valid_profile_name(profile) {
        Ok(())
    } else {
        Err(format!(
            "Invalid profile name: {:?}. Use letters, digits, '-', '_' or '.', starting with a letter or digit.",
            profile
        ))
    }
}

/// Assert that `candidate` resolves inside `base`, defeating `..` traversal and
/// symlinks that point out of the tree.
///
/// Canonicalizes the *parent* of `candidate`, not `candidate` itself, so this
/// works for paths that do not exist yet (a file about to be written).
///
/// # Which base to pass
///
/// The base is a policy decision per operation, not a constant. Callers that
/// write to the host filesystem use:
///
/// | Operation | Base |
/// |---|---|
/// | `docker cp` container→host | The directory the user picked in the system dialog |
/// | `docker save` → TAR | The directory the user picked in the system dialog |
/// | `docker cp` host→container | No host-side confinement — it is a read. The *container* side is validated with [`is_valid_container_id`] and passed via `Command::args`, never interpolated into a shell |
///
/// Container-side paths deliberately do **not** go through this function: they
/// name a different filesystem, so canonicalizing them against a host directory
/// would be meaningless. Safety there comes from never invoking `sh -c`.
///
/// Note that [`contains_shell_injection`] is a metacharacter denylist for
/// user-typed exec commands. It is **not** a path guard and must not be
/// substituted for this function.
pub fn assert_path_within(base: &std::path::Path, candidate: &std::path::Path) -> Result<(), String> {
    let base = base
        .canonicalize()
        .map_err(|e| format!("Cannot resolve base directory {}: {}", base.display(), e))?;

    // Use `symlink_metadata` (lstat) instead of `exists()` (stat) so a dangling
    // symlink pointing outside `base` is rejected instead of falling through to
    // the non-existent-file branch.
    let resolved = match std::fs::symlink_metadata(candidate) {
        Ok(_) => candidate
            .canonicalize()
            .map_err(|e| format!("Cannot resolve path {}: {}", candidate.display(), e))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let parent = candidate
                .parent()
                .ok_or_else(|| format!("Path has no parent: {}", candidate.display()))?;
            let parent = parent
                .canonicalize()
                .map_err(|e| format!("Cannot resolve directory {}: {}", parent.display(), e))?;
            match candidate.file_name() {
                Some(name) => parent.join(name),
                None => parent,
            }
        }
        Err(e) => {
            return Err(format!("Cannot inspect path {}: {}", candidate.display(), e));
        }
    };

    if resolved.starts_with(&base) {
        Ok(())
    } else {
        Err(format!(
            "Path {} escapes {}",
            resolved.display(),
            base.display()
        ))
    }
}

/// Assert that `candidate`'s parent directory resolves inside `base`, while
/// permitting the leaf file itself to be a symlink to an external location
/// (e.g., a dotfiles-managed `colima.yaml` inside `~/.colima/<profile>/`).
///
/// Rejects `..` traversal and symlinked parent directories pointing outside `base`.
pub fn assert_parent_within(
    base: &std::path::Path,
    candidate: &std::path::Path,
) -> Result<(), String> {
    let base = base
        .canonicalize()
        .map_err(|e| format!("Cannot resolve base directory {}: {}", base.display(), e))?;
    let parent = candidate
        .parent()
        .ok_or_else(|| format!("Path has no parent: {}", candidate.display()))?;
    let parent = parent
        .canonicalize()
        .map_err(|e| format!("Cannot resolve directory {}: {}", parent.display(), e))?;

    if parent.starts_with(&base) {
        Ok(())
    } else {
        Err(format!(
            "Directory {} escapes {}",
            parent.display(),
            base.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_realistic_profile_names() {
        for name in ["default", "dev", "k8s-test", "my_profile", "colima.v2", "a", "test123"] {
            assert!(is_valid_profile_name(name), "should accept: {name}");
        }
    }

    #[test]
    fn rejects_argv_flag_injection() {
        // The live bug: a leading dash makes colima read the value as a flag.
        for name in ["-rf", "--profile", "-", "--"] {
            assert!(!is_valid_profile_name(name), "should reject: {name}");
        }
    }

    #[test]
    fn rejects_path_traversal() {
        for name in ["..", "../etc", "../../etc/passwd", "a/../..", ".hidden", "/abs", "a/b", "a\\b"] {
            assert!(!is_valid_profile_name(name), "should reject: {name}");
        }
    }

    #[test]
    fn rejects_control_and_whitespace() {
        for name in ["a\0b", "a b", " lead", "trail ", "a\tb", "a\nb"] {
            assert!(!is_valid_profile_name(name), "should reject: {name:?}");
        }
    }

    #[test]
    fn rejects_empty_and_overlong() {
        assert!(!is_valid_profile_name(""));
        assert!(!is_valid_profile_name(&"a".repeat(MAX_PROFILE_NAME_LEN + 1)));
        assert!(is_valid_profile_name(&"a".repeat(MAX_PROFILE_NAME_LEN)));
    }

    #[test]
    fn rejects_non_ascii_lookalikes() {
        // U+2010 HYPHEN and U+FF0D FULLWIDTH HYPHEN-MINUS look like '-'.
        assert!(!is_valid_profile_name("\u{2010}rf"));
        assert!(!is_valid_profile_name("caf\u{e9}"));
    }

    #[test]
    fn ensure_valid_profile_treats_empty_as_default() {
        assert!(ensure_valid_profile("").is_ok());
        assert!(ensure_valid_profile("default").is_ok());
        assert!(ensure_valid_profile("-rf").is_err());
    }

    #[test]
    fn assert_path_within_allows_child_and_blocks_escape() {
        let base = std::env::temp_dir().join("colima-ui-validation-test");
        std::fs::create_dir_all(&base).expect("temp dir");

        // A file that does not exist yet, directly under base: allowed.
        assert!(assert_path_within(&base, &base.join("child.yaml")).is_ok());

        // Same, one real directory deeper.
        let nested = base.join("nested");
        std::fs::create_dir_all(&nested).expect("nested dir");
        assert!(assert_path_within(&base, &nested.join("ok.yaml")).is_ok());

        // Traversal out of the tree: rejected.
        let escape = base.join("..").join("..").join("etc").join("passwd");
        assert!(assert_path_within(&base, &escape).is_err());

        // Unresolvable parent fails closed rather than being waved through.
        // Callers create the directory first; a missing one means we cannot
        // prove where the write would land, so we refuse.
        let missing_parent = base.join("does-not-exist").join("file.yaml");
        assert!(assert_path_within(&base, &missing_parent).is_err());

        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn k8s_name_rejects_empty_and_flag_injection() {
        assert!(!is_valid_k8s_name(""));
        assert!(!is_valid_k8s_name("-"));
        assert!(!is_valid_k8s_name("-n"));
        assert!(!is_valid_k8s_name("--all"));
        assert!(!is_valid_k8s_name("--force"));
        assert!(!is_valid_k8s_name("pod/name"));
        assert!(!is_valid_k8s_name("pod name"));

        assert!(is_valid_k8s_name("default"));
        assert!(is_valid_k8s_name("kube-system"));
        assert!(is_valid_k8s_name("my-pod-123"));
        assert!(is_valid_k8s_name("custom.crd.example.io"));
    }

    #[test]
    #[cfg(unix)]
    fn assert_path_within_rejects_dangling_symlink_escape() {
        let nonce = crate::path_util::random_hex_u64();
        let base = std::env::temp_dir().join(format!("cui-dangling-base-{nonce}"));
        let outside = std::env::temp_dir().join(format!("cui-dangling-out-{nonce}.txt"));
        std::fs::create_dir_all(&base).unwrap();
        let link = base.join("escape.yaml");
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        assert!(
            assert_path_within(&base, &link).is_err(),
            "dangling symlink escaping base must be rejected"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    #[cfg(unix)]
    fn assert_parent_within_allows_leaf_symlink_and_rejects_dir_symlink() {
        let nonce = crate::path_util::random_hex_u64();
        let base = std::env::temp_dir().join(format!("cui-parent-base-{nonce}"));
        let external = std::env::temp_dir().join(format!("cui-parent-ext-{nonce}"));
        let profile = base.join("default");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::create_dir_all(&external).unwrap();

        let target = external.join("colima.yaml");
        std::fs::write(&target, "cpu: 4\n").unwrap();
        let leaf_link = profile.join("colima.yaml");
        std::os::unix::fs::symlink(&target, &leaf_link).unwrap();

        // Leaf symlink inside real profile dir: allowed.
        assert!(assert_parent_within(&base, &leaf_link).is_ok());
        // Not-yet-created leaf inside real profile dir: allowed.
        assert!(assert_parent_within(&base, &profile.join("other.yaml")).is_ok());

        // Symlinked profile dir pointing outside base: rejected.
        let dir_link = base.join("escaped-profile");
        std::os::unix::fs::symlink(&external, &dir_link).unwrap();
        assert!(assert_parent_within(&base, &dir_link.join("colima.yaml")).is_err());

        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&external);
    }

    #[test]
    fn shell_injection_catches_pipes_newlines_and_redirects() {
        for bad in [
            "echo hi\nid",
            "echo hi\rid",
            "ls | sh",
            "ls & id",
            "cat < /etc/passwd",
            "echo x > /tmp/pwn",
            "id\0extra",
        ] {
            assert!(contains_shell_injection(bad), "must flag: {bad:?}");
        }
        assert!(!contains_shell_injection("ps aux"));
    }

    #[test]
    fn container_id_and_docker_extra_args_block_bypasses() {
        assert!(!is_valid_container_id("-u"));
        assert!(!is_valid_container_id("--privileged"));
        assert!(!is_valid_container_id("../evil"));
        assert!(is_valid_container_id("a1b2c3d4e5f6"));
        assert!(is_valid_container_id("my_app-1.prod"));

        let split_cap = vec!["--cap-add".to_string(), "SYS_ADMIN".to_string()];
        assert!(validate_docker_extra_args(&split_cap).is_err());

        let split_ipc = vec!["--ipc".to_string(), "host".to_string()];
        assert!(validate_docker_extra_args(&split_ipc).is_err());

        let short_vol = vec!["-v/:/mnt".to_string()];
        assert!(validate_docker_extra_args(&short_vol).is_err());

        let sec_opt = vec!["--security-opt=seccomp=unconfined".to_string()];
        assert!(validate_docker_extra_args(&sec_opt).is_err());

        let safe = vec!["--memory=512m".to_string(), "--restart=unless-stopped".to_string()];
        assert!(validate_docker_extra_args(&safe).is_ok());
    }

    #[test]
    fn bind_mount_validation_blocks_root_and_sensitive_dirs() {
        for bad in [
            "/:w",
            "//:/mnt",
            "/./:/mnt",
            "/etc:/host-etc",
            "/var/run/docker.sock:/var/run/docker.sock",
            "~/.ssh:/root/.ssh",
            "~/.colima-ui:/data",
        ] {
            assert!(validate_bind_mount_spec(bad).is_err(), "must reject mount: {bad}");
        }
        assert!(validate_bind_mount_spec("my_named_vol:/data").is_ok());
        assert!(validate_bind_mount_spec("/tmp/my-app-data:/data:ro").is_ok());
    }
}
