//! Pre-run image entrypoint inspector and curated environment heuristics.
//!
//! Predicts required and recommended environment variables, ports, and volumes
//! for container images BEFORE running them — combining static shell-script
//! analysis (`${VAR:?}`, `[ -z "$VAR" ]`, `test -z "$VAR"`), local
//! `docker image inspect` metadata when available, and a built-in knowledge
//! table for popular developer images.

use regex_lite::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::LazyLock;

/// One environment variable requirement or recommendation for an image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvNeed {
    pub key: String,
    pub required: bool,
    pub is_secret: bool,
    pub default_value: Option<String>,
    pub description: String,
}

/// Pre-run inspection report returned to the Run Container modal, CLI, and API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageNeedsReport {
    pub image: String,
    pub required_env: Vec<EnvNeed>,
    pub recommended_env: Vec<EnvNeed>,
    pub exposed_ports: Vec<String>,
    pub volumes: Vec<String>,
    /// One of `"entrypoint+heuristics"`, `"heuristics"`, or `"inspect"`.
    pub source: String,
}

static RE_SHELL_PARAM_ERR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\$\{([A-Z][A-Z0-9_]{1,63})(?::\?|\?)([^}]*)\}"#)
        .expect("RE_SHELL_PARAM_ERR is valid")
});

static RE_BRACKET_Z: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\[\[?\s+-z\s+["']?\$\{?([A-Z][A-Z0-9_]{1,63})\}?["']?\s*\]\]?"#)
        .expect("RE_BRACKET_Z is valid")
});

static RE_TEST_Z: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\btest\s+-z\s+["']?\$\{?([A-Z][A-Z0-9_]{1,63})\}?["']?"#)
        .expect("RE_TEST_Z is valid")
});

const SHELL_INTERNAL_VARS: &[&str] = &[
    "PATH", "HOME", "PWD", "OLDPWD", "IFS", "TERM", "SHELL", "USER", "UID", "GID", "EUID",
    "OPTARG", "OPTIND", "LINENO", "BASH_VERSION",
];

/// Automatically mark credential-shaped variable names as secrets.
///
/// Matches `*PASSWORD*`, `*SECRET*`, `*TOKEN*`, `*KEY*` (excluding non-secret
/// Keycloak administrative username identifiers such as `KEYCLOAK_ADMIN` or
/// `KEYCLOAK_USER`).
pub fn is_secret_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    if upper.contains("PASSWORD")
        || upper.contains("PASSWD")
        || upper.contains("PASSPHRASE")
        || upper.contains("SECRET")
        || upper.contains("TOKEN")
        || upper.contains("APIKEY")
        || upper.contains("CREDENTIAL")
    {
        return true;
    }
    if upper.contains("KEY") {
        // `KEYCLOAK_ADMIN` / `KEYCLOAK_USER` carry `KEY` as the product name,
        // whereas `KEYCLOAK_ADMIN_PASSWORD` or `*_KEY` are caught above/below.
        if upper.starts_with("KEYCLOAK_") && !upper.ends_with("_KEY") && !upper.contains("_KEY_") {
            return false;
        }
        return true;
    }
    false
}

/// Parse `existing_env` (`"KEY=VALUE"` or `"KEY"`) into a set of configured variable names.
fn configured_env_keys(existing_env: &[String]) -> HashSet<String> {
    let mut set = HashSet::new();
    for entry in existing_env {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            if !key.is_empty() && !v.is_empty() {
                set.insert(key.to_string());
            }
        } else {
            set.insert(trimmed.to_string());
        }
    }
    set
}

fn is_shell_internal(var: &str) -> bool {
    SHELL_INTERNAL_VARS.contains(&var)
}

