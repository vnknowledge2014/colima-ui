//! OS Keychain secret storage for LLM API keys, with `0600` private-file fallback
//! and strict process-isolated temp storage during tests.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::commands::activity::{self, ActivityEntry, ActivityKind};
use crate::path_util;

/// Sentinel stored in SQLite `app_settings` instead of plaintext API keys once
/// a secret has been moved into the OS keychain (or private `0600` store).
pub const KEYCHAIN_SENTINEL: &str = "__keychain__";

/// Keychain service identifier for ColimaUI desktop secrets.
pub const SERVICE_NAME: &str = "com.colimaui.desktop.secrets";

const SUPPORTED_SECRET_PROVIDERS: &[&str] = &[
    "default",
    "anthropic",
    "openai",
    "openai-compatible",
    "gemini",
    "ollama-cloud",
    "ollama-local",
];

const MAX_SECRETS_FILE_BYTES: u64 = 1024 * 1024;
#[cfg(target_os = "macos")]
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

static FILE_STORE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

#[cfg(test)]
pub(crate) static TEST_SECRET_STORE_GUARD: tokio::sync::Mutex<()> =
    tokio::sync::Mutex::const_new(());

/// Summary of the active secret storage backend and migration status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SecretStorageStatus {
    pub backend: String,
    pub stored_providers: Vec<String>,
    pub migrated_count: usize,
    pub plaintext_remaining: usize,
}

#[derive(Debug, Serialize, Deserialize)]
struct PrivateSecretsFile {
    version: u32,
    secrets: BTreeMap<String, String>,
}

impl Default for PrivateSecretsFile {
    fn default() -> Self {
        Self {
            version: 1,
            secrets: BTreeMap::new(),
        }
    }
}

/// Supported provider IDs tracked in [`SecretStorageStatus::stored_providers`].
pub fn supported_secret_providers() -> &'static [&'static str] {
    SUPPORTED_SECRET_PROVIDERS
}

/// Returns `true` when `val` is a storage sentinel rather than a real API key.
pub fn is_secret_sentinel(val: &str) -> bool {
    let trimmed = val.trim();
    trimmed == KEYCHAIN_SENTINEL || trimmed == "[REDACTED]"
}

/// Map an `app_settings` key (`"ai_api_key"` or `"ai_api_key.<provider>"`) to
/// its secret provider identifier (`"default"` or `"<provider>"`).
pub fn setting_key_to_provider(key: &str) -> Option<&str> {
    let trimmed = key.trim();
    if trimmed == "ai_api_key" {
        return Some("default");
    }
    trimmed
        .strip_prefix("ai_api_key.")
        .filter(|rest| !rest.is_empty())
}

/// Map a secret provider identifier back to its SQLite `app_settings` key.
pub fn provider_to_setting_key(provider: &str) -> String {
    let trimmed = provider.trim();
    if trimmed.is_empty() || trimmed == "default" {
        "ai_api_key".to_string()
    } else {
        format!("ai_api_key.{trimmed}")
    }
}

