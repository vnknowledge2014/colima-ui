//! OCI Registry Login (Keychain-backed), 22 Curated Registry Presets & Proxy Settings (`Podbag P0`).
//!
//! - Secrets NEVER cross argv: `docker login --password-stdin` receives passwords strictly via stdin,
//!   and Keychain storage uses `secret_store` with BLAKE3-hashed account keys (`reg_<24hex>`).
//! - Proxy URLs strictly reject embedded credentials (`user:pass@`), control chars, and invalid schemes.
//! - Test runs (`path_util::is_test_environment()`) never touch real `~/.docker/config.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::commands::{knowledge_bank, runtime, secret_store};
use crate::path_util;
use crate::redact::redact;

const SETTING_REGISTRIES: &str = "registries_v1";
const SETTING_PROXY: &str = "registry_proxy_v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RegistryPreset {
    pub id: String,
    pub name: String,
    pub server: String,
    pub category: String,
    pub hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct StoredRegistryMeta {
    server: String,
    username: String,
    stored_in_keychain: bool,
    logged_in_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RegistryAccountSummary {
    pub server: String,
    pub username: String,
    pub stored_in_keychain: bool,
    pub has_docker_auth: bool,
    pub logged_in_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RegistryProxyConfig {
    /// `"inherited"` | `"direct"` | `"manual"`
    pub mode: String,
    pub http_proxy: String,
    pub https_proxy: String,
    pub no_proxy: String,
}

impl Default for RegistryProxyConfig {
    fn default() -> Self {
        Self {
            mode: "inherited".to_owned(),
            http_proxy: String::new(),
            https_proxy: String::new(),
            no_proxy: "localhost,127.0.0.1".to_owned(),
        }
    }
}

/// Curated catalog of 22 OCI container registries.
pub fn registry_presets() -> Vec<RegistryPreset> {
    vec![
        ("dockerhub", "Docker Hub", "docker.io", "public", "Default public & Docker Hub Pro registry"),
        ("ghcr", "GitHub Container Registry", "ghcr.io", "public", "Use a GitHub PAT with write:packages"),
        ("ecr-public", "AWS ECR Public", "public.ecr.aws", "cloud", "AWS public OCI image gallery"),
        ("gar", "Google Artifact Registry", "us-docker.pkg.dev", "cloud", "Google Cloud Artifact Registry regional host"),
        ("acr", "Azure Container Registry", "azurecr.io", "cloud", "Replace with <name>.azurecr.io for private ACR"),
        ("quay", "Quay.io", "quay.io", "public", "Red Hat Quay public/private repositories"),
        ("harbor", "Harbor", "harbor.local", "self_hosted", "Self-hosted CNCF Harbor registry"),
        ("chainguard", "Chainguard Images", "cgr.dev", "public", "Minimal distroless Wolfi-based base images"),
        ("nvcr", "NVIDIA NGC", "nvcr.io", "cloud", "GPU CUDA, PyTorch, NIM & AI inference containers"),
        ("gitlab", "GitLab Container Registry", "registry.gitlab.com", "public", "GitLab project container registry"),
        ("redhat", "Red Hat Ecosystem Catalog", "registry.redhat.io", "cloud", "Red Hat enterprise UBI & OpenShift images"),
        ("digitalocean", "DigitalOcean Registry", "registry.digitalocean.com", "cloud", "DigitalOcean DOCR container registry"),
        ("jfrog", "JFrog Artifactory", "jfrog.io", "cloud", "Replace with <org>.jfrog.io Docker repository"),
        ("nexus", "Sonatype Nexus", "nexus.local:8082", "self_hosted", "Self-hosted Nexus Docker connector"),
        ("aliyun", "Alibaba Cloud ACR", "registry.cn-hangzhou.aliyuncs.com", "cloud", "Alibaba Container Registry endpoint"),
        ("tencent", "Tencent Cloud TCR", "ccr.ccs.tencentyun.com", "cloud", "Tencent Container Registry"),
        ("ocir", "Oracle Cloud OCIR", "iad.ocir.io", "cloud", "Oracle Cloud Infrastructure Registry"),
        ("scaleway", "Scaleway Registry", "rg.fr-par.scw.cloud", "cloud", "Scaleway European container registry"),
        ("fly", "Fly.io Registry", "registry.fly.io", "cloud", "Fly.io deployment container registry"),
        ("k8s", "Kubernetes Registry", "registry.k8s.io", "public", "Official Kubernetes control plane images"),
        ("mcr", "Microsoft Artifact Registry", "mcr.microsoft.com", "public", ".NET, Playwright & SQL Server official images"),
        ("local", "Local Dev Registry", "localhost:5000", "self_hosted", "Local loop-back development OCI registry"),
    ]
    .into_iter()
    .map(|(id, name, server, category, hint)| RegistryPreset {
        id: id.to_owned(),
        name: name.to_owned(),
        server: server.to_owned(),
        category: category.to_owned(),
        hint: hint.to_owned(),
    })
    .collect()
}

pub fn validate_registry_server(raw: &str) -> Result<String, String> {
    let mut trimmed = raw.trim().to_owned();
    if let Some(stripped) = trimmed.strip_prefix("https://") {
        trimmed = stripped.trim_end_matches('/').to_owned();
    }
    if trimmed.starts_with("http://") {
        return Err("Plaintext http:// scheme is not allowed in server identifier; pass host:port directly".to_owned());
    }
    if trimmed.is_empty()
        || trimmed.len() > 253
        || trimmed.starts_with('-')
        || trimmed.contains("..")
        || trimmed.contains('@')
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || !c.is_ascii())
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '/' | '_'))
    {
        return Err(format!("Invalid container registry server: {:?}", raw));
    }
    Ok(trimmed)
}