/// Extract required environment variables from a shell entrypoint script.
///
/// Supports `${VAR:?msg}`, `${VAR?msg}`, `[ -z "$VAR" ]`, `[[ -z "$VAR" ]]`,
/// and `test -z "$VAR"`.
pub fn parse_entrypoint_required_env(script: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for caps in RE_SHELL_PARAM_ERR.captures_iter(script) {
        let var = caps[1].to_string();
        if is_shell_internal(&var) || !seen.insert(var.clone()) {
            continue;
        }
        let msg = caps[2].trim().trim_matches(['"', '\'']).to_string();
        let desc = if msg.is_empty() {
            "Required by container entrypoint script".to_string()
        } else {
            format!("Required by entrypoint: {}", msg)
        };
        found.push((var, desc));
    }

    for re in [&*RE_BRACKET_Z, &*RE_TEST_Z] {
        for caps in re.captures_iter(script) {
            let var = caps[1].to_string();
            if is_shell_internal(&var) || !seen.insert(var.clone()) {
                continue;
            }
            found.push((var, "Checked as required in container entrypoint script".to_string()));
        }
    }

    found
}

struct ImageSpec {
    aliases: &'static [&'static str],
    required: &'static [(&'static str, bool, Option<&'static str>, &'static str)],
    recommended: &'static [(&'static str, bool, Option<&'static str>, &'static str)],
    ports: &'static [&'static str],
    volumes: &'static [&'static str],
}