fn is_valid_account_name(account: &str) -> bool {
    !account.is_empty()
        && account.len() <= 64
        && !account.contains("..")
        && account
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn normalize_secret_account(key_or_provider: &str) -> Result<String, String> {
    let trimmed = key_or_provider.trim();
    if trimmed.is_empty() {
        return Err("Secret provider/key must not be empty".to_string());
    }
    let account = setting_key_to_provider(trimmed).unwrap_or(trimmed);
    if !is_valid_account_name(account) {
        return Err(format!(
            "Invalid secret provider identifier: {:?}",
            key_or_provider
        ));
    }
    Ok(account.to_string())
}

fn normalize_supported_provider(provider: &str) -> Result<String, String> {
    let trimmed = provider.trim();
    let mapped = match trimmed {
        "" | "ai_api_key" | "default" => "default",
        "ollama" => "ollama-local",
        other => setting_key_to_provider(other).unwrap_or(other),
    };
    if SUPPORTED_SECRET_PROVIDERS.contains(&mapped) {
        Ok(mapped.to_string())
    } else {
        Err(format!("Unsupported AI secret provider: {:?}", provider))
    }
}

fn test_secrets_file_path() -> PathBuf {
    std::env::temp_dir().join(format!("cui-test-secrets-{}.json", std::process::id()))
}

fn prod_fallback_file_path() -> PathBuf {
    path_util::app_data_dir().join("secrets.json")
}

fn active_file_store_path() -> PathBuf {
    if path_util::is_test_environment() {
        test_secrets_file_path()
    } else {
        prod_fallback_file_path()
    }
}

fn read_private_store_at(path: &Path) -> Result<PrivateSecretsFile, String> {
    if !path.exists() {
        return Ok(PrivateSecretsFile::default());
    }
    let raw = crate::instance_reader::read_bounded_file(path, MAX_SECRETS_FILE_BYTES)
        .map_err(|e| format!("Failed to read secret store: {e}"))?;
    if raw.trim().is_empty() {
        return Ok(PrivateSecretsFile::default());
    }
    serde_json::from_str(&raw).map_err(|e| format!("Invalid secret store JSON: {e}"))
}

fn write_private_store_at(path: &Path, store: &PrivateSecretsFile) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(store)
        .map_err(|e| format!("Failed to serialize secret store: {e}"))?;
    path_util::write_private_file(path, &bytes)
        .map_err(|e| format!("Failed to write private secret store: {e}"))
}

fn store_in_file_at(path: &Path, account: &str, value: &str) -> Result<(), String> {
    let _guard = FILE_STORE_LOCK
        .lock()
        .map_err(|_| "Secret store lock poisoned".to_string())?;
    let mut store = read_private_store_at(path)?;
    store.secrets.insert(account.to_string(), value.to_string());
    write_private_store_at(path, &store)
}

fn load_from_file_at(path: &Path, account: &str) -> Result<Option<String>, String> {
    let _guard = FILE_STORE_LOCK
        .lock()
        .map_err(|_| "Secret store lock poisoned".to_string())?;
    let store = read_private_store_at(path)?;
    Ok(store
        .secrets
        .get(account)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()))
}

fn delete_from_file_at(path: &Path, account: &str) -> Result<(), String> {
    let _guard = FILE_STORE_LOCK
        .lock()
        .map_err(|_| "Secret store lock poisoned".to_string())?;
    if !path.exists() {
        return Ok(());
    }
    let mut store = read_private_store_at(path)?;
    if store.secrets.remove(account).is_some() {
        write_private_store_at(path, &store)?;
    }
    Ok(())
}

fn list_file_store_accounts_at(path: &Path) -> Vec<String> {
    let Ok(_guard) = FILE_STORE_LOCK.lock() else {
        return Vec::new();
    };
    read_private_store_at(path).map_or_else(
        |_| Vec::new(),
        |s| {
            s.secrets
                .into_iter()
                .filter(|(_, v)| !v.trim().is_empty())
                .map(|(k, _)| k)
                .collect()
        },
    )
}

#[cfg(target_os = "macos")]
fn macos_store_secret(account: &str, value: &str) -> Result<(), String> {
    use security_framework::passwords::set_generic_password;
    let fallback_path = prod_fallback_file_path();
    match set_generic_password(SERVICE_NAME, account, value.as_bytes()) {
        Ok(()) => {
            let _ = delete_from_file_at(&fallback_path, account);
            Ok(())
        }
        Err(err) => {
            eprintln!(
                "[secret_store] macOS Keychain unavailable (code {}), falling back to 0600 secrets.json",
                err.code()
            );
            store_in_file_at(&fallback_path, account, value)
        }
    }
}