pub fn validate_proxy_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() > 512
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("Proxy URL contains whitespace or invalid control characters".to_owned());
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = ["http://", "https://", "socks5://", "socks5h://"]
        .iter()
        .find_map(|scheme| lower.strip_prefix(scheme))
        .ok_or_else(|| {
            "Proxy URL must use http://, https://, socks5://, or socks5h://".to_owned()
        })?;
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.starts_with(':') {
        return Err("Proxy URL must include a non-empty host".to_owned());
    }
    if authority.contains('@') {
        return Err(
            "Embedded credentials (`user:pass@`) are forbidden in registry proxy URLs".to_owned(),
        );
    }
    Ok(trimmed.to_owned())
}

pub fn validate_no_proxy(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.len() > 1024 || trimmed.chars().any(|c| c.is_control()) {
        return Err("NO_PROXY list contains control characters or exceeds 1024 bytes".to_owned());
    }
    Ok(trimmed.to_owned())
}

fn keychain_account_for_server(server: &str) -> String {
    let hash = blake3::hash(server.as_bytes());
    let mut hex = String::with_capacity(24);
    for byte in &hash.as_bytes()[..12] {
        hex.push_str(&format!("{byte:02x}"));
    }
    format!("reg_{hex}")
}

pub fn docker_config_path() -> Result<PathBuf, String> {
    if path_util::is_test_environment() {
        let dir = std::env::temp_dir().join(format!("cui-test-docker-{}", std::process::id()));
        path_util::ensure_private_dir(&dir)
            .map_err(|e| format!("Failed creating test docker config dir: {e}"))?;
        return Ok(dir.join("config.json"));
    }
    if let Ok(custom) = std::env::var("DOCKER_CONFIG") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed).join("config.json"));
        }
    }
    let home = std::env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .ok_or_else(|| "HOME environment variable is unset".to_owned())?;
    Ok(PathBuf::from(home).join(".docker/config.json"))
}

fn read_docker_config_json(path: &Path) -> Value {
    if !path.is_file() {
        return Value::Object(Map::new());
    }
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Map::new()))
}

fn write_docker_config_json(path: &Path, obj: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        path_util::ensure_private_dir(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }
    let bytes = serde_json::to_vec_pretty(obj)
        .map_err(|e| format!("Failed serializing Docker config: {e}"))?;
    path_util::write_private_file(path, &bytes)
        .map_err(|e| format!("Failed writing Docker config {}: {e}", path.display()))
}

async fn load_stored_registries() -> Vec<StoredRegistryMeta> {
    knowledge_bank::get_setting(SETTING_REGISTRIES.to_owned())
        .await
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Vec<StoredRegistryMeta>>(&raw).ok())
        .unwrap_or_default()
}

