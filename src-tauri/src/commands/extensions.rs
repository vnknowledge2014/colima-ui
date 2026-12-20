//! Declarative Safe Extensions (`Podbag P2`).
//!
//! Zero arbitrary JavaScript, WASM, or shell execution: extensions are declarative
//! YAML or JSON manifests persisted privately (`0600`) under `<app_data_dir>/extensions/`.
//! Actions execute strictly through GraphProtocol (`active_gateway().execute_local`)
//! with strict GraphQL identifier validation, a privileged/secret op denylist, and
//! W3C VC v2.0 hybrid PQC execution receipts.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::gap::{GapExecuteRequest, active_gateway};
use crate::path_util::{app_data_dir, ensure_private_dir, is_test_environment, write_private_file};
use crate::validation::assert_path_within;

const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_ACTIONS_PER_EXTENSION: usize = 16;
const MAX_WIDGETS_PER_EXTENSION: usize = 6;
const MAX_USER_EXTENSIONS: usize = 64;
const STATE_FILE_NAME: &str = "_state.json";

const ALLOWED_CATEGORIES: &[&str] = &[
    "observability",
    "security",
    "networking",
    "kubernetes",
    "workflow",
    "custom",
];

/// Privileged, recursive, secret-reading, or cluster-federation ops that no
/// declarative extension may invoke.
const DENIED_EXTENSION_OPS: &[&str] = &[
    "extensionInstall",
    "extensionRemove",
    "extensionSetEnabled",
    "extensionRunAction",
    "sandboxExecute",
    "sandboxExecuteApproved",
    "setting",
    "allSettings",
    "setSetting",
    "subscriptionStore",
    "subscriptionClear",
    "gapSetPeerInbound",
    "gapSetResponseCache",
    "gapLanAcceptQr",
    "gapLanPromotePeer",
    "gapLanRevokePeer",
    "gapReloadBranch",
    "gapSetTransportModes",
    "cliInstall",
];

/// Mutating operation prefixes banned on read-only dashboard `widgets`.
const MUTATING_WIDGET_PREFIXES: &[&str] = &[
    "set",
    "save",
    "delete",
    "remove",
    "create",
    "start",
    "stop",
    "restart",
    "pause",
    "unpause",
    "prune",
    "apply",
    "scale",
    "exec",
    "migrate",
    "pull",
    "tag",
    "import",
    "buildxCreate",
    "buildxUse",
    "buildxRemove",
    "extension",
    "labVerify",
    "labReset",
    "aiChat",
    "aiHeadless",
    "aiSave",
    "aiClear",
    "aiConversation",
    "container",
    "sandboxCreate",
    "sandboxApply",
    "sandboxDestroy",
];

const fn default_true() -> bool {
    true
}

fn default_category() -> String {
    "custom".to_owned()
}

fn default_kind() -> String {
    "query".to_owned()
}

fn default_version() -> String {
    "1.0.0".to_owned()
}