#[cfg(target_os = "macos")]
fn macos_load_secret(account: &str) -> Result<Option<String>, String> {
    use security_framework::passwords::get_generic_password;
    let fallback_path = prod_fallback_file_path();
    match get_generic_password(SERVICE_NAME, account) {
        Ok(bytes) => {
            let val = String::from_utf8(bytes)
                .map_err(|_| "Stored keychain secret is not valid UTF-8".to_string())?;
            let trimmed = val.trim();
            if trimmed.is_empty() {
                load_from_file_at(&fallback_path, account)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Err(_) => load_from_file_at(&fallback_path, account),
    }
}

#[cfg(target_os = "macos")]
fn macos_delete_secret(account: &str) -> Result<(), String> {
    use security_framework::passwords::delete_generic_password;
    let fallback_path = prod_fallback_file_path();
    if let Err(err) = delete_generic_password(SERVICE_NAME, account) {
        if err.code() != ERR_SEC_ITEM_NOT_FOUND {
            eprintln!(
                "[secret_store] macOS Keychain delete returned code {}, cleaning fallback store",
                err.code()
            );
        }
    }
    delete_from_file_at(&fallback_path, account)
}

#[cfg(target_os = "linux")]
fn linux_secret_tool_available() -> bool {
    let bin = path_util::resolve_binary("secret-tool");
    let mut cmd = std::process::Command::new(bin);
    cmd.arg("--version");
    path_util::apply_path_to_cmd(&mut cmd);
    cmd.output().is_ok_and(|o| o.status.success())
}

#[cfg(target_os = "linux")]
fn linux_store_secret(account: &str, value: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let fallback_path = prod_fallback_file_path();
    let bin = path_util::resolve_binary("secret-tool");
    let label = format!("ColimaUI AI Key ({account})");
    let mut cmd = Command::new(bin);
    // Secret value is piped strictly via stdin — NEVER passed in argv.
    cmd.args([
        "store",
        "--label",
        &label,
        "service",
        SERVICE_NAME,
        "account",
        account,
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    path_util::apply_path_to_cmd(&mut cmd);

    if let Ok(mut child) = cmd.spawn() {
        let write_ok = child
            .stdin
            .take()
            .is_some_and(|mut stdin| stdin.write_all(value.as_bytes()).is_ok());
        if write_ok && child.wait().is_ok_and(|s| s.success()) {
            let _ = delete_from_file_at(&fallback_path, account);
            return Ok(());
        }
    }

    store_in_file_at(&fallback_path, account, value)
}

#[cfg(target_os = "linux")]
fn linux_load_secret(account: &str) -> Result<Option<String>, String> {
    use std::process::{Command, Stdio};

    let fallback_path = prod_fallback_file_path();
    let bin = path_util::resolve_binary("secret-tool");
    let mut cmd = Command::new(bin);
    cmd.args(["lookup", "service", SERVICE_NAME, "account", account])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    path_util::apply_path_to_cmd(&mut cmd);

    if let Ok(output) = cmd.output() {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout)
                .trim_end_matches(&['\r', '\n'][..])
                .trim()
                .to_string();
            if !text.is_empty() {
                return Ok(Some(text));
            }
        }
    }

    load_from_file_at(&fallback_path, account)
}

#[cfg(target_os = "linux")]
fn linux_delete_secret(account: &str) -> Result<(), String> {
    use std::process::{Command, Stdio};

    let fallback_path = prod_fallback_file_path();
    let bin = path_util::resolve_binary("secret-tool");
    let mut cmd = Command::new(bin);
    cmd.args(["clear", "service", SERVICE_NAME, "account", account])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    path_util::apply_path_to_cmd(&mut cmd);
    let _ = cmd.status();

    delete_from_file_at(&fallback_path, account)
}

/// Store a non-empty secret value for `key` (setting key or provider name).
///
/// In test environments (`path_util::is_test_environment()`), writes strictly to
/// a process-isolated `0600` file under `std::env::temp_dir()`.
pub fn store_secret(key: &str, value: &str) -> Result<(), String> {
    let account = normalize_secret_account(key)?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("Secret value must not be empty".to_string());
    }
    if is_secret_sentinel(trimmed) {
        return Err("Cannot store secret placeholder sentinel as an API key".to_string());
    }

    if path_util::is_test_environment() {
        return store_in_file_at(&test_secrets_file_path(), &account, trimmed);
    }

    #[cfg(target_os = "macos")]
    {
        macos_store_secret(&account, trimmed)
    }
    #[cfg(target_os = "linux")]
    {
        linux_store_secret(&account, trimmed)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        store_in_file_at(&prod_fallback_file_path(), &account, trimmed)
    }
}

/// Load a stored secret for `key` (setting key or provider name).
pub fn load_secret(key: &str) -> Result<Option<String>, String> {
    let account = normalize_secret_account(key)?;

    if path_util::is_test_environment() {
        return load_from_file_at(&test_secrets_file_path(), &account);
    }

    #[cfg(target_os = "macos")]
    {
        macos_load_secret(&account)
    }
    #[cfg(target_os = "linux")]
    {
        linux_load_secret(&account)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        load_from_file_at(&prod_fallback_file_path(), &account)
    }
}

/// Delete any stored secret for `key` (setting key or provider name).
pub fn delete_secret(key: &str) -> Result<(), String> {
    let account = normalize_secret_account(key)?;

    if path_util::is_test_environment() {
        return delete_from_file_at(&test_secrets_file_path(), &account);
    }

    #[cfg(target_os = "macos")]
    {
        macos_delete_secret(&account)
    }
    #[cfg(target_os = "linux")]
    {
        linux_delete_secret(&account)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        delete_from_file_at(&prod_fallback_file_path(), &account)
    }
}

/// Returns `true` if a non-empty secret is stored for `key`.
pub fn has_secret(key: &str) -> bool {
    matches!(load_secret(key), Ok(Some(val)) if !val.trim().is_empty() && !is_secret_sentinel(&val))
}

fn load_non_sentinel_secret(key: &str) -> Option<String> {
    load_secret(key)
        .ok()
        .flatten()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty() && !is_secret_sentinel(v))
}