async fn save_stored_registries(items: &[StoredRegistryMeta]) -> Result<(), String> {
    let raw = serde_json::to_string(items)
        .map_err(|e| format!("Failed encoding registry metadata: {e}"))?;
    knowledge_bank::set_setting(SETTING_REGISTRIES.to_owned(), raw)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// List configured registries by combining stored metadata with safe hostnames in `docker/config.json` `auths`.
pub async fn registry_list() -> Result<Vec<RegistryAccountSummary>, String> {
    let stored = load_stored_registries().await;
    let docker_cfg_path = docker_config_path()?;
    let docker_cfg = read_docker_config_json(&docker_cfg_path);
    let auth_keys: Vec<String> = docker_cfg
        .get("auths")
        .and_then(Value::as_object)
        .map_or_default(|map| map.keys().cloned().collect());

    let mut by_server: BTreeMap<String, RegistryAccountSummary> = BTreeMap::new();
    for item in stored {
        let acct = keychain_account_for_server(&item.server);
        let in_keychain = item.stored_in_keychain && secret_store::has_secret(&acct);
        let has_docker_auth = auth_keys.iter().any(|k| k == &item.server);
        by_server.insert(
            item.server.clone(),
            RegistryAccountSummary {
                server: item.server,
                username: item.username,
                stored_in_keychain: in_keychain,
                has_docker_auth,
                logged_in_at: Some(item.logged_in_at),
            },
        );
    }

    for host in auth_keys {
        by_server.entry(host.clone()).or_insert_with(|| {
            let acct = keychain_account_for_server(&host);
            RegistryAccountSummary {
                server: host,
                username: String::new(),
                stored_in_keychain: secret_store::has_secret(&acct),
                has_docker_auth: true,
                logged_in_at: None,
            }
        });
    }

    Ok(by_server.into_values().collect())
}

/// Authenticate to a container registry via Keychain + stdin `--password-stdin` (zero argv secrets).
pub async fn registry_login(
    server: String,
    username: String,
    password: String,
) -> Result<RegistryAccountSummary, String> {
    let clean_server = validate_registry_server(&server)?;
    let clean_user = username.trim().to_owned();
    if clean_user.is_empty()
        || clean_user.starts_with('-')
        || clean_user.chars().any(|c| c.is_control())
    {
        return Err("Registry username must not be empty or contain control characters".to_owned());
    }
    let clean_pw = password.trim().to_owned();
    if clean_pw.is_empty() || clean_pw.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        return Err("Registry password/token must be non-empty single-line text".to_owned());
    }

    let acct = keychain_account_for_server(&clean_server);
    secret_store::store_secret(&acct, &clean_pw)?;

    if !path_util::is_test_environment() {
        let mut std_cmd = runtime::get_runtime_cmd();
        std_cmd.args([
            "login",
            &clean_server,
            "-u",
            &clean_user,
            "--password-stdin",
        ]);
        let mut cmd = Command::from(std_cmd);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| {
            let _ = secret_store::delete_secret(&acct);
            format!("Failed spawning container runtime for registry login: {e}")
        })?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(clean_pw.as_bytes())
                .await
                .map_err(|e| format!("Failed writing registry token to stdin: {e}"))?;
            let _ = stdin.shutdown().await;
        }
        let out = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
            .await
            .map_err(|_| {
                let _ = secret_store::delete_secret(&acct);
                "Registry login timed out after 30s".to_owned()
            })?
            .map_err(|e| {
                let _ = secret_store::delete_secret(&acct);
                format!("Registry login failed: {e}")
            })?;
        if !out.status.success() {
            let _ = secret_store::delete_secret(&acct);
            return Err(format!(
                "Registry login failed for `{}`: {}",
                clean_server,
                redact(String::from_utf8_lossy(&out.stderr).trim())
            ));
        }
    } else {
        let cfg_path = docker_config_path()?;
        let mut cfg = read_docker_config_json(&cfg_path);
        if let Some(root) = cfg.as_object_mut() {
            let auths = root
                .entry("auths")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(map) = auths.as_object_mut() {
                map.insert(clean_server.clone(), json!({}));
            }
        }
        write_docker_config_json(&cfg_path, &cfg)?;
    }

    let now = chrono::Utc::now().to_rfc3339();
    let mut stored = load_stored_registries().await;
    stored.retain(|item| item.server != clean_server);
    stored.push(StoredRegistryMeta {
        server: clean_server.clone(),
        username: clean_user.clone(),
        stored_in_keychain: true,
        logged_in_at: now.clone(),
    });
    save_stored_registries(&stored).await?;

    Ok(RegistryAccountSummary {
        server: clean_server,
        username: clean_user,
        stored_in_keychain: true,
        has_docker_auth: true,
        logged_in_at: Some(now),
    })
}