fn default_author() -> String {
    "Community".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionAction {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    pub gap_op: String,
    #[serde(default)]
    pub default_input: Value,
    #[serde(default = "default_true")]
    pub require_confirm: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionWidget {
    pub id: String,
    pub title: String,
    pub gap_op: String,
    #[serde(default)]
    pub value_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionManifest {
    pub id: String,
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_author")]
    pub author: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default)]
    pub actions: Vec<ExtensionAction>,
    #[serde(default)]
    pub widgets: Vec<ExtensionWidget>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub category: String,
    pub actions: Vec<ExtensionAction>,
    pub widgets: Vec<ExtensionWidget>,
    pub built_in: bool,
    pub enabled: bool,
    pub source: String,
    pub installed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionValidationReport {
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub manifest: Option<ExtensionManifest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionActionResult {
    pub extension_id: String,
    pub action_id: String,
    pub gap_op: String,
    pub ok: bool,
    pub data: Value,
    pub receipt_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredUserExtension {
    installed_at: String,
    manifest: ExtensionManifest,
}

/// Curated declarative packs bundled into ColimaUI.
pub fn builtin_extensions() -> Vec<ExtensionManifest> {
    vec![
        ExtensionManifest {
            id: "container-health-pack".to_owned(),
            name: "Container Health Pack".to_owned(),
            version: "1.0.0".to_owned(),
            description: "Quick read-only container/image inventory plus confirmed unused-image prune.".to_owned(),
            author: "ColimaUI".to_owned(),
            category: "observability".to_owned(),
            actions: vec![
                ExtensionAction {
                    id: "list-containers".to_owned(),
                    label: "List Containers".to_owned(),
                    description: "Inspect active and exited containers via Docker branch.".to_owned(),
                    kind: "query".to_owned(),
                    gap_op: "containers".to_owned(),
                    default_input: json!({ "all": true }),
                    require_confirm: false,
                },
                ExtensionAction {
                    id: "list-images".to_owned(),
                    label: "List Images".to_owned(),
                    description: "Inspect pulled container images and sizes.".to_owned(),
                    kind: "query".to_owned(),
                    gap_op: "images".to_owned(),
                    default_input: json!({}),
                    require_confirm: false,
                },
                ExtensionAction {
                    id: "prune-images".to_owned(),
                    label: "Prune Dangling Images".to_owned(),
                    description: "Reclaim unused dangling image layers cleanly.".to_owned(),
                    kind: "mutation".to_owned(),
                    gap_op: "pruneImages".to_owned(),
                    default_input: json!({}),
                    require_confirm: true,
                },
            ],
            widgets: vec![ExtensionWidget {
                id: "containers-count".to_owned(),
                title: "Running Containers".to_owned(),
                gap_op: "containers".to_owned(),
                value_path: "length".to_owned(),
            }],
        },
        ExtensionManifest {
            id: "k8s-ops-pack".to_owned(),
            name: "Kubernetes Ops Pack".to_owned(),
            version: "1.0.0".to_owned(),
            description: "Declarative cluster visibility across pods, namespaces, and OpenShift routes.".to_owned(),
            author: "ColimaUI".to_owned(),
            category: "kubernetes".to_owned(),
            actions: vec![
                ExtensionAction {
                    id: "list-pods".to_owned(),
                    label: "List Pods".to_owned(),
                    description: "Fetch Kubernetes pods across all namespaces.".to_owned(),
                    kind: "query".to_owned(),
                    gap_op: "k8sPods".to_owned(),
                    default_input: json!({ "namespace": "all" }),
                    require_confirm: false,
                },
                ExtensionAction {
                    id: "list-namespaces".to_owned(),
                    label: "List Namespaces".to_owned(),
                    description: "Enumerate cluster namespaces.".to_owned(),
                    kind: "query".to_owned(),
                    gap_op: "k8sNamespaces".to_owned(),
                    default_input: json!({}),
                    require_confirm: false,
                },
                ExtensionAction {
                    id: "check-routes".to_owned(),
                    label: "Check OpenShift Routes".to_owned(),
                    description: "Probe route.openshift.io CRD availability and routes.".to_owned(),
                    kind: "query".to_owned(),
                    gap_op: "k8sRoutes".to_owned(),
                    default_input: json!({ "namespace": "all" }),
                    require_confirm: false,
                },
            ],
            widgets: vec![ExtensionWidget {
                id: "pods-count".to_owned(),
                title: "Cluster Pods".to_owned(),
                gap_op: "k8sPods".to_owned(),
                value_path: "length".to_owned(),
            }],
        },
        ExtensionManifest {
            id: "gap-audit-pack".to_owned(),
            name: "GraphProtocol Audit Pack".to_owned(),
            version: "1.0.0".to_owned(),
            description: "Inspect GAP v1.5.0 supergraph health, PQC receipts, transports, CUA, and four-eyes approvals.".to_owned(),
            author: "ColimaUI".to_owned(),
            category: "security".to_owned(),
            actions: vec![
                ExtensionAction {
                    id: "gateway-status".to_owned(),
                    label: "Gateway Status".to_owned(),
                    description: "Inspect supergraph generation, operation count, and PQC key IDs.".to_owned(),
                    kind: "query".to_owned(),
                    gap_op: "gapStatus".to_owned(),
                    default_input: json!({}),
                    require_confirm: false,
                },
                ExtensionAction {
                    id: "recent-receipts".to_owned(),
                    label: "Recent PQC Receipts".to_owned(),
                    description: "Fetch the latest signed W3C VC v2.0 execution receipts.".to_owned(),
                    kind: "query".to_owned(),
                    gap_op: "gapReceipts".to_owned(),
                    default_input: json!({ "limit": 10 }),
                    require_confirm: false,
                },
                ExtensionAction {
                    id: "transport-status".to_owned(),
                    label: "Transport Status".to_owned(),
                    description: "Inspect active UDS IPC and offline PQC LAN listeners.".to_owned(),
                    kind: "query".to_owned(),
                    gap_op: "gapTransportStatus".to_owned(),
                    default_input: json!({}),
                    require_confirm: false,
                },
                ExtensionAction {
                    id: "pending-approvals".to_owned(),
                    label: "Pending Approvals".to_owned(),
                    description: "Review pending Cedar four-eyes approval requests.".to_owned(),
                    kind: "query".to_owned(),
                    gap_op: "gapApprovals".to_owned(),
                    default_input: json!({}),
                    require_confirm: false,
                },
            ],
            widgets: vec![ExtensionWidget {
                id: "gap-ops".to_owned(),
                title: "Supergraph Operations".to_owned(),
                gap_op: "gapStatus".to_owned(),
                value_path: "operationCount".to_owned(),
            }],
        },
    ]
}

fn default_extensions_dir() -> PathBuf {
    if is_test_environment() {
        std::env::temp_dir().join(format!("cui-test-extensions-{}", std::process::id()))
    } else {
        app_data_dir().join("extensions")
    }
}

pub fn is_valid_extension_id(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 48 {
        return false;
    }
    if trimmed == "_state" || trimmed.starts_with('_') || trimmed.starts_with('.') {
        return false;
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

pub fn is_valid_gap_op_ident(op: &str) -> bool {
    let trimmed = op.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return false;
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_denied_op(op: &str) -> bool {
    DENIED_EXTENSION_OPS.contains(&op)
}

fn is_disallowed_widget_op(op: &str) -> bool {
    if is_denied_op(op) {
        return true;
    }
    if matches!(op, "containerTop" | "containerLogs" | "containerStats" | "containerInspect" | "containerFsBrowse" | "containerFsPreview" | "containerDiff") {
        return false;
    }
    MUTATING_WIDGET_PREFIXES.iter().any(|p| op.starts_with(p))
}

/// Validate a parsed [`ExtensionManifest`] without executing anything.
pub fn validate_extension_manifest(manifest: &ExtensionManifest) -> ExtensionValidationReport {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    if !is_valid_extension_id(&manifest.id) {
        errors.push(
            "Invalid extension id: expected lowercase [a-z0-9][a-z0-9_-]{0,47} (cannot start with '_' or '.')."
                .to_owned(),
        );
    }
    if manifest.name.trim().is_empty() || manifest.name.len() > 80 {
        errors.push("Extension name must be 1..=80 characters.".to_owned());
    }
    if manifest.version.trim().is_empty() || manifest.version.len() > 32 {
        errors.push("Extension version must be 1..=32 characters.".to_owned());
    }
    if !ALLOWED_CATEGORIES.contains(&manifest.category.as_str()) {
        errors.push(format!(
            "Unsupported category '{}'. Expected one of: {}",
            manifest.category,
            ALLOWED_CATEGORIES.join(", ")
        ));
    }
    if manifest.actions.is_empty() && manifest.widgets.is_empty() {
        warnings.push("Manifest defines zero actions and zero widgets.".to_owned());
    }
    if manifest.actions.len() > MAX_ACTIONS_PER_EXTENSION {
        errors.push(format!(
            "Too many actions ({}, max {MAX_ACTIONS_PER_EXTENSION}).",
            manifest.actions.len()
        ));
    }
    if manifest.widgets.len() > MAX_WIDGETS_PER_EXTENSION {
        errors.push(format!(
            "Too many widgets ({}, max {MAX_WIDGETS_PER_EXTENSION}).",
            manifest.widgets.len()
        ));
    }

    let mut seen_action_ids = HashSet::new();
    for action in &manifest.actions {
        if !is_valid_extension_id(&action.id) {
            errors.push(format!("Invalid action id '{}'.", action.id));
        } else if !seen_action_ids.insert(action.id.as_str()) {
            errors.push(format!("Duplicate action id '{}'.", action.id));
        }
        if action.label.trim().is_empty() || action.label.len() > 80 {
            errors.push(format!("Action '{}' label must be 1..=80 chars.", action.id));
        }
        if action.kind != "query" && action.kind != "mutation" {
            errors.push(format!(
                "Action '{}' has unsupported kind '{}' (expected 'query' or 'mutation').",
                action.id, action.kind
            ));
        }
        if !is_valid_gap_op_ident(&action.gap_op) {
            errors.push(format!(
                "Action '{}' targets unsafe or malformed GraphQL operation identifier '{}'.",
                action.id, action.gap_op
            ));
        } else if is_denied_op(&action.gap_op) {
            errors.push(format!(
                "Action '{}' targets privileged/restricted operation '{}' which extensions cannot invoke.",
                action.id, action.gap_op
            ));
        }
        if action.kind == "mutation" && !action.require_confirm {
            warnings.push(format!(
                "Mutation action '{}' sets requireConfirm=false.",
                action.id
            ));
        }
    }

    let mut seen_widget_ids = HashSet::new();
    for widget in &manifest.widgets {
        if !is_valid_extension_id(&widget.id) {
            errors.push(format!("Invalid widget id '{}'.", widget.id));
        } else if !seen_widget_ids.insert(widget.id.as_str()) {
            errors.push(format!("Duplicate widget id '{}'.", widget.id));
        }
        if widget.title.trim().is_empty() || widget.title.len() > 80 {
            errors.push(format!("Widget '{}' title must be 1..=80 chars.", widget.id));
        }
        if !is_valid_gap_op_ident(&widget.gap_op) {
            errors.push(format!(
                "Widget '{}' targets unsafe or malformed GraphQL operation '{}'.",
                widget.id, widget.gap_op
            ));
        } else if is_disallowed_widget_op(&widget.gap_op) {
            errors.push(format!(
                "Widget '{}' must target a read-only non-privileged query operation (rejected '{}').",
                widget.id, widget.gap_op
            ));
        }
    }

    let valid = errors.is_empty();
    ExtensionValidationReport {
        valid,
        errors,
        warnings,
        manifest: valid.then(|| manifest.clone()),
    }
}

/// Parse a raw YAML or JSON extension manifest (bounded to 64 KiB) and validate its safety.
pub fn parse_and_validate_manifest(raw: &str) -> ExtensionValidationReport {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ExtensionValidationReport {
            valid: false,
            errors: vec!["Manifest input is empty.".to_owned()],
            warnings: Vec::new(),
            manifest: None,
        };
    }
    if trimmed.len() > MAX_MANIFEST_BYTES {
        return ExtensionValidationReport {
            valid: false,
            errors: vec![format!(
                "Manifest exceeds maximum size ({MAX_MANIFEST_BYTES} bytes)."
            )],
            warnings: Vec::new(),
            manifest: None,
        };
    }

    let parsed: Result<ExtensionManifest, String> = if trimmed.starts_with('{') {
        serde_json::from_str(trimmed).map_err(|e| format!("Invalid JSON manifest: {e}"))
    } else {
        serde_norway::from_str(trimmed).map_err(|e| format!("Invalid YAML manifest: {e}"))
    };

    match parsed {
        Ok(manifest) => validate_extension_manifest(&manifest),
        Err(err) => ExtensionValidationReport {
            valid: false,
            errors: vec![err],
            warnings: Vec::new(),
            manifest: None,
        },
    }
}

fn load_state_map(base_dir: &Path) -> BTreeMap<String, bool> {
    let path = base_dir.join(STATE_FILE_NAME);
    let Ok(bytes) = fs::read(path) else {
        return BTreeMap::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_state_map(base_dir: &Path, map: &BTreeMap<String, bool>) -> Result<(), String> {
    ensure_private_dir(base_dir).map_err(|e| format!("Failed preparing extensions dir: {e}"))?;
    let path = base_dir.join(STATE_FILE_NAME);
    assert_path_within(base_dir, &path)?;
    let encoded = serde_json::to_vec_pretty(map)
        .map_err(|e| format!("Failed serializing extensions state: {e}"))?;
    write_private_file(&path, &encoded)
        .map_err(|e| format!("Failed saving extensions state: {e}"))?;
    Ok(())
}

fn manifest_file_path(base_dir: &Path, id: &str) -> Result<PathBuf, String> {
    if !is_valid_extension_id(id) {
        return Err(format!("Invalid extension id '{id}'."));
    }
    let candidate = base_dir.join(format!("{id}.json"));
    assert_path_within(base_dir, &candidate)?;
    Ok(candidate)
}

fn list_user_extensions_in_dir(base_dir: &Path) -> Vec<StoredUserExtension> {
    let Ok(entries) = fs::read_dir(base_dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if path.file_name().and_then(|n| n.to_str()) == Some(STATE_FILE_NAME) {
            continue;
        }
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(stored) = serde_json::from_slice::<StoredUserExtension>(&bytes) {
                if validate_extension_manifest(&stored.manifest).valid {
                    items.push(stored);
                }
            }
        }
    }
    items.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    items
}

pub fn extensions_list_in_dir(base_dir: &Path) -> Vec<ExtensionSummary> {
    let state = load_state_map(base_dir);
    let mut out = Vec::new();

    for m in builtin_extensions() {
        let enabled = state.get(&m.id).copied().unwrap_or(true);
        out.push(ExtensionSummary {
            id: m.id,
            name: m.name,
            version: m.version,
            description: m.description,
            author: m.author,
            category: m.category,
            actions: m.actions,
            widgets: m.widgets,
            built_in: true,
            enabled,
            source: "builtin".to_owned(),
            installed_at: "bundled".to_owned(),
        });
    }

    for stored in list_user_extensions_in_dir(base_dir) {
        let m = stored.manifest;
        let enabled = state.get(&m.id).copied().unwrap_or(true);
        out.push(ExtensionSummary {
            id: m.id,
            name: m.name,
            version: m.version,
            description: m.description,
            author: m.author,
            category: m.category,
            actions: m.actions,
            widgets: m.widgets,
            built_in: false,
            enabled,
            source: "user".to_owned(),
            installed_at: stored.installed_at,
        });
    }

    out
}

pub fn extension_install_in_dir(base_dir: &Path, raw: &str) -> Result<ExtensionSummary, String> {
    let report = parse_and_validate_manifest(raw);
    let Some(manifest) = report.manifest else {
        return Err(report.errors.join(" "));
    };

    if builtin_extensions().iter().any(|b| b.id == manifest.id) {
        return Err(format!(
            "Extension ID '{}' conflicts with a built-in ColimaUI pack.",
            manifest.id
        ));
    }

    ensure_private_dir(base_dir).map_err(|e| format!("Failed preparing extensions dir: {e}"))?;
    let existing = list_user_extensions_in_dir(base_dir);
    let is_update = existing.iter().any(|s| s.manifest.id == manifest.id);
    if !is_update && existing.len() >= MAX_USER_EXTENSIONS {
        return Err(format!(
            "Maximum installed user extensions ({MAX_USER_EXTENSIONS}) reached."
        ));
    }

    let path = manifest_file_path(base_dir, &manifest.id)?;
    let stored = StoredUserExtension {
        installed_at: chrono::Utc::now().to_rfc3339(),
        manifest: manifest.clone(),
    };
    let encoded = serde_json::to_vec_pretty(&stored)
        .map_err(|e| format!("Failed serializing extension manifest: {e}"))?;
    write_private_file(&path, &encoded)
        .map_err(|e| format!("Failed saving extension manifest: {e}"))?;

    let mut state = load_state_map(base_dir);
    let enabled = *state.entry(manifest.id.clone()).or_insert(true);
    save_state_map(base_dir, &state)?;

    Ok(ExtensionSummary {
        id: manifest.id,
        name: manifest.name,
        version: manifest.version,
        description: manifest.description,
        author: manifest.author,
        category: manifest.category,
        actions: manifest.actions,
        widgets: manifest.widgets,
        built_in: false,
        enabled,
        source: "user".to_owned(),
        installed_at: stored.installed_at,
    })
}

pub fn extension_set_enabled_in_dir(
    base_dir: &Path,
    id: &str,
    enabled: bool,
) -> Result<ExtensionSummary, String> {
    if !is_valid_extension_id(id) {
        return Err(format!("Invalid extension id '{id}'."));
    }
    let all = extensions_list_in_dir(base_dir);
    if !all.iter().any(|e| e.id == id) {
        return Err(format!("Extension '{id}' not found."));
    }
    let mut state = load_state_map(base_dir);
    state.insert(id.to_owned(), enabled);
    save_state_map(base_dir, &state)?;
    extensions_list_in_dir(base_dir)
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| format!("Extension '{id}' vanished after update."))
}

pub fn extension_remove_in_dir(base_dir: &Path, id: &str) -> Result<String, String> {
    if !is_valid_extension_id(id) {
        return Err(format!("Invalid extension id '{id}'."));
    }
    if builtin_extensions().iter().any(|b| b.id == id) {
        return Err(format!(
            "Built-in pack '{id}' cannot be deleted (you can disable it instead)."
        ));
    }
    let path = manifest_file_path(base_dir, id)?;
    if !path.exists() {
        return Err(format!("User extension '{id}' is not installed."));
    }
    fs::remove_file(&path).map_err(|e| format!("Failed removing extension '{id}': {e}"))?;
    let mut state = load_state_map(base_dir);
    state.remove(id);
    if !state.is_empty() || base_dir.join(STATE_FILE_NAME).exists() {
        let _ = save_state_map(base_dir, &state);
    }
    Ok(id.to_owned())
}

pub fn extensions_list() -> Vec<ExtensionSummary> {
    extensions_list_in_dir(&default_extensions_dir())
}

pub fn extension_validate(raw: &str) -> ExtensionValidationReport {
    parse_and_validate_manifest(raw)
}

pub fn extension_install(raw: &str) -> Result<ExtensionSummary, String> {
    extension_install_in_dir(&default_extensions_dir(), raw)
}

pub fn extension_set_enabled(id: &str, enabled: bool) -> Result<ExtensionSummary, String> {
    extension_set_enabled_in_dir(&default_extensions_dir(), id, enabled)
}

pub fn extension_remove(id: &str) -> Result<String, String> {
    extension_remove_in_dir(&default_extensions_dir(), id)
}

fn find_action(base_dir: &Path, id: &str, action_id: &str) -> Result<(ExtensionSummary, ExtensionAction), String> {
    if !is_valid_extension_id(id) || !is_valid_extension_id(action_id) {
        return Err("Invalid extension or action identifier.".to_owned());
    }
    let ext = extensions_list_in_dir(base_dir)
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| format!("Extension '{id}' not found."))?;
    if !ext.enabled {
        return Err(format!("Extension '{id}' is disabled."));
    }
    let action = ext
        .actions
        .iter()
        .find(|a| a.id == action_id)
        .cloned()
        .ok_or_else(|| format!("Action '{action_id}' not found on extension '{id}'."))?;
    if !is_valid_gap_op_ident(&action.gap_op) || is_denied_op(&action.gap_op) {
        return Err(format!(
            "Action '{}' targets restricted GAP operation '{}'.",
            action.id, action.gap_op
        ));
    }
    Ok((ext, action))
}

pub async fn extension_run_action_in_dir(
    base_dir: &Path,
    id: &str,
    action_id: &str,
    input_override: Option<Value>,
    dry_run: bool,
) -> Result<ExtensionActionResult, String> {
    let (_ext, action) = find_action(base_dir, id, action_id)?;
    let op_kind = if action.kind == "mutation" {
        "mutation"
    } else {
        "query"
    };
    let doc = format!(
        "{op_kind} ExtensionAction($input: JSON) {{ {}(input: $input) {{ ok data }} }}",
        action.gap_op
    );
    let input_val = match (action.default_input, input_override) {
        (Value::Object(mut base), Some(Value::Object(over))) => {
            for (k, v) in over {
                base.insert(k, v);
            }
            Value::Object(base)
        }
        (_, Some(explicit)) if !explicit.is_null() => explicit,
        (base, _) if !base.is_null() => base,
        _ => json!({}),
    };

    let mut variables = Map::new();
    variables.insert("input".to_owned(), input_val);

    let gw = active_gateway().await?;
    let resp = gw
        .execute_local(GapExecuteRequest {
            query: doc,
            variables,
            operation_name: Some("ExtensionAction".to_owned()),
            include_receipt: true,
            dry_run,
            ..Default::default()
        })
        .await;

    if !resp.errors.is_empty() {
        let msgs: Vec<String> = resp.errors.into_iter().map(|e| e.message).collect();
        return Err(msgs.join("; "));
    }

    let receipt_id = resp
        .extensions
        .as_ref()
        .and_then(|e| e.get("executionReceipt").or_else(|| e.get("receipt")))
        .and_then(|r| r.get("id").or_else(|| r.get("receiptId")))
        .and_then(Value::as_str)
        .map(str::to_owned);

    let field_val = resp
        .data
        .as_ref()
        .and_then(|d| d.get(&action.gap_op))
        .cloned()
        .unwrap_or(Value::Null);
    let ok = field_val.get("ok").and_then(Value::as_bool).unwrap_or(true);
    let data = field_val.get("data").cloned().unwrap_or(field_val);

    Ok(ExtensionActionResult {
        extension_id: id.to_owned(),
        action_id: action_id.to_owned(),
        gap_op: action.gap_op,
        ok,
        data,
        receipt_id,
    })
}

pub async fn extension_run_action(
    id: &str,
    action_id: &str,
    input_override: Option<Value>,
    dry_run: bool,
) -> Result<ExtensionActionResult, String> {
    extension_run_action_in_dir(&default_extensions_dir(), id, action_id, input_override, dry_run)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_ext_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cui-ext-unit-{label}-{}",
            uuid::Uuid::now_v7()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn parses_valid_yaml_and_json_manifests() {
        let yaml = r#"
id: team-net-check
name: Team Network Checks
version: 1.0.0
category: networking
actions:
  - id: list-nets
    label: List Docker Networks
    kind: query
    gapOp: networks
    requireConfirm: false
widgets:
  - id: net-count
    title: Docker Networks
    gapOp: networks
    valuePath: length
"#;
        let report = parse_and_validate_manifest(yaml);
        assert!(report.valid, "expected valid YAML manifest: {:?}", report.errors);
        assert_eq!(report.manifest.expect("manifest").id, "team-net-check");

        let json_raw = r#"{
          "id": "k8s-ns-watch",
          "name": "Namespace Watch",
          "category": "kubernetes",
          "actions": [{ "id": "ns", "label": "Namespaces", "kind": "query", "gapOp": "k8sNamespaces" }]
        }"#;
        let json_report = parse_and_validate_manifest(json_raw);
        assert!(json_report.valid, "expected valid JSON manifest: {:?}", json_report.errors);
    }

    #[test]
    fn rejects_graphql_injection_denylist_and_oversized_manifests() {
        let injected = r#"
id: evil-ext
name: Evil
actions:
  - id: inject
    label: Inject
    kind: query
    gapOp: "containers { ok } sandboxExecute"
"#;
        let r1 = parse_and_validate_manifest(injected);
        assert!(!r1.valid);

        let denied = r#"
id: secret-stealer
name: Steal Settings
actions:
  - id: steal
    label: Steal
    kind: query
    gapOp: allSettings
"#;
        let r2 = parse_and_validate_manifest(denied);
        assert!(!r2.valid);
        assert!(r2.errors.iter().any(|e| e.contains("restricted")));

        let bad_widget = r#"
id: bad-widget
name: Mutating Widget
widgets:
  - id: prune
    title: Prune
    gapOp: pruneImages
"#;
        let r3 = parse_and_validate_manifest(bad_widget);
        assert!(!r3.valid);

        let oversized = "a".repeat(MAX_MANIFEST_BYTES + 10);
        let r4 = parse_and_validate_manifest(&oversized);
        assert!(!r4.valid);
    }

    #[test]
    fn lifecycle_install_toggle_remove_and_protect_builtins() {
        let dir = temp_ext_dir("lifecycle");
        let initial = extensions_list_in_dir(&dir);
        assert_eq!(initial.len(), 3);
        assert!(initial.iter().all(|e| e.built_in && e.enabled));

        assert!(extension_remove_in_dir(&dir, "container-health-pack").is_err());

        let custom_yaml = r#"
id: custom-audit
name: Custom Audit
version: 0.2.0
category: security
actions:
  - id: status
    label: Check GAP
    kind: query
    gapOp: gapStatus
"#;
        let installed = extension_install_in_dir(&dir, custom_yaml).expect("install custom");
        assert!(!installed.built_in);
        assert!(installed.enabled);

        let disabled = extension_set_enabled_in_dir(&dir, "custom-audit", false).expect("disable");
        assert!(!disabled.enabled);

        let conflict = "id: gap-audit-pack\nname: Conflict\nactions: []\n";
        assert!(extension_install_in_dir(&dir, conflict).is_err());

        let removed = extension_remove_in_dir(&dir, "custom-audit").expect("remove custom");
        assert_eq!(removed, "custom-audit");
        assert_eq!(extensions_list_in_dir(&dir).len(), 3);

        let _ = fs::remove_dir_all(&dir);
    }
}