/// Resolve an API key from either an explicit literal or the OS secret store
/// when `raw_or_sentinel` is empty or a sentinel (`"__keychain__"` / `"[REDACTED]"`).
pub fn resolve_api_key(provider: &str, raw_or_sentinel: &str) -> String {
    let trimmed = raw_or_sentinel.trim();
    if !trimmed.is_empty() && !is_secret_sentinel(trimmed) {
        return trimmed.to_string();
    }

    let prov = provider.trim();
    if !prov.is_empty() {
        if let Some(val) = load_non_sentinel_secret(prov) {
            return val;
        }
        if prov == "ollama" {
            if let Some(val) = load_non_sentinel_secret("ollama-local") {
                return val;
            }
        }
    }

    if prov != "ollama-local" && prov != "ollama" {
        if let Some(val) = load_non_sentinel_secret("default") {
            return val;
        }
    }

    String::new()
}

fn ensure_app_settings_table(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS app_settings (
            setting_key TEXT PRIMARY KEY,
            setting_value TEXT NOT NULL,
            updated_at TEXT DEFAULT (datetime('now'))
        );
        ",
    )
    .map_err(|e| format!("Failed to prepare app_settings table: {e}"))
}

fn with_optional_settings_db<T, F>(create_if_missing: bool, f: F) -> Result<Option<T>, String>
where
    F: FnOnce(&Connection) -> Result<T, String>,
{
    if let Ok(db_mutex) = std::panic::catch_unwind(crate::commands::knowledge_bank::get_db) {
        let conn = db_mutex
            .lock()
            .map_err(|_| "Knowledge bank DB lock poisoned".to_string())?;
        return f(&conn).map(Some);
    }

    let db_path = crate::commands::knowledge_bank::db_path();
    if !db_path.exists() && !create_if_missing {
        return Ok(None);
    }

    if let Some(parent) = db_path.parent() {
        let _ = path_util::ensure_private_dir(parent);
    }
    let conn =
        Connection::open(&db_path).map_err(|e| format!("Failed to open knowledge.db: {e}"))?;
    path_util::set_private_file_permissions(&db_path);
    ensure_app_settings_table(&conn)?;
    f(&conn).map(Some)
}

