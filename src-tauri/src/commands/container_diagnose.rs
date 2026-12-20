//! Deterministic offline "Why Stopped" container diagnostics (< 5ms).
//!
//! Analyzes container exit state, runtime errors, and recent logs entirely
//! offline using deterministic pattern matching and secret redaction. No LLM or
//! network call is ever issued from this module.

use regex_lite::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// High-level root-cause classification for a stopped or failed container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiagnosisCause {
    MissingEnvVar,
    PortConflict,
    OomKilled,
    PlatformMismatch,
    PermissionDenied,
    ConfigSyntaxError,
    MissingCommand,
    DependencyUnreachable,
    DiskFull,
    Unknown,
}

/// Confidence in the deterministic classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiagnosisConfidence {
    High,
    Medium,
    Low,
}

/// Actionable 1-click remediation offered in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum QuickFixAction {
    AddEnvVar {
        key: String,
        generate_secret: bool,
        suggested_value: Option<String>,
    },
    RemapPort {
        container_port: u16,
        suggested_host_port: u16,
    },
    IncreaseMemory {
        current_hint: String,
    },
    SwitchPlatform {
        suggested_platform: String,
    },
    FixPermissions {
        path_hint: String,
    },
    ViewFullLogs,
    AskAiAgent,
}

/// Pure input snapshot used by [`diagnose_container_state`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerDiagnoseInput {
    #[serde(default)]
    pub container_id: String,
    #[serde(default)]
    pub container_name: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub exit_code: i64,
    #[serde(default)]
    pub oom_killed: bool,
    #[serde(default)]
    pub docker_error: String,
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub ports: Vec<String>,
    #[serde(default)]
    pub last_logs: String,
    #[serde(default)]
    pub platform: Option<String>,
}

/// Probability entry emitted by System-1 (`Query.gap.decide`, 0 output tokens).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S1TriageProb {
    pub key: String,
    pub probability: f32,
}

/// Optional calibrated System-1 classification enriching a stopped-container diagnosis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S1TriageSummary {
    pub category: String,
    pub confidence: f32,
    pub model: String,
    pub router: String,
    pub output_tokens: u64,
    pub probabilities: Vec<S1TriageProb>,
}

/// Diagnostic verdict returned to the UI, CLI, and HTTP API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoppedDiagnosis {
    pub container_id: String,
    pub image: String,
    pub cause: DiagnosisCause,
    pub confidence: DiagnosisConfidence,
    pub title: String,
    pub summary: String,
    pub evidence_line: Option<String>,
    pub exit_code: i64,
    pub quick_fixes: Vec<QuickFixAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s1_triage: Option<S1TriageSummary>,
}

static RE_ENV_NAMED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?:environment variable|env(?:ironment)? var(?:iable)?)\s+['"`]?([A-Z][A-Z0-9_]{1,63})['"`]?\s+(?:is required|must be set|is not set|not set|missing|empty)"#,
    )
    .expect("RE_ENV_NAMED is valid")
});

static RE_ENV_PREFIXED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?:missing|required)\s+environment variable[:\s]+['"`]?([A-Z][A-Z0-9_]{1,63})['"`]?"#,
    )
    .expect("RE_ENV_PREFIXED is valid")
});

static RE_ENV_SUBJECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"\b([A-Z][A-Z0-9_]{2,63})\s+(?:must be set|is required|is not set|cannot be empty)\b"#,
    )
    .expect("RE_ENV_SUBJECT is valid")
});

static RE_ENV_SHELL_PARAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\$\{?([A-Z][A-Z0-9_]{1,63})\}?:\s*(?:parameter )?(?:null or )?not set"#)
        .expect("RE_ENV_SHELL_PARAM is valid")
});

static RE_ENV_BARE_PARAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\b([A-Z][A-Z0-9_]{1,63}):\s*parameter null or not set"#)
        .expect("RE_ENV_BARE_PARAM is valid")
});

static RE_PORT_BIND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?:bind for\s+(?:\[?[0-9a-f.:*]+\]?:)?|listen\s+(?:tcp|udp)[46]?\s+(?:\[?[0-9a-f.:*]+\]?:)|port\s+)(\d{1,5})"#,
    )
    .expect("RE_PORT_BIND is valid")
});

static RE_PORT_COLON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:0\.0\.0\.0|127\.0\.0\.1|localhost|\[::\]):(\d{1,5})\b"#)
        .expect("RE_PORT_COLON is valid")
});

static RE_PATH_HINT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"['"](/[A-Za-z0-9_./-]+)['"]|(?:\s|^)(/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)+)"#)
        .expect("RE_PATH_HINT is valid")
});

static RE_MANIFEST_ARCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)no matching manifest for\s+(linux/[a-z0-9/_-]+)"#)
        .expect("RE_MANIFEST_ARCH is valid")
});

static RE_PLATFORM_PAIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)image's platform\s*\(([^)]+)\)\s*does not match the detected host platform\s*\(([^)]+)\)"#,
    )
    .expect("RE_PLATFORM_PAIR is valid")
});

/// Known required password/credential variables across common images.
const KNOWN_REQUIRED_ENV_VARS: &[&str] = &[
    "POSTGRES_PASSWORD",
    "MYSQL_ROOT_PASSWORD",
    "MARIADB_ROOT_PASSWORD",
    "MONGO_INITDB_ROOT_PASSWORD",
    "MINIO_ROOT_PASSWORD",
    "GF_SECURITY_ADMIN_PASSWORD",
    "OPENSEARCH_INITIAL_ADMIN_PASSWORD",
    "KC_BOOTSTRAP_ADMIN_PASSWORD",
    "KEYCLOAK_ADMIN_PASSWORD",
    "MEILI_MASTER_KEY",
];