/// Remove stored credentials and metadata for a container registry.
pub async fn registry_logout(server: String) -> Result<Value, String> {
    let clean_server = validate_registry_server(&server)?;
    let acct = keychain_account_for_server(&clean_server);

    if !path_util::is_test_environment() {
        let _ = runtime::run(vec!["logout".to_owned(), clean_server.clone()], runtime::DEFAULT_TIMEOUT).await;
    } else {
        let cfg_path = docker_config_path()?;
        if cfg_path.is_file() {
            let mut cfg = read_docker_config_json(&cfg_path);
            if let Some(auths) = cfg.get_mut("auths").and_then(Value::as_object_mut) {
                auths.remove(&clean_server);
                let _ = write_docker_config_json(&cfg_path, &cfg);
            }
        }
    }

    let _ = secret_store::delete_secret(&acct);
    let mut stored = load_stored_registries().await;
    stored.retain(|item| item.server != clean_server);
    save_stored_registries(&stored).await?;

    Ok(json!({ "loggedOut": true, "server": clean_server }))
}

/// Read persisted registry proxy configuration (`inherited`, `direct`, or `manual`).
pub async fn registry_proxy_get() -> Result<RegistryProxyConfig, String> {
    let saved = knowledge_bank::get_setting(SETTING_PROXY.to_owned())
        .await
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<RegistryProxyConfig>(&raw).ok());
    Ok(saved.unwrap_or_default())
}