/// Curated knowledge table for the top 18 developer container images.
const CURATED_IMAGES: &[ImageSpec] = &[
    ImageSpec {
        aliases: &["postgres", "postgresql", "postgis", "timescaledb", "pgvector"],
        required: &[(
            "POSTGRES_PASSWORD",
            true,
            None,
            "Superuser password required to initialize PostgreSQL",
        )],
        recommended: &[
            ("POSTGRES_USER", false, Some("postgres"), "Default superuser username"),
            ("POSTGRES_DB", false, Some("postgres"), "Default database created on startup"),
        ],
        ports: &["5432"],
        volumes: &["/var/lib/postgresql/data"],
    },
    ImageSpec {
        aliases: &["mysql", "mysql-server"],
        required: &[(
            "MYSQL_ROOT_PASSWORD",
            true,
            None,
            "Root password required to initialize MySQL",
        )],
        recommended: &[
            ("MYSQL_DATABASE", false, None, "Database name created automatically on startup"),
            ("MYSQL_USER", false, None, "Additional non-root user to create"),
            ("MYSQL_PASSWORD", true, None, "Password for MYSQL_USER"),
        ],
        ports: &["3306"],
        volumes: &["/var/lib/mysql"],
    },
    ImageSpec {
        aliases: &["mariadb"],
        required: &[(
            "MARIADB_ROOT_PASSWORD",
            true,
            None,
            "Root password required to initialize MariaDB",
        )],
        recommended: &[
            ("MARIADB_DATABASE", false, None, "Database name created automatically on startup"),
            ("MARIADB_USER", false, None, "Additional non-root user to create"),
            ("MARIADB_PASSWORD", true, None, "Password for MARIADB_USER"),
        ],
        ports: &["3306"],
        volumes: &["/var/lib/mysql"],
    },
    ImageSpec {
        aliases: &["mongo", "mongodb"],
        required: &[],
        recommended: &[
            (
                "MONGO_INITDB_ROOT_USERNAME",
                false,
                Some("root"),
                "Initial root administrator username",
            ),
            (
                "MONGO_INITDB_ROOT_PASSWORD",
                true,
                None,
                "Initial root administrator password",
            ),
            (
                "MONGO_INITDB_DATABASE",
                false,
                None,
                "Database used for initialization scripts",
            ),
        ],
        ports: &["27017"],
        volumes: &["/data/db"],
    },
    ImageSpec {
        aliases: &["redis", "redis-stack", "redis-stack-server"],
        required: &[],
        recommended: &[(
            "REDIS_PASSWORD",
            true,
            None,
            "Optional authentication password (if entrypoint/args enable requirepass)",
        )],
        ports: &["6379"],
        volumes: &["/data"],
    },
    ImageSpec {
        aliases: &["minio"],
        required: &[
            (
                "MINIO_ROOT_USER",
                false,
                Some("minioadmin"),
                "Root console and S3 access username (min 3 chars)",
            ),
            (
                "MINIO_ROOT_PASSWORD",
                true,
                None,
                "Root console and S3 secret password (min 8 chars)",
            ),
        ],
        recommended: &[],
        ports: &["9000", "9001"],
        volumes: &["/data"],
    },
    ImageSpec {
        aliases: &["grafana", "grafana-oss", "grafana-enterprise"],
        required: &[],
        recommended: &[
            (
                "GF_SECURITY_ADMIN_USER",
                false,
                Some("admin"),
                "Initial Grafana administrator username",
            ),
            (
                "GF_SECURITY_ADMIN_PASSWORD",
                true,
                None,
                "Initial Grafana administrator password (overrides default admin)",
            ),
        ],
        ports: &["3000"],
        volumes: &["/var/lib/grafana"],
    },
    ImageSpec {
        aliases: &["rabbitmq"],
        required: &[],
        recommended: &[
            (
                "RABBITMQ_DEFAULT_USER",
                false,
                Some("guest"),
                "Default RabbitMQ AMQP/management username",
            ),
            (
                "RABBITMQ_DEFAULT_PASS",
                true,
                None,
                "Default RabbitMQ AMQP/management password",
            ),
        ],
        ports: &["5672", "15672"],
        volumes: &["/var/lib/rabbitmq"],
    },
    ImageSpec {
        aliases: &["clickhouse", "clickhouse-server"],
        required: &[],
        recommended: &[
            (
                "CLICKHOUSE_USER",
                false,
                Some("default"),
                "Default ClickHouse user account",
            ),
            (
                "CLICKHOUSE_PASSWORD",
                true,
                None,
                "Password for CLICKHOUSE_USER",
            ),
            (
                "CLICKHOUSE_DB",
                false,
                None,
                "Database created on initial startup",
            ),
        ],
        ports: &["8123", "9000"],
        volumes: &["/var/lib/clickhouse"],
    },
    ImageSpec {
        aliases: &["keycloak"],
        required: &[
            (
                "KC_BOOTSTRAP_ADMIN_USERNAME",
                false,
                Some("admin"),
                "Bootstrap administrator username for Keycloak",
            ),
            (
                "KC_BOOTSTRAP_ADMIN_PASSWORD",
                true,
                None,
                "Bootstrap administrator password for Keycloak",
            ),
        ],
        recommended: &[(
            "KC_HTTP_ENABLED",
            false,
            Some("true"),
            "Enable plain HTTP for local development",
        )],
        ports: &["8080"],
        volumes: &["/opt/keycloak/data"],
    },
    ImageSpec {
        aliases: &["gitea", "gitea-rootless"],
        required: &[],
        recommended: &[
            (
                "GITEA__database__DB_TYPE",
                false,
                Some("sqlite3"),
                "Database driver (sqlite3, postgres, mysql)",
            ),
            (
                "GITEA__security__SECRET_KEY",
                true,
                None,
                "Global secret key used for session and CSRF signing",
            ),
        ],
        ports: &["3000", "22"],
        volumes: &["/data"],
    },
    ImageSpec {
        aliases: &["nextcloud"],
        required: &[],
        recommended: &[
            (
                "NEXTCLOUD_ADMIN_USER",
                false,
                Some("admin"),
                "Admin username for unattended Nextcloud installation",
            ),
            (
                "NEXTCLOUD_ADMIN_PASSWORD",
                true,
                None,
                "Admin password for unattended Nextcloud installation",
            ),
            (
                "SQLITE_DATABASE",
                false,
                Some("nextcloud"),
                "SQLite database name when running standalone",
            ),
        ],
        ports: &["80"],
        volumes: &["/var/www/html"],
    },
    ImageSpec {
        aliases: &["n8n"],
        required: &[],
        recommended: &[
            (
                "N8N_ENCRYPTION_KEY",
                true,
                None,
                "Symmetric key used to encrypt stored credentials in n8n",
            ),
            (
                "GENERIC_TIMEZONE",
                false,
                Some("UTC"),
                "Default timezone for cron and schedule triggers",
            ),
        ],
        ports: &["5678"],
        volumes: &["/home/node/.n8n"],
    },
    ImageSpec {
        aliases: &["meilisearch"],
        required: &[],
        recommended: &[
            (
                "MEILI_MASTER_KEY",
                true,
                None,
                "Master API key protecting search and indexing endpoints",
            ),
            (
                "MEILI_ENV",
                false,
                Some("development"),
                "Runtime environment mode (development or production)",
            ),
        ],
        ports: &["7700"],
        volumes: &["/meili_data"],
    },
    ImageSpec {
        aliases: &["qdrant"],
        required: &[],
        recommended: &[(
            "QDRANT__SERVICE__API_KEY",
            true,
            None,
            "API key enabling authentication on Qdrant REST and gRPC endpoints",
        )],
        ports: &["6333", "6334"],
        volumes: &["/qdrant/storage"],
    },
    ImageSpec {
        aliases: &["vault"],
        required: &[],
        recommended: &[
            (
                "VAULT_DEV_ROOT_TOKEN_ID",
                true,
                None,
                "Initial root token ID for Vault dev server",
            ),
            (
                "VAULT_DEV_LISTEN_ADDRESS",
                false,
                Some("0.0.0.0:8200"),
                "Listen address for Vault API and UI",
            ),
        ],
        ports: &["8200"],
        volumes: &["/vault/file"],
    },
    ImageSpec {
        aliases: &["opensearch"],
        required: &[(
            "OPENSEARCH_INITIAL_ADMIN_PASSWORD",
            true,
            None,
            "Strong initial admin password required by OpenSearch 2.12+",
        )],
        recommended: &[(
            "discovery.type",
            false,
            Some("single-node"),
            "Run OpenSearch in single-node mode for local development",
        )],
        ports: &["9200", "9600"],
        volumes: &["/usr/share/opensearch/data"],
    },
    ImageSpec {
        aliases: &["wordpress"],
        required: &[],
        recommended: &[
            (
                "WORDPRESS_DB_HOST",
                false,
                None,
                "MySQL/MariaDB database hostname and optional port",
            ),
            (
                "WORDPRESS_DB_USER",
                false,
                None,
                "Database username for WordPress",
            ),
            (
                "WORDPRESS_DB_PASSWORD",
                true,
                None,
                "Database password for WordPress",
            ),
            (
                "WORDPRESS_DB_NAME",
                false,
                Some("wordpress"),
                "Database schema name for WordPress",
            ),
        ],
        ports: &["80"],
        volumes: &["/var/www/html"],
    },
];

