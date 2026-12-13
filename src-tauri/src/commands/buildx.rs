//! Docker Buildx multi-platform builder management (`Podbag P1`).
//!
//! All commands invoke `docker buildx ...` via fixed argv without shell
//! interpolation, strictly validate builder names, driver allowlists, and
//! OCI platform triplets, and refuse removal of protected default builders.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::runtime;
use crate::redact::redact;
use crate::validation::is_valid_resource_name;

const ALLOWED_DRIVERS: &[&str] = &["docker-container", "docker", "kubernetes", "remote"];
const PROTECTED_BUILDERS: &[&str] = &["default", "desktop-linux", "colima"];
const MAX_PLATFORMS: usize = 12;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuildxNodeInfo {
    pub name: String,
    pub endpoint: String,
    pub status: String,
    pub buildkit_version: String,
    pub platforms: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuildxBuilderInfo {
    pub name: String,
    pub driver: String,
    pub endpoint: String,
    pub status: String,
    pub is_default: bool,
    pub platforms: Vec<String>,
    pub nodes: Vec<BuildxNodeInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuildxInspectReport {
    pub name: String,
    pub driver: String,
    pub status: String,
    pub platforms: Vec<String>,
    pub raw: String,
}

/// Validate a Docker Buildx builder instance name.
pub fn validate_builder_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || trimmed.starts_with('-')
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
        || !is_valid_resource_name(trimmed)
    {
        return Err(format!("Invalid Buildx builder name: {:?}", raw));
    }
    Ok(trimmed.to_owned())
}

/// Validate a Buildx builder driver against the supported driver allowlist.
pub fn validate_builder_driver(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if ALLOWED_DRIVERS.contains(&trimmed) {
        Ok(trimmed.to_owned())
    } else {
        Err(format!(
            "Unsupported Buildx driver {:?}. Allowed: {}",
            raw,
            ALLOWED_DRIVERS.join(", ")
        ))
    }
}

/// Validate OCI platform triplets (e.g. `linux/amd64`, `linux/arm64`, `linux/arm/v7`).
pub fn validate_platforms(raw: &[String]) -> Result<Vec<String>, String> {
    if raw.len() > MAX_PLATFORMS {
        return Err(format!(
            "Too many target platforms (max {MAX_PLATFORMS})"
        ));
    }
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty()
            || trimmed.len() > 64
            || trimmed.starts_with('-')
            || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(format!("Invalid Buildx platform: {:?}", item));
        }
        let segs: Vec<&str> = trimmed.split('/').collect();
        if !(2..=3).contains(&segs.len())
            || segs.iter().any(|seg| {
                seg.is_empty()
                    || !seg
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            })
        {
            return Err(format!(
                "Invalid Buildx platform {:?}; expected os/arch[/variant] (e.g. linux/arm64)",
                item
            ));
        }
        if !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    Ok(out)
}

fn collect_unique_platforms(nodes: &[BuildxNodeInfo]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for node in nodes {
        for plat in &node.platforms {
            if seen.insert(plat.clone()) {
                out.push(plat.clone());
            }
        }
    }
    out
}