/// Generate a 24-character CSPRNG alphanumeric secret.
pub fn generate_secure_secret() -> String {
    const CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    // Largest multiple of 62 <= 256 to eliminate modulo bias.
    const LIMIT: u8 = 248;
    let mut out = String::with_capacity(24);
    let mut buf = [0u8; 32];
    while out.len() < 24 {
        rand::fill(&mut buf);
        for &b in &buf {
            if b < LIMIT {
                out.push(CHARSET[(b as usize) % CHARSET.len()] as char);
                if out.len() == 24 {
                    break;
                }
            }
        }
    }
    out
}

/// Return true when an env var name looks like a credential or secret.
pub fn key_looks_secret(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    upper.contains("PASSWORD")
        || upper.contains("PASSWD")
        || upper.contains("PASSPHRASE")
        || upper.contains("SECRET")
        || upper.contains("TOKEN")
        || upper.contains("APIKEY")
        || upper.contains("CREDENTIAL")
        || upper == "KEY"
        || upper.ends_with("_KEY")
        || upper.contains("_KEY_")
}

/// Redact and truncate a single evidence line so secrets never escape to UI/logs.
fn sanitize_evidence(line: &str) -> String {
    let trimmed = line.trim();
    let bounded = if trimmed.len() > 400 {
        let mut end = 400;
        while !trimmed.is_char_boundary(end) && end > 0 {
            end -= 1;
        }
        format!("{}...", &trimmed[..end])
    } else {
        trimmed.to_string()
    };
    crate::redact::redact(&bounded)
}

struct LineEntry<'a> {
    raw: &'a str,
    lower: String,
}

/// Collect candidate lines from `docker_error` and the tail of `last_logs`,
/// pre-computing the lowercased line once so every detector stays allocation-free.
fn collect_candidate_lines(input: &ContainerDiagnoseInput) -> Vec<LineEntry<'_>> {
    let mut raw_lines: Vec<&str> = Vec::new();
    for l in input.docker_error.lines() {
        let t = l.trim();
        if !t.is_empty() {
            raw_lines.push(t);
        }
    }
    // Bounded tail scan ensures < 5ms latency even if callers pass huge logs.
    let mut tail_rev: Vec<&str> = input
        .last_logs
        .lines()
        .rev()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(120)
        .collect();
    tail_rev.reverse();
    raw_lines.extend(tail_rev);

    raw_lines
        .into_iter()
        .map(|raw| LineEntry {
            raw,
            lower: raw.to_ascii_lowercase(),
        })
        .collect()
}

fn find_matching_line<'a>(lines: &'a [LineEntry<'a>], needles: &[&str]) -> Option<&'a LineEntry<'a>> {
    lines
        .iter()
        .find(|entry| needles.iter().any(|n| entry.lower.contains(n)))
}

fn env_is_set(env: &[String], key: &str) -> bool {
    env.iter().any(|entry| {
        if let Some((k, v)) = entry.split_once('=') {
            k.trim() == key && !v.is_empty()
        } else {
            entry.trim() == key
        }
    })
}

fn detect_oom(input: &ContainerDiagnoseInput, lines: &[LineEntry<'_>]) -> Option<StoppedDiagnosis> {
    const OOM_LOG_MARKERS: &[&str] = &[
        "out of memory",
        "oom-killer",
        "oom_kill",
        "oomkilled",
        "memory cgroup out of memory",
        "cannot allocate memory",
        "java.lang.outofmemoryerror",
        "javascript heap out of memory",
        "fatal error: runtime: out of memory",
    ];

    let marker_line = find_matching_line(lines, OOM_LOG_MARKERS).map(|e| e.raw);
    let exit_137_killed = input.exit_code == 137
        && (marker_line.is_some()
            || find_matching_line(lines, &["killed", "oom"]).is_some());

    if !input.oom_killed && !exit_137_killed && marker_line.is_none() {
        return None;
    }

    let evidence = marker_line
        .map(sanitize_evidence)
        .or_else(|| Some(format!("State.OOMKilled = true (exit code {})", input.exit_code)));

    Some(StoppedDiagnosis {
        container_id: input.container_id.clone(),
        image: input.image.clone(),
        cause: DiagnosisCause::OomKilled,
        confidence: if input.oom_killed || exit_137_killed {
            DiagnosisConfidence::High
        } else {
            DiagnosisConfidence::Medium
        },
        title: "Container killed due to out-of-memory (OOM)".to_string(),
        summary: "The container exceeded its memory limit and was terminated by the kernel OOM killer. Increase the VM or container memory limit and restart.".to_string(),
        evidence_line: evidence,
        exit_code: input.exit_code,
        quick_fixes: vec![
            QuickFixAction::IncreaseMemory {
                current_hint: if input.exit_code == 137 {
                    "Exited 137 (SIGKILL / OOM)".to_string()
                } else {
                    "Out of memory".to_string()
                },
            },
            QuickFixAction::ViewFullLogs,
            QuickFixAction::AskAiAgent,
        ],
        s1_triage: None,
    })
}

fn suggest_free_port(port: u16) -> u16 {
    match port {
        80 => 8080,
        443 => 8443,
        p if p < 1024 => p.saturating_add(8000),
        u16::MAX => u16::MAX - 1,
        p => p + 1,
    }
}

fn resolve_port_pair(ports: &[String], matched_host_port: Option<u16>) -> (u16, u16) {
    if let Some(host_p) = matched_host_port {
        for spec in ports {
            let clean = spec.split('/').next().unwrap_or(spec);
            let parts: Vec<&str> = clean.split(':').collect();
            if parts.len() < 2 {
                continue;
            }
            let Ok(hp) = parts[parts.len() - 2].trim().parse::<u16>() else {
                continue;
            };
            let Ok(cp) = parts[parts.len() - 1].trim().parse::<u16>() else {
                continue;
            };
            if hp == host_p {
                return (cp, suggest_free_port(host_p));
            }
        }
        return (host_p, suggest_free_port(host_p));
    }

    for spec in ports {
        let clean = spec.split('/').next().unwrap_or(spec);
        let parts: Vec<&str> = clean.split(':').collect();
        if parts.len() < 2 {
            continue;
        }
        if let (Ok(hp), Ok(cp)) = (
            parts[parts.len() - 2].trim().parse::<u16>(),
            parts[parts.len() - 1].trim().parse::<u16>(),
        ) {
            return (cp, suggest_free_port(hp));
        }
    }

    (8080, 8081)
}

fn extract_port_from_line(line: &str) -> Option<u16> {
    for re in [&*RE_PORT_BIND, &*RE_PORT_COLON] {
        let parsed = re
            .captures(line)
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse::<u16>().ok())
            .filter(|&p| p > 0);
        if parsed.is_some() {
            return parsed;
        }
    }
    None
}