fn normalize_image_basename(image: &str) -> String {
    let trimmed = image.trim();
    let without_digest = trimmed.split('@').next().unwrap_or(trimmed);
    let last_segment = without_digest.rsplit('/').next().unwrap_or(without_digest);
    let repo_name = last_segment.split(':').next().unwrap_or(last_segment);
    repo_name.to_ascii_lowercase()
}

fn find_curated_spec(image: &str) -> Option<&'static ImageSpec> {
    let base = normalize_image_basename(image);
    if base.is_empty() {
        return None;
    }
    CURATED_IMAGES
        .iter()
        .find(|spec| spec.aliases.iter().any(|alias| base == *alias))
}

fn normalize_port(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(port) = trimmed.strip_suffix("/tcp") {
        Some(port.to_string())
    } else {
        Some(trimmed.to_string())
    }
}

/// Pure, deterministic analyzer combining static entrypoint inspection with
/// curated developer-image heuristics and existing environment filtering.
pub fn analyze_image_needs(
    image: &str,
    existing_env: &[String],
    exposed_ports: &[String],
    volumes: &[String],
    entrypoint_script: Option<&str>,
) -> ImageNeedsReport {
    let already_set = configured_env_keys(existing_env);
    let curated = find_curated_spec(image);

    let mut required_env: Vec<EnvNeed> = Vec::new();
    let mut recommended_env: Vec<EnvNeed> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();

    if let Some(script) = entrypoint_script {
        for (key, script_desc) in parse_entrypoint_required_env(script) {
            if already_set.contains(&key) || !seen_keys.insert(key.clone()) {
                continue;
            }
            let curated_meta = curated.and_then(|spec| {
                spec.required
                    .iter()
                    .chain(spec.recommended.iter())
                    .find(|(k, _, _, _)| *k == key)
            });
            let (is_secret_meta, default_value, description) = match curated_meta {
                Some((_, sec, def, desc)) => (*sec, def.map(String::from), (*desc).to_string()),
                None => (false, None, script_desc),
            };
            required_env.push(EnvNeed {
                is_secret: is_secret_meta || is_secret_env_key(&key),
                key,
                required: true,
                default_value,
                description,
            });
        }
    }

    if let Some(spec) = curated {
        for &(key, explicit_secret, default_val, desc) in spec.required {
            if already_set.contains(key) || !seen_keys.insert(key.to_string()) {
                continue;
            }
            required_env.push(EnvNeed {
                key: key.to_string(),
                required: true,
                is_secret: explicit_secret || is_secret_env_key(key),
                default_value: default_val.map(String::from),
                description: desc.to_string(),
            });
        }
        for &(key, explicit_secret, default_val, desc) in spec.recommended {
            if already_set.contains(key) || !seen_keys.insert(key.to_string()) {
                continue;
            }
            recommended_env.push(EnvNeed {
                key: key.to_string(),
                required: false,
                is_secret: explicit_secret || is_secret_env_key(key),
                default_value: default_val.map(String::from),
                description: desc.to_string(),
            });
        }
    }

    let mut merged_ports: Vec<String> = Vec::new();
    let mut seen_ports: HashSet<String> = HashSet::new();
    for p in exposed_ports {
        if let Some(norm) = normalize_port(p).filter(|n| seen_ports.insert(n.clone())) {
            merged_ports.push(norm);
        }
    }
    if let Some(spec) = curated {
        for &p in spec.ports {
            if seen_ports.insert(p.to_string()) {
                merged_ports.push(p.to_string());
            }
        }
    }

    let mut merged_volumes: Vec<String> = Vec::new();
    let mut seen_volumes: HashSet<String> = HashSet::new();
    for v in volumes {
        let trimmed = v.trim();
        if !trimmed.is_empty() && seen_volumes.insert(trimmed.to_string()) {
            merged_volumes.push(trimmed.to_string());
        }
    }
    if let Some(spec) = curated {
        for &v in spec.volumes {
            if seen_volumes.insert(v.to_string()) {
                merged_volumes.push(v.to_string());
            }
        }
    }

    let source = if entrypoint_script.is_some_and(|s| !s.trim().is_empty()) {
        "entrypoint+heuristics".to_string()
    } else {
        "heuristics".to_string()
    };

    ImageNeedsReport {
        image: image.trim().to_string(),
        required_env,
        recommended_env,
        exposed_ports: merged_ports,
        volumes: merged_volumes,
        source,
    }
}