fn split_platforms_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().trim_end_matches('*').trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_node_json(node: &Value) -> BuildxNodeInfo {
    let platforms_val = node.get("Platforms").or_else(|| node.get("platforms"));
    let platforms = match platforms_val {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| {
                v.as_str()
                    .map(str::trim)
                    .or_else(|| {
                        v.get("OS").and_then(Value::as_str).map(|_| "").or(None)
                    })
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        let os = v.get("OS").or_else(|| v.get("os")).and_then(Value::as_str)?;
                        let arch = v
                            .get("Architecture")
                            .or_else(|| v.get("architecture"))
                            .and_then(Value::as_str)?;
                        let variant = v
                            .get("Variant")
                            .or_else(|| v.get("variant"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if variant.is_empty() {
                            Some(format!("{os}/{arch}"))
                        } else {
                            Some(format!("{os}/{arch}/{variant}"))
                        }
                    })
            })
            .collect(),
        Some(Value::String(s)) => split_platforms_csv(s),
        _ => Vec::new(),
    };

    BuildxNodeInfo {
        name: node
            .get("Name")
            .or_else(|| node.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned(),
        endpoint: node
            .get("Endpoint")
            .or_else(|| node.get("endpoint"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned(),
        status: node
            .get("Status")
            .or_else(|| node.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned(),
        buildkit_version: node
            .get("Buildkit")
            .or_else(|| node.get("Version"))
            .or_else(|| node.get("buildkit"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned(),
        platforms,
    }
}

/// Parse NDJSON / JSON array output emitted by `docker buildx ls --format json`.
pub fn parse_buildx_ls_json(stdout: &str) -> Result<Vec<BuildxBuilderInfo>, String> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let mut raw_builders: Vec<Value> = Vec::new();
    if trimmed.starts_with('[') {
        raw_builders = serde_json::from_str::<Vec<Value>>(trimmed)
            .map_err(|e| format!("Failed parsing buildx JSON array: {e}"))?;
    } else {
        for line in trimmed.lines() {
            let l = line.trim();
            if l.is_empty() {
                continue;
            }
            let item = serde_json::from_str::<Value>(l)
                .map_err(|e| format!("Failed parsing buildx NDJSON line: {e}"))?;
            raw_builders.push(item);
        }
    }

    let mut builders = Vec::with_capacity(raw_builders.len());
    for entry in raw_builders {
        let raw_name = entry
            .get("Name")
            .or_else(|| entry.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let is_default = entry
            .get("Current")
            .or_else(|| entry.get("Default"))
            .or_else(|| entry.get("default"))
            .and_then(Value::as_bool)
            .unwrap_or_else(|| raw_name.ends_with('*'));
        let name = raw_name.trim_end_matches('*').trim().to_owned();
        if name.is_empty() {
            continue;
        }
        let driver = entry
            .get("Driver")
            .or_else(|| entry.get("driver"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let nodes: Vec<BuildxNodeInfo> = entry
            .get("Nodes")
            .or_else(|| entry.get("nodes"))
            .and_then(Value::as_array)
            .map_or_default(|arr| arr.iter().map(parse_node_json).collect());

        let status = entry
            .get("Status")
            .or_else(|| entry.get("status"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(
                || {
                    nodes
                        .iter()
                        .find(|n| !n.status.is_empty())
                        .map_or_default(|n| n.status.clone())
                },
                str::to_owned,
            );
        let endpoint = nodes
            .first()
            .map_or_default(|n| n.endpoint.clone());
        let platforms = collect_unique_platforms(&nodes);

        builders.push(BuildxBuilderInfo {
            name,
            driver,
            endpoint,
            status,
            is_default,
            platforms,
            nodes,
        });
    }

    Ok(builders)
}

/// Fallback parser for `docker buildx ls` tabular text output.
pub fn parse_buildx_ls_text(stdout: &str) -> Vec<BuildxBuilderInfo> {
    let mut builders: Vec<BuildxBuilderInfo> = Vec::new();
    let mut current: Option<BuildxBuilderInfo> = None;

    for line in stdout.lines() {
        let trimmed_end = line.trim_end();
        if trimmed_end.trim().is_empty() {
            continue;
        }
        let upper = trimmed_end.trim().to_ascii_uppercase();
        if upper.starts_with("NAME/NODE") && upper.contains("DRIVER/ENDPOINT") {
            continue;
        }

        let is_indented = line.starts_with(' ') || line.starts_with('\t');
        let cols: Vec<&str> = trimmed_end
            .split_whitespace()
            .collect();
        if cols.is_empty() {
            continue;
        }

        if !is_indented {
            if let Some(mut prev) = current.take() {
                if prev.platforms.is_empty() {
                    prev.platforms = collect_unique_platforms(&prev.nodes);
                }
                if prev.status.is_empty() {
                    prev.status = prev
                        .nodes
                        .iter()
                        .find(|n| !n.status.is_empty())
                        .map_or_default(|n| n.status.clone());
                }
                if prev.endpoint.is_empty() {
                    prev.endpoint = prev
                        .nodes
                        .first()
                        .map_or_default(|n| n.endpoint.clone());
                }
                builders.push(prev);
            }

            let raw_name = cols[0];
            let is_default = raw_name.ends_with('*');
            let name = raw_name.trim_end_matches('*').to_owned();
            let driver = cols.get(1).copied().unwrap_or("").to_owned();
            let status = cols.get(2).copied().unwrap_or("").to_owned();
            let platforms = if cols.len() > 3 {
                split_platforms_csv(&cols[3..].join(" "))
            } else {
                Vec::new()
            };

            current = Some(BuildxBuilderInfo {
                name,
                driver,
                endpoint: String::new(),
                status,
                is_default,
                platforms,
                nodes: Vec::new(),
            });
        } else if let Some(ref mut builder) = current {
            // Indented node line: `\_ nodeName  endpoint  status  buildkit  platforms...`
            // Filter out leading `\_` or `_` tree markers if present.
            let mut node_cols = cols.as_slice();
            if node_cols.first().is_some_and(|c| *c == "\\_" || *c == "└─") {
                node_cols = &node_cols[1..];
            }
            if node_cols.is_empty() {
                continue;
            }
            let raw_node_name = node_cols[0];
            let node_name = raw_node_name.trim_start_matches(['\\', '_']).trim().to_owned();
            let endpoint = node_cols.get(1).copied().unwrap_or("").to_owned();
            let status = node_cols.get(2).copied().unwrap_or("").to_owned();
            // Look ahead for `v0.x.y` buildkit version vs platforms list.
            let (buildkit_version, plat_idx) = if node_cols
                .get(3)
                .is_some_and(|s| s.starts_with('v') && !s.contains('/'))
            {
                (node_cols[3].to_owned(), 4usize)
            } else {
                (String::new(), 3usize)
            };
            let platforms = if node_cols.len() > plat_idx {
                split_platforms_csv(&node_cols[plat_idx..].join(" "))
            } else {
                Vec::new()
            };
            if builder.endpoint.is_empty() && !endpoint.is_empty() {
                builder.endpoint = endpoint.clone();
            }
            if builder.status.is_empty() && !status.is_empty() {
                builder.status = status.clone();
            }
            builder.nodes.push(BuildxNodeInfo {
                name: node_name,
                endpoint,
                status,
                buildkit_version,
                platforms,
            });
        }
    }

    if let Some(mut last) = current.take() {
        if last.platforms.is_empty() {
            last.platforms = collect_unique_platforms(&last.nodes);
        }
        if last.status.is_empty() {
            last.status = last
                .nodes
                .iter()
                .find(|n| !n.status.is_empty())
                .map_or_default(|n| n.status.clone());
        }
        builders.push(last);
    }

    builders
}

/// Parse key fields out of `docker buildx inspect <name>` stdout.
pub fn parse_buildx_inspect_text(name: &str, stdout: &str) -> BuildxInspectReport {
    let mut resolved_name = name.to_owned();
    let mut driver = String::new();
    let mut status = String::new();
    let mut platforms = Vec::new();

    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Name:") {
            let val = rest.trim();
            if resolved_name.is_empty() || resolved_name == name {
                resolved_name = val.to_owned();
            }
        } else if let Some(rest) = trimmed.strip_prefix("Driver:") {
            if driver.is_empty() {
                driver = rest.trim().to_owned();
            }
        } else if let Some(rest) = trimmed.strip_prefix("Status:") {
            if status.is_empty() {
                status = rest.trim().to_owned();
            }
        } else if let Some(rest) = trimmed.strip_prefix("Platforms:") {
            for p in split_platforms_csv(rest) {
                if !platforms.contains(&p) {
                    platforms.push(p);
                }
            }
        }
    }

    BuildxInspectReport {
        name: resolved_name,
        driver,
        status,
        platforms,
        raw: redact(stdout),
    }
}

/// List configured Docker Buildx builders.
pub async fn buildx_list() -> Result<Vec<BuildxBuilderInfo>, String> {
    let json_out = runtime::run(
        vec![
            "buildx".to_owned(),
            "ls".to_owned(),
            "--format".to_owned(),
            "json".to_owned(),
        ],
        runtime::DEFAULT_TIMEOUT,
    )
    .await;

    if let Ok(out) = json_out {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if let Ok(parsed) = parse_buildx_ls_json(&stdout) {
                return Ok(parsed);
            }
        }
    }

    let text_out = runtime::run(
        vec!["buildx".to_owned(), "ls".to_owned()],
        runtime::DEFAULT_TIMEOUT,
    )
    .await?;
    if !text_out.status.success() {
        return Err(format!(
            "docker buildx ls failed: {}",
            redact(String::from_utf8_lossy(&text_out.stderr).trim())
        ));
    }

    let stdout = String::from_utf8_lossy(&text_out.stdout);
    Ok(parse_buildx_ls_text(&stdout))
}

/// Inspect a specific Docker Buildx builder.
pub async fn buildx_inspect(name: &str) -> Result<BuildxInspectReport, String> {
    let clean_name = validate_builder_name(name)?;
    let out = runtime::run(
        vec!["buildx".to_owned(), "inspect".to_owned(), clean_name.clone()],
        runtime::DEFAULT_TIMEOUT,
    )
    .await?;
    if !out.status.success() {
        return Err(format!(
            "docker buildx inspect `{clean_name}` failed: {}",
            redact(String::from_utf8_lossy(&out.stderr).trim())
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(parse_buildx_inspect_text(&clean_name, &stdout))
}

/// Create a new Docker Buildx builder instance with strict driver & platform validation.
pub async fn buildx_create(
    name: String,
    driver: Option<String>,
    platforms: Vec<String>,
    use_builder: bool,
    bootstrap: bool,
) -> Result<BuildxInspectReport, String> {
    let clean_name = validate_builder_name(&name)?;
    let clean_driver = match driver.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => Some(validate_builder_driver(d)?),
        None => None,
    };
    let clean_platforms = validate_platforms(&platforms)?;

    let mut args = vec![
        "buildx".to_owned(),
        "create".to_owned(),
        "--name".to_owned(),
        clean_name.clone(),
    ];
    if let Some(ref drv) = clean_driver {
        args.push("--driver".to_owned());
        args.push(drv.clone());
    }
    if !clean_platforms.is_empty() {
        args.push("--platform".to_owned());
        args.push(clean_platforms.join(","));
    }
    if use_builder {
        args.push("--use".to_owned());
    }
    if bootstrap {
        args.push("--bootstrap".to_owned());
    }

    let timeout = if bootstrap {
        runtime::LONG_OP_TIMEOUT
    } else {
        runtime::DEFAULT_TIMEOUT
    };
    let out = runtime::run(args, timeout).await?;
    if !out.status.success() {
        return Err(format!(
            "docker buildx create `{clean_name}` failed: {}",
            redact(String::from_utf8_lossy(&out.stderr).trim())
        ));
    }

    match buildx_inspect(&clean_name).await {
        Ok(report) => Ok(report),
        Err(_) => Ok(BuildxInspectReport {
            name: clean_name,
            driver: clean_driver.unwrap_or_else(|| "docker-container".to_owned()),
            status: if bootstrap {
                "running".to_owned()
            } else {
                "inactive".to_owned()
            },
            platforms: clean_platforms,
            raw: redact(String::from_utf8_lossy(&out.stdout).trim()),
        }),
    }
}

/// Switch the active Buildx builder context.
pub async fn buildx_use(name: &str) -> Result<Value, String> {
    let clean_name = validate_builder_name(name)?;
    let out = runtime::run(
        vec!["buildx".to_owned(), "use".to_owned(), clean_name.clone()],
        runtime::DEFAULT_TIMEOUT,
    )
    .await?;
    if !out.status.success() {
        return Err(format!(
            "docker buildx use `{clean_name}` failed: {}",
            redact(String::from_utf8_lossy(&out.stderr).trim())
        ));
    }
    Ok(json!({
        "active": clean_name,
    }))
}

/// Remove a custom Buildx builder (protects built-in default daemon builders).
pub async fn buildx_remove(name: &str) -> Result<Value, String> {
    let clean_name = validate_builder_name(name)?;
    if PROTECTED_BUILDERS.contains(&clean_name.as_str()) {
        return Err(format!(
            "Refusing to remove protected default Buildx builder '{clean_name}'"
        ));
    }
    let out = runtime::run(
        vec![
            "buildx".to_owned(),
            "rm".to_owned(),
            "--force".to_owned(),
            clean_name.clone(),
        ],
        runtime::DEFAULT_TIMEOUT,
    )
    .await?;
    if !out.status.success() {
        return Err(format!(
            "docker buildx rm `{clean_name}` failed: {}",
            redact(String::from_utf8_lossy(&out.stderr).trim())
        ));
    }
    Ok(json!({
        "removed": true,
        "name": clean_name,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_buildx_ls_json_parses_builders_and_nodes() {
        let ndjson = r#"{"Name":"colima*","Driver":"docker","Current":true,"Nodes":[{"Name":"colima","Endpoint":"colima","Status":"running","Buildkit":"v0.16.0","Platforms":[{"OS":"linux","Architecture":"arm64"}]}]}
{"Name":"multiarch","Driver":"docker-container","Nodes":[{"Name":"multiarch0","Endpoint":"colima","Status":"running","Buildkit":"v0.16.0","Platforms":["linux/arm64","linux/amd64"]}]}"#;

        let list = parse_buildx_ls_json(ndjson).expect("parse ndjson");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "colima");
        assert!(list[0].is_default);
        assert_eq!(list[0].driver, "docker");
        assert_eq!(list[0].platforms, vec!["linux/arm64"]);

        assert_eq!(list[1].name, "multiarch");
        assert!(!list[1].is_default);
        assert_eq!(list[1].driver, "docker-container");
        assert_eq!(list[1].platforms, vec!["linux/arm64", "linux/amd64"]);
    }

    #[test]
    fn parse_buildx_ls_text_handles_default_star_and_nodes() {
        let text = "\
NAME/NODE         DRIVER/ENDPOINT             STATUS    BUILDKIT   PLATFORMS
multiarch*        docker-container
  \\_ multiarch0   unix:///var/run/docker.sock running   v0.16.0    linux/arm64*, linux/amd64
default           docker
  \\_ default      default                     running   v0.15.2    linux/arm64
";
        let list = parse_buildx_ls_text(text);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "multiarch");
        assert!(list[0].is_default);
        assert_eq!(list[0].driver, "docker-container");
        assert_eq!(list[0].status, "running");
        assert_eq!(list[0].platforms, vec!["linux/arm64", "linux/amd64"]);
        assert_eq!(list[0].nodes[0].buildkit_version, "v0.16.0");

        assert_eq!(list[1].name, "default");
        assert!(!list[1].is_default);
        assert_eq!(list[1].platforms, vec!["linux/arm64"]);
    }

    #[test]
    fn validators_reject_flag_injection_invalid_drivers_and_bad_platforms() {
        assert!(validate_builder_name("multiarch-1").is_ok());
        assert!(validate_builder_name("--help").is_err());
        assert!(validate_builder_name("../evil").is_err());
        assert!(validate_builder_name("bad name").is_err());

        assert!(validate_builder_driver("docker-container").is_ok());
        assert!(validate_builder_driver("kubernetes").is_ok());
        assert!(validate_builder_driver("shell;rm -rf").is_err());

        assert_eq!(
            validate_platforms(&[
                "linux/amd64".to_owned(),
                "linux/arm64".to_owned(),
                "linux/arm/v7".to_owned(),
                "linux/amd64".to_owned(),
            ])
            .unwrap(),
            vec!["linux/amd64", "linux/arm64", "linux/arm/v7"]
        );
        assert!(validate_platforms(&["--option=foo".to_owned()]).is_err());
        assert!(validate_platforms(&["linux".to_owned()]).is_err());
        assert!(validate_platforms(&["linux/amd64;id".to_owned()]).is_err());
    }

    #[tokio::test]
    async fn buildx_remove_protects_default_builders() {
        for protected in ["default", "desktop-linux", "colima"] {
            let err = buildx_remove(protected)
                .await
                .expect_err("default builder must be protected");
            assert!(err.contains("Refusing to remove protected"), "{err}");
        }
    }
}