/// Validate and apply registry proxy settings (`inherited`, `direct`, `manual`) to `docker/config.json`.
pub async fn registry_proxy_set(
    mode: String,
    http_proxy: Option<String>,
    https_proxy: Option<String>,
    no_proxy: Option<String>,
) -> Result<RegistryProxyConfig, String> {
    let clean_mode = mode.trim().to_ascii_lowercase();
    if !matches!(clean_mode.as_str(), "inherited" | "direct" | "manual") {
        return Err(format!(
            "Invalid proxy mode '{}'. Expected 'inherited', 'direct', or 'manual'",
            mode.trim()
        ));
    }

    let clean_http = validate_proxy_url(http_proxy.as_deref().unwrap_or(""))?;
    let clean_https = validate_proxy_url(https_proxy.as_deref().unwrap_or(""))?;
    let clean_no = validate_no_proxy(no_proxy.as_deref().unwrap_or("localhost,127.0.0.1"))?;

    if clean_mode == "manual" && clean_http.is_empty() && clean_https.is_empty() {
        return Err(
            "Manual proxy mode requires at least one HTTP or HTTPS proxy URL".to_owned(),
        );
    }

    let config = RegistryProxyConfig {
        mode: clean_mode.clone(),
        http_proxy: clean_http.clone(),
        https_proxy: clean_https.clone(),
        no_proxy: clean_no.clone(),
    };

    let cfg_path = docker_config_path()?;
    let mut docker_cfg = read_docker_config_json(&cfg_path);
    if let Some(root) = docker_cfg.as_object_mut() {
        match clean_mode.as_str() {
            "manual" => {
                let mut def = Map::new();
                if !clean_http.is_empty() {
                    def.insert("httpProxy".to_owned(), Value::String(clean_http));
                }
                if !clean_https.is_empty() {
                    def.insert("httpsProxy".to_owned(), Value::String(clean_https));
                }
                if !clean_no.is_empty() {
                    def.insert("noProxy".to_owned(), Value::String(clean_no));
                }
                let proxies = root
                    .entry("proxies")
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(pmap) = proxies.as_object_mut() {
                    pmap.insert("default".to_owned(), Value::Object(def));
                }
            }
            "direct" => {
                let proxies = root
                    .entry("proxies")
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(pmap) = proxies.as_object_mut() {
                    pmap.insert(
                        "default".to_owned(),
                        json!({
                            "httpProxy": "",
                            "httpsProxy": "",
                            "noProxy": "*"
                        }),
                    );
                }
            }
            _ => {
                if let Some(proxies) = root.get_mut("proxies").and_then(Value::as_object_mut) {
                    proxies.remove("default");
                }
            }
        }
    }
    write_docker_config_json(&cfg_path, &docker_cfg)?;

    let raw = serde_json::to_string(&config)
        .map_err(|e| format!("Failed serializing registry proxy config: {e}"))?;
    knowledge_bank::set_setting(SETTING_PROXY.to_owned(), raw)
        .await
        .map_err(|e| e.to_string())?;

    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_22_unique_registry_presets() {
        let presets = registry_presets();
        assert_eq!(presets.len(), 22);
        let ids: std::collections::BTreeSet<&str> =
            presets.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids.len(), 22);
        for p in &presets {
            assert!(validate_registry_server(&p.server).is_ok(), "bad preset server {}", p.server);
        }
    }

    #[test]
    fn proxy_url_validator_blocks_embedded_credentials_and_bad_schemes() {
        assert!(validate_proxy_url("http://127.0.0.1:7890").is_ok());
        assert!(validate_proxy_url("https://proxy.corp.local:8443").is_ok());
        assert!(validate_proxy_url("socks5://127.0.0.1:1080").is_ok());
        assert!(validate_proxy_url("socks5h://127.0.0.1:1080").is_ok());

        assert!(validate_proxy_url("http://alice:secret@127.0.0.1:7890").is_err());
        assert!(validate_proxy_url("ftp://127.0.0.1:21").is_err());
        assert!(validate_proxy_url("http://127.0.0.1:7890\nfoo").is_err());
        assert!(validate_proxy_url("http://").is_err());
    }

    #[tokio::test]
    async fn registry_login_list_logout_and_proxy_modes_use_isolated_storage() {
        let _guard = secret_store::TEST_SECRET_STORE_GUARD.lock().await;
        knowledge_bank::init_knowledge_bank();

        let created = registry_login(
            "https://ghcr.io/".to_owned(),
            "octocat".to_owned(),
            "ghp_testtoken123456".to_owned(),
        )
        .await
        .expect("registry login");
        assert_eq!(created.server, "ghcr.io");
        assert!(created.stored_in_keychain);

        let listed = registry_list().await.expect("registry list");
        assert!(listed.iter().any(|r| r.server == "ghcr.io" && r.username == "octocat"));

        // Manual proxy sync
        let manual = registry_proxy_set(
            "manual".to_owned(),
            Some("http://127.0.0.1:8888".to_owned()),
            Some("https://127.0.0.1:8888".to_owned()),
            Some("localhost,127.0.0.1,.local".to_owned()),
        )
        .await
        .expect("manual proxy set");
        assert_eq!(manual.mode, "manual");
        let cfg = read_docker_config_json(&docker_config_path().unwrap());
        assert_eq!(
            cfg["proxies"]["default"]["httpProxy"],
            "http://127.0.0.1:8888"
        );

        // Direct proxy sync
        let direct = registry_proxy_set("direct".to_owned(), None, None, None)
            .await
            .expect("direct proxy");
        assert_eq!(direct.mode, "direct");
        let cfg_direct = read_docker_config_json(&docker_config_path().unwrap());
        assert_eq!(cfg_direct["proxies"]["default"]["noProxy"], "*");

        // Inherited removes `proxies.default`
        let inherited = registry_proxy_set("inherited".to_owned(), None, None, None)
            .await
            .expect("inherited proxy");
        assert_eq!(inherited.mode, "inherited");
        let cfg_inh = read_docker_config_json(&docker_config_path().unwrap());
        assert!(cfg_inh["proxies"].get("default").is_none());

        let loaded = registry_proxy_get().await.expect("proxy get");
        assert_eq!(loaded.mode, "inherited");

        let out = registry_logout("ghcr.io".to_owned()).await.expect("logout");
        assert_eq!(out["loggedOut"], true);
        let listed_after = registry_list().await.expect("list after logout");
        assert!(!listed_after.iter().any(|r| r.server == "ghcr.io"));
    }
}