/// Migrate any plaintext `ai_api_key` / `ai_api_key.*` rows in the provided SQLite
/// connection into the secret store and replace their SQLite values with [`KEYCHAIN_SENTINEL`].
pub fn migrate_plaintext_settings_on_conn(conn: &Connection) -> Result<usize, String> {
    ensure_app_settings_table(conn)?;
    let mut stmt = conn
        .prepare(
            "SELECT setting_key, setting_value FROM app_settings
             WHERE setting_key = 'ai_api_key' OR setting_key LIKE 'ai_api_key.%'",
        )
        .map_err(|e| format!("Failed to query app_settings: {e}"))?;

    let rows: Vec<(String, String)> = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("Failed to read app_settings: {e}"))?
        .filter_map(Result::ok)
        .collect();

    let mut migrated = 0usize;
    for (key, value) in rows {
        let trimmed = value.trim();
        if trimmed.is_empty() || is_secret_sentinel(trimmed) {
            continue;
        }
        store_secret(&key, trimmed)?;
        conn.execute(
            "UPDATE app_settings SET setting_value = ?1, updated_at = datetime('now') WHERE setting_key = ?2",
            params![KEYCHAIN_SENTINEL, key],
        )
        .map_err(|e| format!("Failed to replace plaintext setting with sentinel: {e}"))?;
        migrated += 1;
    }

    Ok(migrated)
}

/// Migrate any plaintext `ai_api_key` / `ai_api_key.*` entries in `knowledge.db::app_settings`
/// into the OS secret store and overwrite those SQLite rows with `"__keychain__"`.
pub fn migrate_plaintext_settings_to_keychain() -> Result<usize, String> {
    let migrated = with_optional_settings_db(false, migrate_plaintext_settings_on_conn)?;
    Ok(migrated.unwrap_or(0))
}

fn inspect_db_counts_on_conn(conn: &Connection) -> Result<(usize, usize), String> {
    let has_table: bool = conn
        .query_row(
            "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'app_settings'",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if !has_table {
        return Ok((0, 0));
    }

    let mut stmt = conn
        .prepare(
            "SELECT setting_key, setting_value FROM app_settings
             WHERE setting_key = 'ai_api_key' OR setting_key LIKE 'ai_api_key.%'",
        )
        .map_err(|e| format!("Failed to query app_settings: {e}"))?;

    let rows: Vec<(String, String)> = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("Failed to read app_settings: {e}"))?
        .filter_map(Result::ok)
        .collect();

    let mut migrated_count = 0usize;
    let mut plaintext_remaining = 0usize;
    for (_key, value) in rows {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == KEYCHAIN_SENTINEL {
            migrated_count += 1;
        } else if !is_secret_sentinel(trimmed) {
            plaintext_remaining += 1;
        }
    }

    Ok((migrated_count, plaintext_remaining))
}