/// Parse `docker image inspect -- <image>` JSON into an [`ImageNeedsReport`].
pub fn parse_docker_image_inspect(image: &str, inspect_json: &str) -> Result<ImageNeedsReport, String> {
    let val: serde_json::Value = serde_json::from_str(inspect_json)
        .map_err(|e| format!("Failed to parse docker image inspect output: {}", e))?;
    let obj = val
        .as_array()
        .and_then(|arr| arr.first())
        .unwrap_or(&val);
    let config = obj.get("Config").unwrap_or(&serde_json::Value::Null);

    let env: Vec<String> = config
        .get("Env")
        .and_then(|v| v.as_array())
        .map_or_else(Vec::new, |arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(String::from))
                .collect()
        });

    let exposed_ports: Vec<String> = config
        .get("ExposedPorts")
        .and_then(|v| v.as_object())
        .map_or_else(Vec::new, |map| map.keys().cloned().collect());

    let volumes: Vec<String> = config
        .get("Volumes")
        .and_then(|v| v.as_object())
        .map_or_else(Vec::new, |map| map.keys().cloned().collect());

    let inline_script = ["Entrypoint", "Cmd"]
        .iter()
        .filter_map(|field| config.get(*field).and_then(|v| v.as_array()))
        .flat_map(|arr| arr.iter().filter_map(|s| s.as_str()))
        .filter(|arg| arg.contains("${") || arg.contains("-z "))
        .collect::<Vec<_>>()
        .join("\n");

    let script_opt = if inline_script.is_empty() {
        None
    } else {
        Some(inline_script.as_str())
    };

    let mut report = analyze_image_needs(image, &env, &exposed_ports, &volumes, script_opt);
    if report.source == "heuristics" {
        report.source = "inspect".to_string();
    }
    Ok(report)
}