fn detect_port_conflict(
    input: &ContainerDiagnoseInput,
    lines: &[LineEntry<'_>],
) -> Option<StoppedDiagnosis> {
    const PORT_MARKERS: &[&str] = &[
        "address already in use",
        "port is already allocated",
        "ports are not available",
        "eaddrinuse",
    ];

    let matched = find_matching_line(lines, PORT_MARKERS)
        .or_else(|| {
            lines
                .iter()
                .find(|e| e.lower.contains("bind for ") && e.lower.contains("failed"))
        })?
        .raw;

    let extracted_port = extract_port_from_line(matched);
    let (container_port, suggested_host_port) = resolve_port_pair(&input.ports, extracted_port);
    let confidence = if extracted_port.is_some() {
        DiagnosisConfidence::High
    } else {
        DiagnosisConfidence::Medium
    };

    Some(StoppedDiagnosis {
        container_id: input.container_id.clone(),
        image: input.image.clone(),
        cause: DiagnosisCause::PortConflict,
        confidence,
        title: format!("Port conflict on host port {}", extracted_port.unwrap_or(container_port)),
        summary: format!(
            "Another process or container is already bound to port {}. Remap container port {} to host port {} and re-run.",
            extracted_port.unwrap_or(container_port),
            container_port,
            suggested_host_port
        ),
        evidence_line: Some(sanitize_evidence(matched)),
        exit_code: input.exit_code,
        quick_fixes: vec![
            QuickFixAction::RemapPort {
                container_port,
                suggested_host_port,
            },
            QuickFixAction::ViewFullLogs,
            QuickFixAction::AskAiAgent,
        ],
        s1_triage: None,
    })
}

fn detect_platform_mismatch(
    input: &ContainerDiagnoseInput,
    lines: &[LineEntry<'_>],
) -> Option<StoppedDiagnosis> {
    const PLATFORM_MARKERS: &[&str] = &[
        "exec format error",
        "no matching manifest",
        "the requested image's platform",
        "does not match the specified platform",
        "rosetta error",
    ];

    let matched = find_matching_line(lines, PLATFORM_MARKERS)?.raw;

    let suggested_platform = if let Some(caps) = RE_MANIFEST_ARCH.captures(matched) {
        let missing = caps[1].to_ascii_lowercase();
        if missing.contains("arm64") {
            "linux/amd64".to_string()
        } else {
            "linux/arm64".to_string()
        }
    } else if let Some(caps) = RE_PLATFORM_PAIR.captures(matched) {
        let host = caps[2].to_ascii_lowercase();
        if host.contains("arm64") || host.contains("aarch64") {
            "linux/arm64".to_string()
        } else {
            "linux/amd64".to_string()
        }
    } else if input
        .platform
        .as_deref()
        .is_some_and(|p| p.to_ascii_lowercase().contains("amd64"))
    {
        "linux/arm64".to_string()
    } else {
        "linux/amd64".to_string()
    };

    Some(StoppedDiagnosis {
        container_id: input.container_id.clone(),
        image: input.image.clone(),
        cause: DiagnosisCause::PlatformMismatch,
        confidence: DiagnosisConfidence::High,
        title: "CPU architecture / platform mismatch".to_string(),
        summary: format!(
            "The container image architecture does not match the host VM runtime. Try switching the platform to {}.",
            suggested_platform
        ),
        evidence_line: Some(sanitize_evidence(matched)),
        exit_code: input.exit_code,
        quick_fixes: vec![
            QuickFixAction::SwitchPlatform { suggested_platform },
            QuickFixAction::ViewFullLogs,
            QuickFixAction::AskAiAgent,
        ],
        s1_triage: None,
    })
}

fn detect_disk_full(input: &ContainerDiagnoseInput, lines: &[LineEntry<'_>]) -> Option<StoppedDiagnosis> {
    const DISK_MARKERS: &[&str] = &[
        "no space left on device",
        "enospc",
        "disk quota exceeded",
        "out of disk space",
    ];

    let matched = find_matching_line(lines, DISK_MARKERS)?.raw;

    Some(StoppedDiagnosis {
        container_id: input.container_id.clone(),
        image: input.image.clone(),
        cause: DiagnosisCause::DiskFull,
        confidence: DiagnosisConfidence::High,
        title: "No space left on disk".to_string(),
        summary: "The container or Colima VM disk is full. Prune unused images/volumes or increase the VM disk allocation.".to_string(),
        evidence_line: Some(sanitize_evidence(matched)),
        exit_code: input.exit_code,
        quick_fixes: vec![QuickFixAction::ViewFullLogs, QuickFixAction::AskAiAgent],
        s1_triage: None,
    })
}

fn contains_key_assignment(line: &str, key: &str) -> bool {
    line.match_indices(key)
        .any(|(idx, _)| line[idx + key.len()..].starts_with('='))
}

fn detect_missing_env_var(
    input: &ContainerDiagnoseInput,
    lines: &[LineEntry<'_>],
) -> Option<StoppedDiagnosis> {
    let mut matched_line: Option<&str> = None;
    let mut found_key: Option<String> = None;

    for entry in lines {
        let maybe_env_msg = entry.lower.contains("set")
            || entry.lower.contains("required")
            || entry.lower.contains("missing")
            || entry.lower.contains("empty");
        if !maybe_env_msg {
            continue;
        }
        for re in [
            &*RE_ENV_NAMED,
            &*RE_ENV_PREFIXED,
            &*RE_ENV_SUBJECT,
            &*RE_ENV_SHELL_PARAM,
            &*RE_ENV_BARE_PARAM,
        ] {
            if let Some(caps) = re.captures(entry.raw) {
                let candidate = &caps[1];
                if candidate
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                {
                    found_key = Some(candidate.to_string());
                    matched_line = Some(entry.raw);
                    break;
                }
            }
        }
        if found_key.is_some() {
            break;
        }
    }

    if found_key.is_none() {
        const ENV_PROBLEM_CONTEXT: &[&str] = &[
            "required",
            "not set",
            "unset",
            "must be set",
            "specify",
            "missing",
            "uninitialized",
            "not specified",
            "empty",
            "null",
            "validate credentials",
        ];
        for entry in lines {
            let has_context = ENV_PROBLEM_CONTEXT.iter().any(|c| entry.lower.contains(c));
            if !has_context {
                continue;
            }
            if let Some(&known) = KNOWN_REQUIRED_ENV_VARS.iter().find(|&&k| {
                entry.raw.contains(k)
                    && !contains_key_assignment(entry.raw, k)
                    && !env_is_set(&input.env, k)
            }) {
                found_key = Some(known.to_string());
                matched_line = Some(entry.raw);
                break;
            }
        }
    }

    if found_key.is_none() {
        let lower_image = input.image.to_ascii_lowercase();
        if let Some(entry) = find_matching_line(
            lines,
            &[
                "superuser password is not specified",
                "password option is not specified",
            ],
        ) {
            let inferred = if lower_image.contains("mariadb") {
                Some("MARIADB_ROOT_PASSWORD")
            } else if lower_image.contains("mysql") {
                Some("MYSQL_ROOT_PASSWORD")
            } else if lower_image.contains("postgres") {
                Some("POSTGRES_PASSWORD")
            } else {
                None
            };
            if let Some(key) = inferred {
                found_key = Some(key.to_string());
                matched_line = Some(entry.raw);
            }
        }
    }

    let key = found_key?;
    let generate_secret = key_looks_secret(&key);

    Some(StoppedDiagnosis {
        container_id: input.container_id.clone(),
        image: input.image.clone(),
        cause: DiagnosisCause::MissingEnvVar,
        confidence: DiagnosisConfidence::High,
        title: format!("Missing required environment variable {}", key),
        summary: if generate_secret {
            format!(
                "The image requires {} to initialize. Generate a secure secret and re-run the container.",
                key
            )
        } else {
            format!(
                "The container failed because {} is not configured. Provide a value for {} and re-run.",
                key, key
            )
        },
        evidence_line: matched_line.map(sanitize_evidence),
        exit_code: input.exit_code,
        quick_fixes: vec![
            QuickFixAction::AddEnvVar {
                key,
                generate_secret,
                suggested_value: None,
            },
            QuickFixAction::ViewFullLogs,
            QuickFixAction::AskAiAgent,
        ],
        s1_triage: None,
    })
}

fn detect_permission_denied(
    input: &ContainerDiagnoseInput,
    lines: &[LineEntry<'_>],
) -> Option<StoppedDiagnosis> {
    const PERM_MARKERS: &[&str] = &[
        "eacces",
        "permission denied",
        "operation not permitted",
        "eperm",
        "chown:",
    ];

    let matched = find_matching_line(lines, PERM_MARKERS)?.raw;
    let path_hint = RE_PATH_HINT
        .captures(matched)
        .and_then(|caps| caps.get(1).or_else(|| caps.get(2)))
        .map_or_else(String::new, |m| m.as_str().to_string());

    Some(StoppedDiagnosis {
        container_id: input.container_id.clone(),
        image: input.image.clone(),
        cause: DiagnosisCause::PermissionDenied,
        confidence: DiagnosisConfidence::High,
        title: "Permission denied inside container".to_string(),
        summary: if path_hint.is_empty() {
            "A file or volume operation was rejected due to insufficient permissions or UID/GID mismatch on a mounted volume.".to_string()
        } else {
            format!(
                "Access to {} was denied. Check host volume ownership or container user permissions.",
                path_hint
            )
        },
        evidence_line: Some(sanitize_evidence(matched)),
        exit_code: input.exit_code,
        quick_fixes: vec![
            QuickFixAction::FixPermissions { path_hint },
            QuickFixAction::ViewFullLogs,
            QuickFixAction::AskAiAgent,
        ],
        s1_triage: None,
    })
}

fn detect_config_syntax_error(
    input: &ContainerDiagnoseInput,
    lines: &[LineEntry<'_>],
) -> Option<StoppedDiagnosis> {
    const CONFIG_MARKERS: &[&str] = &[
        "nginx: [emerg]",
        "unknown directive",
        "unexpected end of json input",
        "invalid json",
        "json parse error",
        "yaml: line",
        "yaml: unmarshal",
        "mapping values are not allowed",
        "did not find expected",
        "invalid yaml",
        "yaml parse error",
        "toml parse error",
        "failed to parse config",
        "error parsing config",
        "invalid configuration",
        "syntax error in",
    ];

    let matched = find_matching_line(lines, CONFIG_MARKERS)
        .or_else(|| {
            lines.iter().find(|e| {
                (e.lower.contains("configuration file") && e.lower.contains("test failed"))
                    || (e.lower.contains("syntax error")
                        && (e.lower.contains(".conf")
                            || e.lower.contains(".yaml")
                            || e.lower.contains(".yml")
                            || e.lower.contains(".json")
                            || e.lower.contains(".toml")
                            || e.lower.contains("config")))
            })
        })?
        .raw;

    Some(StoppedDiagnosis {
        container_id: input.container_id.clone(),
        image: input.image.clone(),
        cause: DiagnosisCause::ConfigSyntaxError,
        confidence: DiagnosisConfidence::High,
        title: "Configuration file syntax error".to_string(),
        summary: "The application failed to parse its configuration file on startup. Check the highlighted line and mounted config files.".to_string(),
        evidence_line: Some(sanitize_evidence(matched)),
        exit_code: input.exit_code,
        quick_fixes: vec![QuickFixAction::ViewFullLogs, QuickFixAction::AskAiAgent],
        s1_triage: None,
    })
}

fn detect_missing_command(
    input: &ContainerDiagnoseInput,
    lines: &[LineEntry<'_>],
) -> Option<StoppedDiagnosis> {
    const EXEC_NOT_FOUND_MARKERS: &[&str] = &[
        "executable file not found",
        "command not found",
        ": not found",
        "no such file or directory",
        "can't execute",
    ];

    let matched = find_matching_line(lines, EXEC_NOT_FOUND_MARKERS);
    let is_exec_error = matched.is_some_and(|e| {
        !e.lower.contains("no such file or directory")
            || e.lower.contains("exec")
            || e.lower.contains("entrypoint")
            || e.lower.contains("runc")
            || input.exit_code == 127
    });

    if input.exit_code != 127 && !is_exec_error {
        return None;
    }

    let evidence = matched
        .map(|e| sanitize_evidence(e.raw))
        .or_else(|| Some("Process exited with code 127 (command not found)".to_string()));

    Some(StoppedDiagnosis {
        container_id: input.container_id.clone(),
        image: input.image.clone(),
        cause: DiagnosisCause::MissingCommand,
        confidence: if input.exit_code == 127 || matched.is_some() {
            DiagnosisConfidence::High
        } else {
            DiagnosisConfidence::Medium
        },
        title: "Missing binary or entrypoint command".to_string(),
        summary: "The specified entrypoint or command binary could not be found inside the image (exit 127).".to_string(),
        evidence_line: evidence,
        exit_code: input.exit_code,
        quick_fixes: vec![QuickFixAction::ViewFullLogs, QuickFixAction::AskAiAgent],
        s1_triage: None,
    })
}

fn detect_dependency_unreachable(
    input: &ContainerDiagnoseInput,
    lines: &[LineEntry<'_>],
) -> Option<StoppedDiagnosis> {
    const DEP_MARKERS: &[&str] = &[
        "econnrefused",
        "connection refused",
        "could not translate host name",
        "name or service not known",
        "temporary failure in name resolution",
        "getaddrinfo enotfound",
        "could not connect to server",
        "is the server running on host",
        "no such host",
        "etimedout",
    ];

    let matched = find_matching_line(lines, DEP_MARKERS)?.raw;

    Some(StoppedDiagnosis {
        container_id: input.container_id.clone(),
        image: input.image.clone(),
        cause: DiagnosisCause::DependencyUnreachable,
        confidence: DiagnosisConfidence::High,
        title: "Upstream service or database unreachable".to_string(),
        summary: "The container could not reach a required dependency host or database port. Verify dependent services are running on the same Docker network.".to_string(),
        evidence_line: Some(sanitize_evidence(matched)),
        exit_code: input.exit_code,
        quick_fixes: vec![QuickFixAction::ViewFullLogs, QuickFixAction::AskAiAgent],
        s1_triage: None,
    })
}

/// Pure, deterministic, `< 5ms` offline diagnosis of a stopped container.
pub fn diagnose_container_state(input: &ContainerDiagnoseInput) -> StoppedDiagnosis {
    let lines = collect_candidate_lines(input);

    // Order is load-bearing: OOM, port conflicts, platform mismatches, and disk
    // exhaustion have sharp runtime/OS signatures that should win before broader
    // log checks like missing commands or generic errors.
    if let Some(d) = detect_oom(input, &lines) {
        return d;
    }
    if let Some(d) = detect_port_conflict(input, &lines) {
        return d;
    }
    if let Some(d) = detect_platform_mismatch(input, &lines) {
        return d;
    }
    if let Some(d) = detect_disk_full(input, &lines) {
        return d;
    }
    if let Some(d) = detect_missing_env_var(input, &lines) {
        return d;
    }
    if let Some(d) = detect_permission_denied(input, &lines) {
        return d;
    }
    if let Some(d) = detect_config_syntax_error(input, &lines) {
        return d;
    }
    if let Some(d) = detect_missing_command(input, &lines) {
        return d;
    }
    if let Some(d) = detect_dependency_unreachable(input, &lines) {
        return d;
    }

    let fallback_line = lines
        .iter()
        .rev()
        .find(|e| {
            e.lower.contains("error") || e.lower.contains("fatal") || e.lower.contains("panic")
        })
        .or_else(|| lines.last())
        .map(|e| sanitize_evidence(e.raw));

    StoppedDiagnosis {
        container_id: input.container_id.clone(),
        image: input.image.clone(),
        cause: DiagnosisCause::Unknown,
        confidence: DiagnosisConfidence::Low,
        title: if input.exit_code != 0 {
            format!("Container exited with code {}", input.exit_code)
        } else {
            "Container stopped".to_string()
        },
        summary: "No deterministic failure signature matched automatically. Inspect the full logs or ask the AI agent for deeper analysis.".to_string(),
        evidence_line: fallback_line,
        exit_code: input.exit_code,
        quick_fixes: vec![QuickFixAction::ViewFullLogs, QuickFixAction::AskAiAgent],
        s1_triage: None,
    }
}

/// Parse `docker inspect -- <id>` JSON array into [`ContainerDiagnoseInput`].
pub fn parse_inspect_to_input(
    container_id: &str,
    inspect_json: &str,
    last_logs: String,
) -> Result<ContainerDiagnoseInput, String> {
    let val: serde_json::Value = serde_json::from_str(inspect_json)
        .map_err(|e| format!("Failed to parse docker inspect output: {}", e))?;
    let obj = val
        .as_array()
        .and_then(|arr| arr.first())
        .unwrap_or(&val);

    let state = obj.get("State").unwrap_or(&serde_json::Value::Null);
    let config = obj.get("Config").unwrap_or(&serde_json::Value::Null);
    let host_config = obj.get("HostConfig").unwrap_or(&serde_json::Value::Null);

    let resolved_id = obj
        .get("Id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(container_id)
        .to_string();
    let container_name = obj
        .get("Name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim_start_matches('/')
        .to_string();
    let image = config
        .get("Image")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let exit_code = state.get("ExitCode").and_then(|v| v.as_i64()).unwrap_or(0);
    let oom_killed = state
        .get("OOMKilled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let docker_error = state
        .get("Error")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let env = config
        .get("Env")
        .and_then(|v| v.as_array())
        .map_or_else(Vec::new, |arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(String::from))
                .collect()
        });

    let mut ports = Vec::new();
    if let Some(bindings) = host_config
        .get("PortBindings")
        .and_then(|v| v.as_object())
    {
        for (c_port, entries) in bindings {
            let c_clean = c_port.split('/').next().unwrap_or(c_port);
            let Some(arr) = entries.as_array() else {
                continue;
            };
            for entry in arr {
                if let Some(hp) = entry
                    .get("HostPort")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    ports.push(format!("{}:{}", hp, c_clean));
                }
            }
        }
    }

    let platform = obj
        .get("Platform")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from);

    Ok(ContainerDiagnoseInput {
        container_id: resolved_id,
        container_name,
        image,
        exit_code,
        oom_killed,
        docker_error,
        env,
        ports,
        last_logs,
        platform,
    })
}

/// Inspect a stopped container and return an offline deterministic diagnosis.
#[tauri::command]
pub async fn diagnose_stopped_container(container_id: String) -> Result<StoppedDiagnosis, String> {
    if !crate::validation::is_valid_container_id(&container_id) {
        return Err("Invalid container ID format".to_string());
    }

    let inspect_fut = crate::commands::runtime::run(
        vec!["inspect".into(), "--".into(), container_id.clone()],
        crate::commands::runtime::DEFAULT_TIMEOUT,
    );
    let logs_fut = crate::commands::runtime::run(
        vec![
            "logs".into(),
            "--tail".into(),
            "60".into(),
            "--".into(),
            container_id.clone(),
        ],
        crate::commands::runtime::DEFAULT_TIMEOUT,
    );

    let (inspect_res, logs_res) = tokio::join!(inspect_fut, logs_fut);

    let inspect_out = inspect_res?;
    if !inspect_out.status.success() {
        return Err(format!(
            "docker inspect failed: {}",
            String::from_utf8_lossy(&inspect_out.stderr).trim()
        ));
    }

    let last_logs = match logs_res {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            if stdout.is_empty() {
                stderr.to_string()
            } else if stderr.is_empty() {
                stdout.to_string()
            } else {
                format!("{}\n{}", stdout, stderr)
            }
        }
        _ => String::new(),
    };

    let inspect_json = String::from_utf8_lossy(&inspect_out.stdout);
    let input = parse_inspect_to_input(&container_id, &inspect_json, last_logs)?;
    let mut diag = diagnose_container_state(&input);
    attach_s1_triage(&input, &mut diag).await;
    Ok(diag)
}

async fn attach_s1_triage(input: &ContainerDiagnoseInput, diag: &mut StoppedDiagnosis) {
    let Ok(gw) = crate::gap::active_gateway().await else {
        return;
    };
    let tail: String = input
        .last_logs
        .lines()
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .take(1200)
        .collect();
    let state_json = serde_json::json!({
        "exitCode": input.exit_code,
        "oomKilled": input.oom_killed,
        "dockerError": input.docker_error.chars().take(400).collect::<String>(),
        "ruleCategory": format!("{:?}", diag.cause),
        "logTail": tail,
    });
    let Ok(state_jcs) = serde_json::to_string(&state_json) else {
        return;
    };
    let req = gap_core::decision::DecideBatchRequest {
        state_jcs,
        questions: vec![gap_core::decision::DecisionQuestionInput {
            key: "root_cause".to_owned(),
            kind: gap_core::decision::DecisionQuestionKind::Choice,
            instructions: "Classify the primary root cause of this stopped container.".to_owned(),
            criteria: vec![
                gap_core::decision::DecisionCriterionInput {
                    key: "oom_killed".to_owned(),
                    description: "Killed due to out-of-memory, exit 137, SIGKILL, or OOM killer".to_owned(),
                },
                gap_core::decision::DecisionCriterionInput {
                    key: "port_conflict".to_owned(),
                    description: "Host port already allocated or address already in use".to_owned(),
                },
                gap_core::decision::DecisionCriterionInput {
                    key: "config_error".to_owned(),
                    description: "Missing env var, syntax error, invalid config, or permission denied".to_owned(),
                },
                gap_core::decision::DecisionCriterionInput {
                    key: "dependency_failure".to_owned(),
                    description: "Database, upstream service, or network endpoint unreachable".to_owned(),
                },
                gap_core::decision::DecisionCriterionInput {
                    key: "crash_loop".to_owned(),
                    description: "Non-zero exit crash or missing entrypoint binary".to_owned(),
                },
                gap_core::decision::DecisionCriterionInput {
                    key: "graceful_exit".to_owned(),
                    description: "Clean exit code 0 stop without runtime failure".to_owned(),
                },
            ],
        }],
    };
    let Ok(Ok(batch)) = tokio::time::timeout(
        std::time::Duration::from_millis(250),
        gw.decide_local(req),
    )
    .await
    else {
        return;
    };
    if batch.status != gap_core::decision::DecisionStatus::Completed || batch.output_tokens != 0 {
        return;
    }
    let Some(ans) = batch.answers.first() else {
        return;
    };
    let Some(category) = ans.choice.clone() else {
        return;
    };
    diag.s1_triage = Some(S1TriageSummary {
        category,
        confidence: ans.confidence,
        model: batch.model,
        router: batch.router,
        output_tokens: batch.output_tokens,
        probabilities: ans
            .probabilities
            .iter()
            .map(|p| S1TriageProb {
                key: p.key.clone(),
                probability: p.probability,
            })
            .collect(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_input() -> ContainerDiagnoseInput {
        ContainerDiagnoseInput {
            container_id: "abc123def456".to_string(),
            container_name: "test-svc".to_string(),
            image: "alpine:3.19".to_string(),
            exit_code: 1,
            ..Default::default()
        }
    }

    #[test]
    fn diagnoses_missing_postgres_password() {
        let input = ContainerDiagnoseInput {
            image: "postgres:16".to_string(),
            last_logs: "Error: Database is uninitialized and superuser password is not specified.\nYou must specify POSTGRES_PASSWORD to a non-empty value for the superuser.".to_string(),
            ..base_input()
        };
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::MissingEnvVar);
        assert_eq!(d.confidence, DiagnosisConfidence::High);
        assert!(matches!(
            d.quick_fixes.first(),
            Some(QuickFixAction::AddEnvVar {
                key,
                generate_secret: true,
                ..
            }) if key == "POSTGRES_PASSWORD"
        ));
    }

    #[test]
    fn diagnoses_generic_missing_env_var_variants() {
        for (log, expected_key, expected_secret) in [
            ("FATAL: environment variable API_TOKEN is required", "API_TOKEN", true),
            ("APP_MODE must be set before starting", "APP_MODE", false),
            ("/entrypoint.sh: line 12: MINIO_ROOT_PASSWORD: parameter null or not set", "MINIO_ROOT_PASSWORD", true),
            ("MYSQL_ROOT_PASSWORD is not set", "MYSQL_ROOT_PASSWORD", true),
            ("MARIADB_ROOT_PASSWORD is not set", "MARIADB_ROOT_PASSWORD", true),
            ("MONGO_INITDB_ROOT_PASSWORD must be set", "MONGO_INITDB_ROOT_PASSWORD", true),
            ("GF_SECURITY_ADMIN_PASSWORD must be set", "GF_SECURITY_ADMIN_PASSWORD", true),
        ] {
            let input = ContainerDiagnoseInput {
                last_logs: log.to_string(),
                ..base_input()
            };
            let d = diagnose_container_state(&input);
            assert_eq!(d.cause, DiagnosisCause::MissingEnvVar, "failed on: {log}");
            assert!(
                matches!(
                    d.quick_fixes.first(),
                    Some(QuickFixAction::AddEnvVar { key, generate_secret, .. })
                        if key == expected_key && *generate_secret == expected_secret
                ),
                "unexpected fix for {log}: {:?}",
                d.quick_fixes
            );
        }
    }

    #[test]
    fn diagnoses_port_conflict_and_remaps_host_port() {
        let input = ContainerDiagnoseInput {
            exit_code: 128,
            docker_error: "driver failed programming external connectivity on endpoint db: Bind for 0.0.0.0:5432 failed: port is already allocated".to_string(),
            ports: vec!["5432:5432".to_string()],
            ..base_input()
        };
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::PortConflict);
        assert_eq!(d.confidence, DiagnosisConfidence::High);
        assert!(matches!(
            d.quick_fixes.first(),
            Some(QuickFixAction::RemapPort {
                container_port: 5432,
                suggested_host_port: 5433
            })
        ));
    }

    #[test]
    fn diagnoses_port_conflict_address_already_in_use_with_mapped_container_port() {
        let input = ContainerDiagnoseInput {
            last_logs: "listen tcp :8080: bind: address already in use".to_string(),
            ports: vec!["8080:80".to_string()],
            ..base_input()
        };
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::PortConflict);
        assert!(matches!(
            d.quick_fixes.first(),
            Some(QuickFixAction::RemapPort {
                container_port: 80,
                suggested_host_port: 8081
            })
        ));
    }

    #[test]
    fn diagnoses_oom_killed_flag_and_137_markers() {
        let input_flag = ContainerDiagnoseInput {
            exit_code: 137,
            oom_killed: true,
            ..base_input()
        };
        let d1 = diagnose_container_state(&input_flag);
        assert_eq!(d1.cause, DiagnosisCause::OomKilled);
        assert_eq!(d1.confidence, DiagnosisConfidence::High);
        assert!(matches!(
            d1.quick_fixes.first(),
            Some(QuickFixAction::IncreaseMemory { .. })
        ));

        let input_logs = ContainerDiagnoseInput {
            exit_code: 137,
            oom_killed: false,
            last_logs: "Memory cgroup out of memory: Killed process 42 (java)".to_string(),
            ..base_input()
        };
        let d2 = diagnose_container_state(&input_logs);
        assert_eq!(d2.cause, DiagnosisCause::OomKilled);
        assert_eq!(d2.confidence, DiagnosisConfidence::High);
    }

    #[test]
    fn diagnoses_platform_mismatch() {
        let input = ContainerDiagnoseInput {
            exit_code: 1,
            docker_error: "exec /usr/local/bin/entrypoint.sh: exec format error".to_string(),
            platform: Some("linux/amd64".to_string()),
            ..base_input()
        };
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::PlatformMismatch);
        assert!(matches!(
            d.quick_fixes.first(),
            Some(QuickFixAction::SwitchPlatform { suggested_platform }) if suggested_platform == "linux/arm64"
        ));

        let manifest_input = ContainerDiagnoseInput {
            docker_error: "no matching manifest for linux/arm64/v8 in the manifest list entries".to_string(),
            ..base_input()
        };
        let d2 = diagnose_container_state(&manifest_input);
        assert_eq!(d2.cause, DiagnosisCause::PlatformMismatch);
        assert!(matches!(
            d2.quick_fixes.first(),
            Some(QuickFixAction::SwitchPlatform { suggested_platform }) if suggested_platform == "linux/amd64"
        ));
    }

    #[test]
    fn diagnoses_permission_denied_with_path_hint() {
        let input = ContainerDiagnoseInput {
            last_logs: "chown: changing ownership of '/var/lib/postgresql/data': Operation not permitted".to_string(),
            ..base_input()
        };
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::PermissionDenied);
        assert!(matches!(
            d.quick_fixes.first(),
            Some(QuickFixAction::FixPermissions { path_hint }) if path_hint == "/var/lib/postgresql/data"
        ));
    }

    #[test]
    fn diagnoses_config_syntax_error() {
        let input = ContainerDiagnoseInput {
            image: "nginx:1.27".to_string(),
            last_logs: "nginx: [emerg] unknown directive \"serve_name\" in /etc/nginx/conf.d/default.conf:3".to_string(),
            ..base_input()
        };
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::ConfigSyntaxError);
        assert_eq!(d.confidence, DiagnosisConfidence::High);
    }

    #[test]
    fn diagnoses_missing_command() {
        let input = ContainerDiagnoseInput {
            exit_code: 127,
            last_logs: "sh: 1: uvicorn: not found".to_string(),
            ..base_input()
        };
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::MissingCommand);
        assert_eq!(d.confidence, DiagnosisConfidence::High);
    }

    #[test]
    fn diagnoses_dependency_unreachable() {
        let input = ContainerDiagnoseInput {
            last_logs: "Error: connect ECONNREFUSED 172.17.0.2:5432".to_string(),
            ..base_input()
        };
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::DependencyUnreachable);
        assert_eq!(d.confidence, DiagnosisConfidence::High);
    }

    #[test]
    fn diagnoses_disk_full() {
        let input = ContainerDiagnoseInput {
            last_logs: "OSError: [Errno 28] No space left on device".to_string(),
            ..base_input()
        };
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::DiskFull);
        assert_eq!(d.confidence, DiagnosisConfidence::High);
    }

    #[test]
    fn diagnoses_unknown_fallback() {
        let input = ContainerDiagnoseInput {
            exit_code: 42,
            last_logs: "Custom worker exited cleanly after signal".to_string(),
            ..base_input()
        };
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::Unknown);
        assert_eq!(d.confidence, DiagnosisConfidence::Low);
        assert!(d.quick_fixes.contains(&QuickFixAction::ViewFullLogs));
        assert!(d.quick_fixes.contains(&QuickFixAction::AskAiAgent));
    }

    #[test]
    fn redacts_secrets_in_evidence_line() {
        let input = ContainerDiagnoseInput {
            last_logs: "FATAL: connection refused to postgres://admin:hunter2_secret@db.internal:5432/prod POSTGRES_PASSWORD=my_secret_pw".to_string(),
            ..base_input()
        };
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::DependencyUnreachable);
        let evidence = d.evidence_line.expect("evidence line must be present");
        assert!(!evidence.contains("hunter2_secret"), "URL password leaked: {evidence}");
        assert!(!evidence.contains("my_secret_pw"), "ENV password leaked: {evidence}");
        assert!(evidence.contains("<redacted>"));
    }

    #[tokio::test]
    async fn rejects_invalid_container_ids() {
        for bad in ["", "-u", "--privileged", "../etc/passwd", "foo bar"] {
            let res = diagnose_stopped_container(bad.to_string()).await;
            assert!(res.is_err(), "expected rejection for {bad:?}");
        }
    }

    #[test]
    fn diagnoses_within_five_milliseconds() {
        let mut lines = String::new();
        for i in 0..60 {
            lines.push_str(&format!(
                "2026-12-06T12:00:{:02}Z INFO worker step={} status=ok\n",
                i % 60,
                i
            ));
        }
        lines.push_str("2026-12-06T12:01:00Z ERROR Bind for 0.0.0.0:8080 failed: address already in use\n");

        let input = ContainerDiagnoseInput {
            image: "nginx:latest".to_string(),
            exit_code: 1,
            ports: vec!["8080:80".to_string()],
            last_logs: lines,
            ..base_input()
        };

        // Warm once so LazyLock regex compilation does not skew steady-state
        // measurement, then record 20 samples and assert median (p50) < 5ms so
        // OS scheduler preemption during 700+ parallel debug tests does not flake.
        let _ = diagnose_container_state(&input);
        let mut samples = Vec::with_capacity(20);
        for _ in 0..20 {
            let t0 = std::time::Instant::now();
            let d = diagnose_container_state(&input);
            samples.push(t0.elapsed());
            assert_eq!(d.cause, DiagnosisCause::PortConflict);
        }
        samples.sort();
        let p50 = samples[samples.len() / 2];
        assert!(
            p50 < std::time::Duration::from_millis(5),
            "median diagnosis latency {:?} (>= 5ms; min={:?}, max={:?})",
            p50,
            samples[0],
            samples[samples.len() - 1]
        );
    }

    #[test]
    fn generates_24_char_alphanumeric_secrets() {
        let s1 = generate_secure_secret();
        let s2 = generate_secure_secret();
        assert_eq!(s1.len(), 24);
        assert_eq!(s2.len(), 24);
        assert!(s1.chars().all(|c| c.is_ascii_alphanumeric()));
        assert!(s2.chars().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(s1, s2);
    }

    #[test]
    fn parses_docker_inspect_json() {
        let json = r#"[{
            "Id": "abcdef123456",
            "Name": "/my-pg",
            "Platform": "linux/amd64",
            "State": {
                "ExitCode": 137,
                "OOMKilled": true,
                "Error": "Killed"
            },
            "Config": {
                "Image": "postgres:16",
                "Env": ["POSTGRES_USER=app", "PATH=/usr/bin"]
            },
            "HostConfig": {
                "PortBindings": {
                    "5432/tcp": [{ "HostIp": "0.0.0.0", "HostPort": "5432" }]
                }
            }
        }]"#;

        let input = parse_inspect_to_input("abcdef123456", json, "out of memory".into()).unwrap();
        assert_eq!(input.container_name, "my-pg");
        assert_eq!(input.image, "postgres:16");
        assert_eq!(input.exit_code, 137);
        assert!(input.oom_killed);
        assert_eq!(input.ports, vec!["5432:5432".to_string()]);
        let d = diagnose_container_state(&input);
        assert_eq!(d.cause, DiagnosisCause::OomKilled);
    }
}