fn active_backend_label() -> String {
    if path_util::is_test_environment() {
        return "test-file".to_string();
    }
    #[cfg(target_os = "macos")]
    {
        if !list_file_store_accounts_at(&prod_fallback_file_path()).is_empty() {
            "macos-keychain+private-file".to_string()
        } else {
            "macos-keychain".to_string()
        }
    }
    #[cfg(target_os = "linux")]
    {
        if linux_secret_tool_available() {
            "linux-secret-service".to_string()
        } else {
            "private-file".to_string()
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        "private-file".to_string()
    }
}

/// Inspect current secret storage status synchronously without modifying secrets or DB state.
pub fn secret_storage_status_sync() -> Result<SecretStorageStatus, String> {
    let mut stored_set = BTreeSet::new();
    for provider in SUPPORTED_SECRET_PROVIDERS {
        if has_secret(provider) {
            stored_set.insert((*provider).to_string());
        }
    }
    for extra in list_file_store_accounts_at(&active_file_store_path()) {
        stored_set.insert(extra);
    }

    let (migrated_count, plaintext_remaining) =
        with_optional_settings_db(false, inspect_db_counts_on_conn)?.unwrap_or((0, 0));

    Ok(SecretStorageStatus {
        backend: active_backend_label(),
        stored_providers: stored_set.into_iter().collect(),
        migrated_count,
        plaintext_remaining,
    })
}

fn sync_setting_sentinel_in_db(provider: &str, sentinel_or_empty: &str) -> Result<(), String> {
    let setting_key = provider_to_setting_key(provider);
    let _ = with_optional_settings_db(true, |conn| {
        conn.execute(
            "INSERT INTO app_settings (setting_key, setting_value, updated_at) VALUES (?1, ?2, datetime('now'))
             ON CONFLICT(setting_key) DO UPDATE SET setting_value = excluded.setting_value, updated_at = datetime('now')",
            params![setting_key, sentinel_or_empty],
        )
        .map_err(|e| format!("Failed to update app_settings sentinel: {e}"))?;

        let active_provider: Option<String> = conn
            .query_row(
                "SELECT setting_value FROM app_settings WHERE setting_key = 'ai_provider'",
                [],
                |row| row.get(0),
            )
            .ok();

        if provider != "default" && active_provider.as_deref() == Some(provider) {
            conn.execute(
                "INSERT INTO app_settings (setting_key, setting_value, updated_at) VALUES ('ai_api_key', ?1, datetime('now'))
                 ON CONFLICT(setting_key) DO UPDATE SET setting_value = excluded.setting_value, updated_at = datetime('now')",
                params![sentinel_or_empty],
            )
            .map_err(|e| format!("Failed to update active ai_api_key sentinel: {e}"))?;
        }
        Ok(())
    })?;
    Ok(())
}

/// Inspect OS keychain / private secret storage backend and migration status.
#[tauri::command]
pub async fn get_secret_storage_status() -> Result<SecretStorageStatus, String> {
    crate::helpers::run_blocking(secret_storage_status_sync).await
}

/// Save an AI provider API key directly into the OS keychain (or `0600` private fallback)
/// and store `"__keychain__"` in SQLite `app_settings`.
#[tauri::command]
pub async fn save_ai_secret(
    provider: String,
    api_key: String,
) -> Result<SecretStorageStatus, String> {
    let provider_norm = normalize_supported_provider(&provider)?;
    let target_for_activity = provider_norm.clone();

    let result = crate::helpers::run_blocking(move || {
        let trimmed = api_key.trim();
        if trimmed.is_empty() {
            return Err("API key must not be empty".to_string());
        }
        if is_secret_sentinel(trimmed) {
            return Err("Cannot store a placeholder sentinel as an API key".to_string());
        }
        store_secret(&provider_norm, trimmed)?;
        sync_setting_sentinel_in_db(&provider_norm, KEYCHAIN_SENTINEL)?;
        secret_storage_status_sync()
    })
    .await;

    activity::record(
        ActivityEntry::new(
            ActivityKind::Config,
            "save",
            "ai_secret",
            &target_for_activity,
        )
        .named(&target_for_activity)
        .detail(if result.is_ok() {
            "Stored AI API key in OS keychain".to_string()
        } else {
            String::new()
        })
        .outcome_of(&result),
    );

    result
}

/// Delete a provider API key from the OS keychain and clear its SQLite sentinel.
#[tauri::command]
pub async fn delete_ai_secret(provider: String) -> Result<SecretStorageStatus, String> {
    let provider_norm = normalize_supported_provider(&provider)?;
    let target_for_activity = provider_norm.clone();

    let result = crate::helpers::run_blocking(move || {
        delete_secret(&provider_norm)?;
        sync_setting_sentinel_in_db(&provider_norm, "")?;
        secret_storage_status_sync()
    })
    .await;

    activity::record(
        ActivityEntry::new(
            ActivityKind::Config,
            "delete",
            "ai_secret",
            &target_for_activity,
        )
        .named(&target_for_activity)
        .detail(if result.is_ok() {
            "Deleted AI API key from OS keychain".to_string()
        } else {
            String::new()
        })
        .outcome_of(&result),
    );

    result
}

/// Migrate all remaining plaintext `ai_api_key*` rows in SQLite `app_settings` into
/// the OS keychain and replace their SQLite rows with `"__keychain__"`.
#[tauri::command]
pub async fn migrate_ai_secrets_to_keychain() -> Result<SecretStorageStatus, String> {
    let result = crate::helpers::run_blocking(|| {
        let newly_migrated = migrate_plaintext_settings_to_keychain()?;
        let status = secret_storage_status_sync()?;
        Ok((newly_migrated, status))
    })
    .await;

    let status_res = result
        .as_ref()
        .map(|(_, st)| st.clone())
        .map_err(Clone::clone);
    activity::record(
        ActivityEntry::new(ActivityKind::Config, "migrate", "ai_secret", "app_settings")
            .detail(match &result {
                Ok((count, st)) => format!(
                    "Migrated {count} plaintext AI key(s) to OS keychain ({} stored)",
                    st.stored_providers.len()
                ),
                Err(_) => String::new(),
            })
            .outcome_of(&status_res),
    );

    result.map(|(_, st)| st)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn lock_test_store() -> tokio::sync::MutexGuard<'static, ()> {
        TEST_SECRET_STORE_GUARD.blocking_lock()
    }

    fn clean_test_store() {
        let p = test_secrets_file_path();
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn sentinel_detection_matches_keychain_and_redacted() {
        assert!(is_secret_sentinel(KEYCHAIN_SENTINEL));
        assert!(is_secret_sentinel("  __keychain__  "));
        assert!(is_secret_sentinel("[REDACTED]"));
        assert!(!is_secret_sentinel(""));
        assert!(!is_secret_sentinel("sk-ant-real-key"));
    }

    #[test]
    fn setting_key_mapping_roundtrips_default_and_providers() {
        assert_eq!(setting_key_to_provider("ai_api_key"), Some("default"));
        assert_eq!(
            setting_key_to_provider("ai_api_key.anthropic"),
            Some("anthropic")
        );
        assert_eq!(
            setting_key_to_provider("ai_api_key.openai-compatible"),
            Some("openai-compatible")
        );
        assert_eq!(setting_key_to_provider("ai_api_key."), None);
        assert_eq!(setting_key_to_provider("ai_model.anthropic"), None);

        assert_eq!(provider_to_setting_key("default"), "ai_api_key");
        assert_eq!(provider_to_setting_key(""), "ai_api_key");
        assert_eq!(provider_to_setting_key("gemini"), "ai_api_key.gemini");
    }

    #[test]
    fn test_environment_store_roundtrip_uses_isolated_0600_temp_file() {
        let _guard = lock_test_store();
        clean_test_store();

        assert!(path_util::is_test_environment());
        store_secret("anthropic", "sk-ant-test-secret-123").expect("store secret");
        store_secret("ai_api_key.openai", "sk-oai-test-456").expect("store scoped key");

        let path = test_secrets_file_path();
        assert!(path.exists(), "isolated temp secret store must exist");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "secret file must be mode 0600");

        assert_eq!(
            load_secret("ai_api_key.anthropic").unwrap(),
            Some("sk-ant-test-secret-123".to_string())
        );
        assert_eq!(
            load_secret("openai").unwrap(),
            Some("sk-oai-test-456".to_string())
        );
        assert!(has_secret("anthropic"));
        assert!(!has_secret("gemini"));

        delete_secret("anthropic").expect("delete secret");
        assert!(!has_secret("anthropic"));
        assert_eq!(load_secret("anthropic").unwrap(), None);

        clean_test_store();
    }

    #[test]
    fn store_secret_rejects_empty_sentinel_and_traversal_keys() {
        let _guard = lock_test_store();
        clean_test_store();

        assert!(store_secret("anthropic", "").is_err());
        assert!(store_secret("anthropic", KEYCHAIN_SENTINEL).is_err());
        assert!(store_secret("anthropic", "[REDACTED]").is_err());
        assert!(store_secret("../escape", "sk-123").is_err());
        assert!(store_secret("foo/bar", "sk-123").is_err());
    }

    #[test]
    fn resolve_api_key_prefers_explicit_then_provider_then_default() {
        let _guard = lock_test_store();
        clean_test_store();

        store_secret("default", "sk-default-legacy").unwrap();
        store_secret("anthropic", "sk-ant-scoped").unwrap();

        assert_eq!(
            resolve_api_key("anthropic", "sk-ant-override"),
            "sk-ant-override"
        );
        assert_eq!(
            resolve_api_key("anthropic", KEYCHAIN_SENTINEL),
            "sk-ant-scoped"
        );
        assert_eq!(resolve_api_key("anthropic", "[REDACTED]"), "sk-ant-scoped");
        assert_eq!(resolve_api_key("anthropic", ""), "sk-ant-scoped");

        // Unscoped provider falls back to default when sentinel or empty
        assert_eq!(
            resolve_api_key("openai", KEYCHAIN_SENTINEL),
            "sk-default-legacy"
        );
        // Local Ollama never falls back to a remote cloud default key
        assert_eq!(resolve_api_key("ollama-local", ""), "");

        clean_test_store();
    }

    #[test]
    fn migrate_plaintext_settings_on_conn_moves_keys_and_writes_sentinel() {
        let _guard = lock_test_store();
        clean_test_store();

        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        ensure_app_settings_table(&conn).unwrap();
        conn.execute(
            "INSERT INTO app_settings (setting_key, setting_value) VALUES
             ('ai_api_key', 'sk-legacy-default'),
             ('ai_api_key.anthropic', 'sk-ant-secret-999'),
             ('ai_api_key.openai', '__keychain__'),
             ('ai_api_key.gemini', '[REDACTED]'),
             ('ai_api_key.ollama-local', ''),
             ('ai_provider', 'anthropic')",
            [],
        )
        .unwrap();

        let migrated = migrate_plaintext_settings_on_conn(&conn).expect("migration succeeds");
        assert_eq!(migrated, 2);

        // Plaintext rows replaced by sentinel
        let def_val: String = conn
            .query_row(
                "SELECT setting_value FROM app_settings WHERE setting_key = 'ai_api_key'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let ant_val: String = conn
            .query_row(
                "SELECT setting_value FROM app_settings WHERE setting_key = 'ai_api_key.anthropic'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let oai_val: String = conn
            .query_row(
                "SELECT setting_value FROM app_settings WHERE setting_key = 'ai_api_key.openai'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let gem_val: String = conn
            .query_row(
                "SELECT setting_value FROM app_settings WHERE setting_key = 'ai_api_key.gemini'",
                [],
                |r| r.get(0),
            )
            .unwrap();

        assert_eq!(def_val, KEYCHAIN_SENTINEL);
        assert_eq!(ant_val, KEYCHAIN_SENTINEL);
        assert_eq!(oai_val, KEYCHAIN_SENTINEL);
        assert_eq!(gem_val, "[REDACTED]");

        assert_eq!(
            load_secret("default").unwrap(),
            Some("sk-legacy-default".to_string())
        );
        assert_eq!(
            load_secret("anthropic").unwrap(),
            Some("sk-ant-secret-999".to_string())
        );
        assert_eq!(load_secret("gemini").unwrap(), None);

        // Idempotent second run migrates 0 rows
        assert_eq!(migrate_plaintext_settings_on_conn(&conn).unwrap(), 0);

        let (migrated_count, plaintext_remaining) = inspect_db_counts_on_conn(&conn).unwrap();
        assert_eq!(migrated_count, 3);
        assert_eq!(plaintext_remaining, 0);

        clean_test_store();
    }

    #[test]
    fn normalize_supported_provider_rejects_unknown_providers() {
        assert_eq!(
            normalize_supported_provider("anthropic").unwrap(),
            "anthropic"
        );
        assert_eq!(
            normalize_supported_provider("ai_api_key").unwrap(),
            "default"
        );
        assert_eq!(
            normalize_supported_provider("ai_api_key.gemini").unwrap(),
            "gemini"
        );
        assert_eq!(
            normalize_supported_provider("ollama").unwrap(),
            "ollama-local"
        );
        assert!(normalize_supported_provider("evil-provider").is_err());
        assert!(normalize_supported_provider("../etc/passwd").is_err());
    }
}