/// Inspect a local image (if pulled) and merge with entrypoint + curated heuristics.
#[tauri::command]
pub async fn inspect_image_needs(image: String) -> Result<ImageNeedsReport, String> {
    if !crate::validation::is_valid_image_ref(&image) {
        return Err("Invalid image reference".to_string());
    }
    let clean_image = image.trim().to_string();

    let inspect_res = crate::commands::runtime::run(
        vec![
            "image".into(),
            "inspect".into(),
            "--".into(),
            clean_image.clone(),
        ],
        std::time::Duration::from_secs(5),
    )
    .await;

    if let Some(report) = inspect_res
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            let stdout = String::from_utf8_lossy(&o.stdout);
            parse_docker_image_inspect(&clean_image, &stdout).ok()
        })
    {
        return Ok(report);
    }

    Ok(analyze_image_needs(&clean_image, &[], &[], &[], None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shell_parameter_error_expansions_and_skips_defaults() {
        let script = r#"#!/bin/sh
: "${APP_API_KEY:?API key must be provided}"
: "${TENANT_ID?Tenant ID missing}"
: "${LOG_LEVEL:-info}"
echo "starting"
"#;
        let report = analyze_image_needs("custom/app:1.0", &[], &[], &[], Some(script));
        assert_eq!(report.source, "entrypoint+heuristics");
        assert_eq!(report.required_env.len(), 2);
        assert_eq!(report.required_env[0].key, "APP_API_KEY");
        assert!(report.required_env[0].is_secret);
        assert!(report.required_env[0].description.contains("API key must be provided"));
        assert_eq!(report.required_env[1].key, "TENANT_ID");
        assert!(!report.required_env[1].is_secret);
    }

    #[test]
    fn parses_bracket_z_and_test_z_checks() {
        let script = r#"#!/usr/bin/env bash
if [ -z "$DB_PASSWORD" ]; then
  echo "missing"
  exit 1
fi
if [[ -z "${SERVICE_TOKEN}" ]]; then
  exit 1
fi
test -z "$REGION_NAME" && exit 1
"#;
        let report = analyze_image_needs("myorg/worker:latest", &[], &[], &[], Some(script));
        assert_eq!(report.source, "entrypoint+heuristics");
        let keys: Vec<&str> = report.required_env.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, vec!["DB_PASSWORD", "SERVICE_TOKEN", "REGION_NAME"]);
        assert!(report.required_env[0].is_secret);
        assert!(report.required_env[1].is_secret);
        assert!(!report.required_env[2].is_secret);
    }

    #[test]
    fn detects_postgres_heuristics() {
        let report = analyze_image_needs("docker.io/library/postgres:16-alpine", &[], &[], &[], None);
        assert_eq!(report.source, "heuristics");
        assert_eq!(report.required_env.len(), 1);
        assert_eq!(report.required_env[0].key, "POSTGRES_PASSWORD");
        assert!(report.required_env[0].required);
        assert!(report.required_env[0].is_secret);
        assert!(report.recommended_env.iter().any(|e| e.key == "POSTGRES_USER"));
        assert!(report.recommended_env.iter().any(|e| e.key == "POSTGRES_DB"));
        assert_eq!(report.exposed_ports, vec!["5432".to_string()]);
        assert_eq!(report.volumes, vec!["/var/lib/postgresql/data".to_string()]);
    }

    #[test]
    fn detects_mysql_and_mariadb_heuristics() {
        let mysql = analyze_image_needs("mysql:8.4", &[], &[], &[], None);
        assert!(mysql.required_env.iter().any(|e| e.key == "MYSQL_ROOT_PASSWORD" && e.is_secret));
        assert!(mysql.exposed_ports.contains(&"3306".to_string()));

        let mariadb = analyze_image_needs("mariadb:11", &[], &[], &[], None);
        assert!(mariadb.required_env.iter().any(|e| e.key == "MARIADB_ROOT_PASSWORD" && e.is_secret));
        assert!(mariadb.exposed_ports.contains(&"3306".to_string()));
    }

    #[test]
    fn detects_minio_and_grafana_heuristics() {
        let minio = analyze_image_needs("minio/minio:latest", &[], &[], &[], None);
        assert!(minio.required_env.iter().any(|e| e.key == "MINIO_ROOT_PASSWORD" && e.is_secret));
        assert!(minio.required_env.iter().any(|e| e.key == "MINIO_ROOT_USER" && !e.is_secret));
        assert_eq!(minio.exposed_ports, vec!["9000".to_string(), "9001".to_string()]);

        let grafana = analyze_image_needs("grafana/grafana-oss:11.0", &[], &[], &[], None);
        assert!(grafana.recommended_env.iter().any(|e| e.key == "GF_SECURITY_ADMIN_PASSWORD" && e.is_secret));
        assert_eq!(grafana.exposed_ports, vec!["3000".to_string()]);
    }

    #[test]
    fn detects_mongo_and_redis_heuristics() {
        let mongo = analyze_image_needs("mongo:7", &[], &[], &[], None);
        assert!(mongo.recommended_env.iter().any(|e| e.key == "MONGO_INITDB_ROOT_PASSWORD" && e.is_secret));
        assert_eq!(mongo.exposed_ports, vec!["27017".to_string()]);
        assert_eq!(mongo.volumes, vec!["/data/db".to_string()]);

        let redis = analyze_image_needs("redis:7-alpine", &[], &[], &[], None);
        assert!(redis.recommended_env.iter().any(|e| e.key == "REDIS_PASSWORD" && e.is_secret));
        assert_eq!(redis.exposed_ports, vec!["6379".to_string()]);
    }

    #[test]
    fn covers_all_18_curated_developer_images() {
        let images = [
            "postgres",
            "mysql",
            "mariadb",
            "mongo",
            "redis",
            "minio",
            "grafana",
            "rabbitmq",
            "clickhouse",
            "keycloak",
            "gitea",
            "nextcloud",
            "n8n",
            "meilisearch",
            "qdrant",
            "vault",
            "opensearch",
            "wordpress",
        ];
        for img in images {
            let report = analyze_image_needs(img, &[], &[], &[], None);
            assert!(
                !report.required_env.is_empty() || !report.recommended_env.is_empty(),
                "image {img} produced no env guidance"
            );
            assert!(
                !report.exposed_ports.is_empty(),
                "image {img} produced no exposed ports"
            );
        }
    }

    #[test]
    fn filters_out_already_set_env_vars_while_keeping_empty_ones() {
        let existing = vec![
            "POSTGRES_PASSWORD=supersecret".to_string(),
            "POSTGRES_USER=appuser".to_string(),
            "POSTGRES_DB=".to_string(),
        ];
        let report = analyze_image_needs("postgres:16", &existing, &[], &[], None);
        assert!(report.required_env.is_empty());
        assert!(!report.recommended_env.iter().any(|e| e.key == "POSTGRES_USER"));
        assert!(report.recommended_env.iter().any(|e| e.key == "POSTGRES_DB"));
    }

    #[test]
    fn marks_secret_env_keys_automatically() {
        assert!(is_secret_env_key("CUSTOM_PASSWORD"));
        assert!(is_secret_env_key("JWT_SECRET"));
        assert!(is_secret_env_key("GITHUB_TOKEN"));
        assert!(is_secret_env_key("MEILI_MASTER_KEY"));
        assert!(is_secret_env_key("KEYCLOAK_ADMIN_PASSWORD"));
        assert!(!is_secret_env_key("KEYCLOAK_ADMIN"));
        assert!(!is_secret_env_key("POSTGRES_USER"));
    }

    #[test]
    fn parses_docker_image_inspect_metadata() {
        let json = r#"[{
            "Config": {
                "Env": ["PATH=/usr/local/sbin:/usr/local/bin", "PG_MAJOR=16"],
                "ExposedPorts": { "5432/tcp": {} },
                "Volumes": { "/var/lib/postgresql/data": {} },
                "Entrypoint": ["docker-entrypoint.sh"]
            }
        }]"#;
        let report = parse_docker_image_inspect("postgres:16", json).unwrap();
        assert_eq!(report.source, "inspect");
        assert_eq!(report.exposed_ports, vec!["5432".to_string()]);
        assert_eq!(report.volumes, vec!["/var/lib/postgresql/data".to_string()]);
        assert!(report.required_env.iter().any(|e| e.key == "POSTGRES_PASSWORD"));
    }

    #[tokio::test]
    async fn rejects_invalid_image_refs() {
        for bad in ["", "   ", "-privileged", "../evil:latest", "alpine;id", "bad image"] {
            let res = inspect_image_needs(bad.to_string()).await;
            assert!(res.is_err(), "expected invalid image rejection for {bad:?}");
        }
    }
}
