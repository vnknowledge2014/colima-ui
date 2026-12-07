//! Dual-transport (`HttpOrDirect`) command handlers for Security, AI Models,
//! Alerts, Self-Healing, Knowledge Bank (`memories`), Chat `sessions`, Desktop `ui`,
//! SSE `events`, `doctor`, Headless AI `chat`, and `mcp`.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::{json, Value};

use crate::commands::{
    agent_loop::{self, HeadlessChatRequest},
    ai_chat, alerts, detonation, falco_bridge, kb_articles, knowledge_bank, models, resolution,
    security_catalog, security_history, security_rules, security_scan, security_triage, self_heal,
};

use super::args::{
    AlertsCommand, ChatArgs, EventsArgs, MemoriesCommand, ModelsCommand, SecurityCommand,
    SelfHealCommand, SessionsCommand, UiCommand,
};
use super::client::{
    inspect_credentials, probe_active_port, DesktopClient, HttpOutcome,
};
use super::ensure_kb_init;
use super::output::{
    extract_suggestions, print_human_value, print_json_ok, truncate, I18n,
};

// ============================================================================
// Shared Security Helpers (reused by `mcp.rs`)
// ============================================================================

pub(crate) fn fresh_scan_id(prefix: &str) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    format!("{prefix}-{}-{millis}", std::process::id())
}

pub(crate) fn parse_sbom_format(raw: &str) -> Result<security_scan::SbomFormat, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cyclonedx" | "cyclonedx-json" | "cyclone_dx" => Ok(security_scan::SbomFormat::CycloneDx),
        "spdx" | "spdx-json" => Ok(security_scan::SbomFormat::Spdx),
        other => Err(format!(
            "Unsupported SBOM format '{other}'. Expected 'cyclonedx-json' or 'spdx-json'."
        )),
    }
}

/// Export an SBOM either to a caller-supplied `output_path` or to a temporary file
/// whose JSON contents are parsed, returned, and cleaned up automatically.
pub(crate) async fn run_sbom_export(
    image: &str,
    format: security_scan::SbomFormat,
    output_path: Option<&str>,
    client: Option<&DesktopClient>,
) -> Result<Value, String> {
    let (dest_dir, file_name, is_temp) = if let Some(out_str) = output_path {
        let out_path = Path::new(out_str);
        let parent = out_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let canonical_parent = if parent.is_relative() {
            std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(parent)
        } else {
            parent.to_path_buf()
        };
        let fname = out_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("Invalid output file path: {out_str}"))?
            .to_string();
        (canonical_parent.to_string_lossy().to_string(), fname, false)
    } else {
        let tmp_root = crate::path_util::app_data_dir().join("tmp");
        crate::path_util::ensure_private_dir(&tmp_root)
            .map_err(|e| format!("Cannot prepare private SBOM temp dir: {e}"))?;
        let fname = format!(
            "cui-sbom-{}-{}.sbom.json",
            std::process::id(),
            crate::path_util::random_hex_u64()
        );
        (tmp_root.to_string_lossy().to_string(), fname, true)
    };

    let allow_overwrite = !is_temp;
    let written_path = if let Some(c) = client {
        let body = json!({
            "imageRef": image,
            "destDir": dest_dir,
            "fileName": file_name,
            "format": format,
            "overwrite": allow_overwrite,
        });
        match c
            .post_json("/api/security/sbom", &[], &body, Duration::from_secs(300))
            .await
        {
            HttpOutcome::Ok(v) => v.as_str().map_or_else(
                || Path::new(&dest_dir).join(&file_name).to_string_lossy().to_string(),
                str::to_string,
            ),
            HttpOutcome::ApiErr(e) => return Err(e),
            HttpOutcome::Unavailable(_) => {
                let img = image.to_string();
                let dd = dest_dir.clone();
                let fnm = file_name.clone();
                crate::helpers::run_blocking(move || {
                    security_scan::export_sbom_blocking(&img, &dd, &fnm, format, allow_overwrite)
                })
                .await?
            }
        }
    } else {
        let img = image.to_string();
        let dd = dest_dir.clone();
        let fnm = file_name.clone();
        crate::helpers::run_blocking(move || {
            security_scan::export_sbom_blocking(&img, &dd, &fnm, format, allow_overwrite)
        })
        .await?
    };

    if is_temp {
        let raw_content = fs::read_to_string(&written_path)
            .map_err(|e| format!("Failed reading generated SBOM: {e}"));
        let _ = fs::remove_file(&written_path);
        let text = raw_content?;
        Ok(serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)))
    } else {
        Ok(json!({
            "image": image,
            "path": written_path,
        }))
    }
}

// ============================================================================
// 12. Security Handler
// ============================================================================

pub async fn handle_security(
    action: SecurityCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        SecurityCommand::Scan { image, refresh } => {
            let scan_id = fresh_scan_id("cli-scan");
            let val = if let Some(c) = client {
                let body = json!({
                    "scanId": scan_id,
                    "imageRef": image,
                    "refresh": refresh,
                });
                match c
                    .post_json("/api/security/scan", &[], &body, Duration::from_secs(300))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let res = security_scan::security_scan_image(scan_id, image, Some(refresh))
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(res).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let res = security_scan::security_scan_image(scan_id, image, Some(refresh))
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(res).map_err(|e| e.to_string())?
            };

            if use_json {
                print_json_ok(&val);
            } else {
                let img_ref = val.get("imageRef").and_then(Value::as_str).unwrap_or("-");
                let findings = val
                    .get("findings")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                println!("Image:    {img_ref}");
                println!("Findings: {findings} vulnerabilities");
                if let Some(arr) = val
                    .get("findings")
                    .and_then(Value::as_array)
                    .filter(|a| !a.is_empty())
                {
                    println!("\n{:<18} {:<10} {:<24} {:<16} FIXED", "ID", "SEVERITY", "PACKAGE", "INSTALLED");
                    for f in arr.iter().take(30) {
                        println!(
                            "{:<18} {:<10} {:<24} {:<16} {}",
                            truncate(f.get("id").and_then(Value::as_str).unwrap_or("-"), 17),
                            f.get("severity").and_then(Value::as_str).unwrap_or("-"),
                            truncate(f.get("package").and_then(Value::as_str).unwrap_or("-"), 23),
                            truncate(
                                f.get("installedVersion")
                                    .and_then(Value::as_str)
                                    .unwrap_or("-"),
                                15
                            ),
                            f.get("fixedVersion").and_then(Value::as_str).unwrap_or("-")
                        );
                    }
                }
            }
            Ok(())
        }
        SecurityCommand::Sbom {
            image,
            format,
            output,
        } => {
            let fmt = parse_sbom_format(&format)?;
            let val = run_sbom_export(&image, fmt, output.as_deref(), client).await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        SecurityCommand::Audit { image, refresh } => {
            let audit_val = run_security_audit(&image, refresh, client).await?;
            if use_json {
                print_json_ok(&audit_val);
            } else {
                let score = audit_val
                    .pointer("/score/total")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let findings = audit_val
                    .pointer("/scan/findings")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                println!("Image:    {image}");
                println!("Score:    {score}/100");
                println!("Findings: {findings}");
            }
            Ok(())
        }
        SecurityCommand::Triage { image } => {
            let audit_val = run_security_audit(&image, false, client).await?;
            let audit: security_scan::SecurityAudit = serde_json::from_value(audit_val)
                .map_err(|e| format!("Failed parsing audit payload for triage: {e}"))?;
            let triaged = security_triage::triage(&audit, security_rules::Level::default());
            if use_json {
                print_json_ok(&triaged);
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&triaged).unwrap_or_default()
                );
            }
            Ok(())
        }
        SecurityCommand::History { digest, limit } => {
            let runs = match digest {
                Some(d) => crate::helpers::run_blocking(move || security_history::history(&d)).await?,
                None => crate::helpers::run_blocking(move || security_history::recent(limit)).await?,
            };
            if use_json {
                print_json_ok(&runs);
            } else if runs.is_empty() {
                println!("No recorded security scans.");
            } else {
                println!(
                    "{:<30} {:<7} {:<6} {:<6} {:<6} {:<6}",
                    "IMAGE", "SCORE", "CRIT", "HIGH", "MED", "LOW"
                );
                for r in &runs {
                    println!(
                        "{:<30} {:<7} {:<6} {:<6} {:<6} {:<6}",
                        truncate(&r.image_ref, 29),
                        r.score,
                        r.critical,
                        r.high,
                        r.medium,
                        r.low
                    );
                }
            }
            Ok(())
        }
        SecurityCommand::Rules => {
            let pack = security_rules::rule_pack();
            if use_json {
                print_json_ok(&pack);
            } else {
                println!("Rule Pack v{} ({} rules)", pack.pack_version, pack.rules.len());
                for r in &pack.rules {
                    println!("  - {:<12} {}", r.id, r.title);
                }
            }
            Ok(())
        }
        SecurityCommand::Alternatives { image } => {
            let val = if let Some(c) = client {
                match c
                    .get(
                        "/api/security/alternatives",
                        &[("image", image.as_str())],
                        Duration::from_secs(10),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let sug = security_catalog::suggestions_for(&image);
                        serde_json::to_value(sug).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let sug = security_catalog::suggestions_for(&image);
                serde_json::to_value(sug).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        SecurityCommand::FalcoState => {
            let val = if let Some(c) = client {
                match c
                    .get("/api/security/falco/state", &[], Duration::from_secs(15))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let st = crate::helpers::run_blocking(|| Ok(falco_bridge::detect())).await?;
                        serde_json::to_value(st).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let st = crate::helpers::run_blocking(|| Ok(falco_bridge::detect())).await?;
                serde_json::to_value(st).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        SecurityCommand::FalcoEvents { limit } => {
            let limit_str = limit.to_string();
            let val = if let Some(c) = client {
                match c
                    .get(
                        "/api/security/falco/events",
                        &[("limit", limit_str.as_str())],
                        Duration::from_secs(15),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let evs =
                            crate::helpers::run_blocking(move || security_history::falco_events(limit))
                                .await?;
                        serde_json::to_value(evs).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let evs =
                    crate::helpers::run_blocking(move || security_history::falco_events(limit)).await?;
                serde_json::to_value(evs).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        SecurityCommand::DetonationList => {
            let val = if let Some(c) = client {
                match c
                    .get("/api/detonation/list", &[], Duration::from_secs(10))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        serde_json::to_value(detonation::list_sessions())
                            .map_err(|e| e.to_string())?
                    }
                }
            } else {
                serde_json::to_value(detonation::list_sessions()).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
    }
}

pub(crate) async fn run_security_audit(
    image: &str,
    refresh: bool,
    client: Option<&DesktopClient>,
) -> Result<Value, String> {
    let scan_id = fresh_scan_id("cli-audit");
    if let Some(c) = client {
        let body = json!({
            "scanId": scan_id,
            "imageRef": image,
            "refresh": refresh,
        });
        match c
            .post_json("/api/security/audit", &[], &body, Duration::from_secs(300))
            .await
        {
            HttpOutcome::Ok(v) => return Ok(v),
            HttpOutcome::ApiErr(e) => return Err(e),
            HttpOutcome::Unavailable(_) => {}
        }
    }
    let audit = security_scan::security_audit_image(
        scan_id,
        image.to_string(),
        Some(security_rules::Level::default()),
        Some(refresh),
    )
    .await
    .map_err(|e| e.to_string())?;
    serde_json::to_value(audit).map_err(|e| e.to_string())
}

// ============================================================================
// 13. Models Handler
// ============================================================================

pub async fn handle_models(
    action: ModelsCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        ModelsCommand::List { profile } => {
            let val = if let Some(c) = client {
                match c
                    .get(
                        "/api/models",
                        &[("profile", profile.as_str())],
                        Duration::from_secs(20),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let list = models::list_models(profile, None)
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(list).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let list = models::list_models(profile, None)
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(list).map_err(|e| e.to_string())?
            };

            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No AI models found.");
                } else {
                    println!("{:<36} {:<14} MODIFIED", "MODEL NAME", "SIZE");
                    for m in arr {
                        let name = m.get("name").and_then(Value::as_str).unwrap_or("-");
                        let size = m.get("size").and_then(Value::as_str).unwrap_or("-");
                        let mod_at = m.get("modified").and_then(Value::as_str).unwrap_or("");
                        println!("{:<36} {:<14} {}", truncate(name, 35), size, mod_at);
                    }
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        ModelsCommand::Pull { model, profile } => {
            let msg = if let Some(c) = client {
                match c
                    .post_empty(
                        "/api/models/pull",
                        &[("profile", profile.as_str()), ("modelName", model.as_str())],
                        Duration::from_secs(600),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v.as_str().unwrap_or("Model pulled").to_string(),
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => models::pull_model(profile, model, None)
                        .await
                        .map_err(|e| e.to_string())?,
                }
            } else {
                models::pull_model(profile, model, None)
                    .await
                    .map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&json!({ "message": msg }));
            } else {
                println!("{msg}");
            }
            Ok(())
        }
        ModelsCommand::Serve {
            model,
            profile,
            port,
        } => {
            let port_str = port.to_string();
            let msg = if let Some(c) = client {
                match c
                    .post_empty(
                        "/api/models/serve",
                        &[
                            ("profile", profile.as_str()),
                            ("modelName", model.as_str()),
                            ("port", port_str.as_str()),
                        ],
                        Duration::from_secs(60),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v.as_str().unwrap_or("Serving model").to_string(),
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => models::serve_model(profile, model, port, None)
                        .await
                        .map_err(|e| e.to_string())?,
                }
            } else {
                models::serve_model(profile, model, port, None)
                    .await
                    .map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&json!({ "message": msg }));
            } else {
                println!("{msg}");
            }
            Ok(())
        }
        ModelsCommand::Delete { model, profile } => {
            let msg = if let Some(c) = client {
                match c
                    .post_empty(
                        "/api/models/delete",
                        &[("profile", profile.as_str()), ("modelName", model.as_str())],
                        Duration::from_secs(30),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v.as_str().unwrap_or("Model deleted").to_string(),
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => models::delete_model(profile, model, None)
                        .await
                        .map_err(|e| e.to_string())?,
                }
            } else {
                models::delete_model(profile, model, None)
                    .await
                    .map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&json!({ "message": msg }));
            } else {
                println!("{msg}");
            }
            Ok(())
        }
    }
}

// ============================================================================
// 14. Alerts Handler
// ============================================================================

pub async fn handle_alerts(
    action: AlertsCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        AlertsCommand::Rules => {
            let val = if let Some(c) = client {
                match c
                    .get("/api/alerts/rules", &[], Duration::from_secs(10))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let rules = crate::helpers::run_blocking(alerts::list_rules).await?;
                        serde_json::to_value(rules).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let rules = crate::helpers::run_blocking(alerts::list_rules).await?;
                serde_json::to_value(rules).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        AlertsCommand::Events { limit } => {
            let limit_str = limit.to_string();
            let val = if let Some(c) = client {
                match c
                    .get(
                        "/api/alerts/events",
                        &[("limit", limit_str.as_str())],
                        Duration::from_secs(10),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let evs =
                            crate::helpers::run_blocking(move || alerts::recent_events(limit)).await?;
                        serde_json::to_value(evs).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let evs = crate::helpers::run_blocking(move || alerts::recent_events(limit)).await?;
                serde_json::to_value(evs).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
    }
}

// ============================================================================
// 15. Self-Heal Handler
// ============================================================================

pub async fn handle_self_heal(
    action: SelfHealCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        SelfHealCommand::Status => {
            let enabled = if let Some(c) = client {
                match c
                    .get("/api/self-heal/enabled", &[], Duration::from_secs(10))
                    .await
                {
                    HttpOutcome::Ok(v) => v.as_bool().unwrap_or_else(self_heal::is_enabled),
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => self_heal::is_enabled(),
                }
            } else {
                self_heal::is_enabled()
            };
            if use_json {
                print_json_ok(&json!({ "enabled": enabled }));
            } else {
                println!(
                    "Self-healing: {}",
                    if enabled { "enabled" } else { "disabled" }
                );
            }
            Ok(())
        }
        SelfHealCommand::Rules => {
            let val = if let Some(c) = client {
                match c
                    .get("/api/self-heal/rules", &[], Duration::from_secs(10))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let rules = crate::helpers::run_blocking(self_heal::list_rules).await?;
                        serde_json::to_value(rules).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let rules = crate::helpers::run_blocking(self_heal::list_rules).await?;
                serde_json::to_value(rules).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        SelfHealCommand::Log { limit } => {
            let limit_str = limit.to_string();
            let val = if let Some(c) = client {
                match c
                    .get(
                        "/api/self-heal/log",
                        &[("limit", limit_str.as_str())],
                        Duration::from_secs(10),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let entries =
                            crate::helpers::run_blocking(move || self_heal::recent_log(limit)).await?;
                        serde_json::to_value(entries).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let entries =
                    crate::helpers::run_blocking(move || self_heal::recent_log(limit)).await?;
                serde_json::to_value(entries).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        SelfHealCommand::Enable => set_self_heal_toggle(true, client, use_json).await,
        SelfHealCommand::Disable => set_self_heal_toggle(false, client, use_json).await,
    }
}

async fn set_self_heal_toggle(
    on: bool,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    if let Some(c) = client {
        let body = json!({ "on": on });
        match c
            .post_json("/api/self-heal/enabled", &[], &body, Duration::from_secs(10))
            .await
        {
            HttpOutcome::Ok(_) => {
                if use_json {
                    print_json_ok(&json!({ "enabled": on }));
                } else {
                    println!(
                        "Self-healing {}",
                        if on { "enabled" } else { "disabled" }
                    );
                }
                return Ok(());
            }
            HttpOutcome::ApiErr(e) => return Err(e),
            HttpOutcome::Unavailable(_) => {}
        }
    }
    crate::helpers::run_blocking(move || self_heal::set_enabled(on)).await?;
    if use_json {
        print_json_ok(&json!({ "enabled": on }));
    } else {
        println!(
            "Self-healing {}",
            if on { "enabled" } else { "disabled" }
        );
    }
    Ok(())
}

// ============================================================================
// 16. Memories (Knowledge Bank) Handler
// ============================================================================

pub async fn handle_memories(
    action: MemoriesCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    ensure_kb_init();
    match action {
        MemoriesCommand::Query { text } => {
            let val = if let Some(c) = client {
                let body = json!({ "error_text": text });
                match c
                    .post_json("/api/kb/query", &[], &body, Duration::from_secs(15))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let res = knowledge_bank::kb_query(text)
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(res).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let res = knowledge_bank::kb_query(text)
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(res).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        MemoriesCommand::Search { text, limit } => {
            let val = if let Some(c) = client {
                let body = json!({ "query": text, "limit": limit });
                match c
                    .post_json("/api/kb/search", &[], &body, Duration::from_secs(10))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let hits = knowledge_bank::search_memory(text, limit)
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(hits).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let hits = knowledge_bank::search_memory(text, limit)
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(hits).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No matching memories.");
                } else {
                    for (idx, item) in arr.iter().enumerate() {
                        println!("{}. {}", idx + 1, item.as_str().unwrap_or(""));
                    }
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        MemoriesCommand::List => {
            let val = if let Some(c) = client {
                match c
                    .get("/api/kb/memories", &[], Duration::from_secs(10))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let items = knowledge_bank::get_all_memories()
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(items).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let items = knowledge_bank::get_all_memories()
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(items).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No agent memories stored.");
                } else {
                    println!("{:<18} {:<14} CONTENT", "ID", "CATEGORY");
                    for m in arr {
                        println!(
                            "{:<18} {:<14} {}",
                            m.get("id").and_then(Value::as_str).unwrap_or("-"),
                            m.get("memory_type").and_then(Value::as_str).unwrap_or("-"),
                            m.get("content").and_then(Value::as_str).unwrap_or("")
                        );
                    }
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        MemoriesCommand::Add { content, category } => {
            let msg = if let Some(c) = client {
                let body = json!({ "memory_type": category, "content": content });
                match c
                    .post_json("/api/kb/memories/add", &[], &body, Duration::from_secs(10))
                    .await
                {
                    HttpOutcome::Ok(v) => v.as_str().unwrap_or("Memory added").to_string(),
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => knowledge_bank::add_memory(category, content)
                        .await
                        .map_err(|e| e.to_string())?,
                }
            } else {
                knowledge_bank::add_memory(category, content)
                    .await
                    .map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&json!({ "message": msg }));
            } else {
                println!("{msg}");
            }
            Ok(())
        }
        MemoriesCommand::Delete { id } => {
            let msg = if let Some(c) = client {
                let body = json!({ "id": id });
                match c
                    .post_json(
                        "/api/kb/memories/delete",
                        &[],
                        &body,
                        Duration::from_secs(10),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v.as_str().unwrap_or("Memory deleted").to_string(),
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => knowledge_bank::delete_memory(id)
                        .await
                        .map_err(|e| e.to_string())?,
                }
            } else {
                knowledge_bank::delete_memory(id)
                    .await
                    .map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&json!({ "message": msg }));
            } else {
                println!("{msg}");
            }
            Ok(())
        }
        MemoriesCommand::Learn { pattern, solution } => {
            let solution_id = if let Some(c) = client {
                let body = json!({
                    "error_pattern": pattern,
                    "solution_text": solution,
                });
                match c
                    .post_json("/api/kb/learn", &[], &body, Duration::from_secs(10))
                    .await
                {
                    HttpOutcome::Ok(v) => v.as_i64().unwrap_or(0),
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => knowledge_bank::kb_learn(pattern, solution)
                        .await
                        .map_err(|e| e.to_string())?,
                }
            } else {
                knowledge_bank::kb_learn(pattern, solution)
                    .await
                    .map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&json!({ "id": solution_id }));
            } else {
                println!("Learned solution #{solution_id}");
            }
            Ok(())
        }
        MemoriesCommand::Articles {
            search_query,
            locale,
        } => {
            let val = if let Some(q) = search_query {
                if let Some(c) = client {
                    match c
                        .get(
                            "/api/kb/articles/search",
                            &[("q", q.as_str()), ("locale", locale.as_str())],
                            Duration::from_secs(10),
                        )
                        .await
                    {
                        HttpOutcome::Ok(v) => v,
                        HttpOutcome::ApiErr(e) => return Err(e),
                        HttpOutcome::Unavailable(_) => {
                            let arts = kb_articles::kb_search_articles(q, locale)
                                .await
                                .map_err(|e| e.to_string())?;
                            serde_json::to_value(arts).map_err(|e| e.to_string())?
                        }
                    }
                } else {
                    let arts = kb_articles::kb_search_articles(q, locale)
                        .await
                        .map_err(|e| e.to_string())?;
                    serde_json::to_value(arts).map_err(|e| e.to_string())?
                }
            } else if let Some(c) = client {
                match c
                    .get(
                        "/api/kb/articles",
                        &[("locale", locale.as_str())],
                        Duration::from_secs(10),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let arts = kb_articles::kb_list_articles(locale)
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(arts).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let arts = kb_articles::kb_list_articles(locale)
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(arts).map_err(|e| e.to_string())?
            };

            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                println!("{:<32} TITLE", "SLUG");
                for a in arr {
                    println!(
                        "{:<32} {}",
                        truncate(a.get("slug").and_then(Value::as_str).unwrap_or("-"), 31),
                        a.get("title").and_then(Value::as_str).unwrap_or("-")
                    );
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
    }
}

// ============================================================================
// 17. Sessions Handler
// ============================================================================

pub async fn handle_sessions(
    action: SessionsCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    ensure_kb_init();
    match action {
        SessionsCommand::List { include_a2a } => {
            let include_str = if include_a2a { "true" } else { "false" };
            let filtered = if let Some(c) = client {
                match c
                    .get(
                        "/api/ai/conversations",
                        &[("include_a2a", include_str)],
                        Duration::from_secs(10),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => {
                        serde_json::from_value::<Vec<ai_chat::AiConversation>>(v)
                            .map_err(|e| e.to_string())?
                            .into_iter()
                            .filter(|c| include_a2a || c.id != ai_chat::A2A_DEFAULT_CONVERSATION_ID)
                            .collect::<Vec<_>>()
                    }
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        ai_chat::ai_chat_list_conversations_filtered(include_a2a)
                            .await
                            .map_err(|e| e.to_string())?
                    }
                }
            } else {
                ai_chat::ai_chat_list_conversations_filtered(include_a2a)
                    .await
                    .map_err(|e| e.to_string())?
            };

            if use_json {
                print_json_ok(&filtered);
            } else if filtered.is_empty() {
                println!("No chat sessions.");
            } else {
                println!("{:<30} {:<8} {:<24} PREVIEW", "SESSION ID", "MSGS", "TITLE");
                for s in &filtered {
                    println!(
                        "{:<30} {:<8} {:<24} {}",
                        truncate(&s.id, 29),
                        s.message_count,
                        truncate(if s.title.is_empty() { "-" } else { &s.title }, 23),
                        truncate(&s.preview, 40)
                    );
                }
            }
            Ok(())
        }
        SessionsCommand::History { session_id } => {
            let sid = session_id.unwrap_or_else(|| ai_chat::DEFAULT_CONVERSATION_ID.to_string());
            let msgs = if let Some(c) = client {
                match c
                    .get(
                        "/api/ai/history",
                        &[("conversationId", sid.as_str())],
                        Duration::from_secs(10),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => {
                        serde_json::from_value::<Vec<ai_chat::AiChatHistoryMessage>>(v)
                            .map_err(|e| e.to_string())?
                    }
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => ai_chat::ai_chat_load_history(Some(sid.clone()))
                        .await
                        .map_err(|e| e.to_string())?,
                }
            } else {
                ai_chat::ai_chat_load_history(Some(sid.clone()))
                    .await
                    .map_err(|e| e.to_string())?
            };

            if use_json {
                print_json_ok(&json!({ "session_id": sid, "messages": msgs }));
            } else if msgs.is_empty() {
                println!("Session '{sid}' has no messages.");
            } else {
                for m in &msgs {
                    println!("[{}] {}", m.role, m.content);
                }
            }
            Ok(())
        }
        SessionsCommand::Clear { session_id } => {
            let sid = session_id.unwrap_or_else(|| ai_chat::DEFAULT_CONVERSATION_ID.to_string());
            if let Some(c) = client {
                let body = json!({ "conversationId": sid });
                match c
                    .post_json("/api/ai/history/clear", &[], &body, Duration::from_secs(10))
                    .await
                {
                    HttpOutcome::Ok(_) => {
                        if use_json {
                            print_json_ok(&json!({ "cleared": true, "session_id": sid }));
                        } else {
                            println!("Cleared history for session '{sid}'.");
                        }
                        return Ok(());
                    }
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {}
                }
            }
            ai_chat::ai_chat_clear_history(Some(sid.clone()))
                .await
                .map_err(|e| e.to_string())?;
            if use_json {
                print_json_ok(&json!({ "cleared": true, "session_id": sid }));
            } else {
                println!("Cleared history for session '{sid}'.");
            }
            Ok(())
        }
        SessionsCommand::Delete { session_id } => {
            if let Some(c) = client {
                let body = json!({ "id": session_id });
                match c
                    .post_json(
                        "/api/ai/conversations/delete",
                        &[],
                        &body,
                        Duration::from_secs(10),
                    )
                    .await
                {
                    HttpOutcome::Ok(_) => {
                        if use_json {
                            print_json_ok(&json!({ "deleted": true, "session_id": session_id }));
                        } else {
                            println!("Deleted session '{session_id}'.");
                        }
                        return Ok(());
                    }
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {}
                }
            }
            ai_chat::ai_chat_delete_conversation(session_id.clone())
                .await
                .map_err(|e| e.to_string())?;
            if use_json {
                print_json_ok(&json!({ "deleted": true, "session_id": session_id }));
            } else {
                println!("Deleted session '{session_id}'.");
            }
            Ok(())
        }
    }
}

// ============================================================================
// 18. UI Handler
// ============================================================================

pub async fn handle_ui(
    action: UiCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        UiCommand::Navigate {
            page,
            section,
            toast,
        } => {
            let Some(c) = client else {
                return Err(
                    "ColimaUI Desktop is not running. Launch ColimaUI Desktop to use `ui navigate`."
                        .to_string(),
                );
            };
            let body = json!({
                "page": page,
                "section": section,
                "toast": toast,
            });
            match c
                .post_json("/api/ui/navigate", &[], &body, Duration::from_secs(5))
                .await
            {
                HttpOutcome::Ok(val) => {
                    let out = if val.is_null() {
                        json!({ "navigated": true, "page": page, "section": section, "toast": toast })
                    } else {
                        val
                    };
                    if use_json {
                        print_json_ok(&out);
                    } else {
                        println!("Navigated ColimaUI Desktop to '{page}'.");
                    }
                    Ok(())
                }
                HttpOutcome::ApiErr(e) => Err(e),
                HttpOutcome::Unavailable(reason) => Err(format!(
                    "ColimaUI Desktop UI navigation endpoint unavailable ({reason}). Ensure the latest ColimaUI Desktop is running."
                )),
            }
        }
    }
}

// ============================================================================
// 19. Events SSE Stream Handler
// ============================================================================

pub async fn handle_events(
    args: EventsArgs,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let Some(c) = client else {
        return Err(
            "ColimaUI Desktop HTTP API is not running. Start ColimaUI Desktop to stream `/api/events`."
                .to_string(),
        );
    };

    let effective_limit = match args.limit {
        Some(n) => Some(n),
        None if use_json => Some(10),
        None => None,
    };

    let timeout = if use_json {
        Some(Duration::from_secs(args.timeout_secs.max(1)))
    } else {
        None
    };

    let events = c
        .stream_sse(
            args.topics.as_deref(),
            args.filter.as_deref(),
            effective_limit,
            timeout,
            |ev| {
                if !use_json {
                    let name = ev.get("event").and_then(Value::as_str).unwrap_or("message");
                    let data = ev.get("data").unwrap_or(&Value::Null);
                    let compact = serde_json::to_string(data).unwrap_or_default();
                    println!("[{name}] {compact}");
                }
            },
        )
        .await?;

    if use_json {
        print_json_ok(&events);
    }
    Ok(())
}

// ============================================================================
// 20. Doctor Handler
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DoctorStatus {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DoctorCheck {
    pub id: String,
    pub label: String,
    pub status: DoctorStatus,
    pub detail: String,
    pub fix_cmd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DoctorSummary {
    pub ok: usize,
    pub warn: usize,
    pub fail: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct DoctorProbeInput {
    pub desktop_api_reachable: bool,
    pub bound_port: Option<u16>,
    pub token_file_present: bool,
    pub token_non_empty: bool,
    pub token_permissions_0600: bool,
    pub knowledge_db_exists: bool,
    pub colima_installed: bool,
    pub colima_version: String,
    pub colima_running: bool,
    pub docker_installed: bool,
    pub docker_version: String,
    pub docker_socket: Option<String>,
    pub limactl_installed: bool,
    pub limactl_version: String,
    pub kubectl_installed: bool,
    pub kubectl_version: String,
    pub trivy_installed: bool,
    pub trivy_version: String,
}

fn launch_desktop_cmd() -> String {
    if cfg!(target_os = "macos") {
        "open -a ColimaUI".to_string()
    } else {
        "colima-ui".to_string()
    }
}

fn install_pkg_cmd(pkg: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("brew install {pkg}")
    } else if pkg == "docker" {
        "sudo apt-get install -y docker-cli || sudo dnf install -y docker-cli".to_string()
    } else {
        format!("brew install {pkg}")
    }
}

fn binary_check(
    id: &str,
    label: &str,
    installed: bool,
    version: &str,
    missing_status: DoctorStatus,
    missing_detail: &str,
    pkg_name: &str,
) -> DoctorCheck {
    if installed {
        let detail = if version.trim().is_empty() {
            "installed".to_string()
        } else {
            version.trim().to_string()
        };
        DoctorCheck {
            id: id.to_string(),
            label: label.to_string(),
            status: DoctorStatus::Ok,
            detail,
            fix_cmd: None,
        }
    } else {
        DoctorCheck {
            id: id.to_string(),
            label: label.to_string(),
            status: missing_status,
            detail: missing_detail.to_string(),
            fix_cmd: Some(install_pkg_cmd(pkg_name)),
        }
    }
}

pub(crate) fn evaluate_doctor_checks(input: &DoctorProbeInput) -> Vec<DoctorCheck> {
    let mut checks = Vec::with_capacity(10);

    // 1. Desktop API reachability
    if input.desktop_api_reachable {
        let port_str = input
            .bound_port
            .map_or_else(|| "11420".to_string(), |p| p.to_string());
        checks.push(DoctorCheck {
            id: "desktop_api".to_string(),
            label: "Desktop API".to_string(),
            status: DoctorStatus::Ok,
            detail: format!("Reachable on 127.0.0.1:{port_str}"),
            fix_cmd: None,
        });
    } else if let Some(port) = input.bound_port {
        checks.push(DoctorCheck {
            id: "desktop_api".to_string(),
            label: "Desktop API".to_string(),
            status: DoctorStatus::Warn,
            detail: format!(
                "Listening on 127.0.0.1:{port} without valid CLI token (standalone fallback active)"
            ),
            fix_cmd: Some(launch_desktop_cmd()),
        });
    } else {
        checks.push(DoctorCheck {
            id: "desktop_api".to_string(),
            label: "Desktop API".to_string(),
            status: DoctorStatus::Warn,
            detail: "Desktop app is not running (standalone fallback ready)".to_string(),
            fix_cmd: Some(launch_desktop_cmd()),
        });
    }

    // 2. API token presence & 0600 permissions
    if input.token_file_present && input.token_non_empty && input.token_permissions_0600 {
        checks.push(DoctorCheck {
            id: "api_token".to_string(),
            label: "API Token".to_string(),
            status: DoctorStatus::Ok,
            detail: "Present with 0600 permissions".to_string(),
            fix_cmd: None,
        });
    } else if input.token_file_present && input.token_non_empty {
        checks.push(DoctorCheck {
            id: "api_token".to_string(),
            label: "API Token".to_string(),
            status: DoctorStatus::Warn,
            detail: "Token file exists with permissions broader than 0600".to_string(),
            fix_cmd: Some("chmod 600 ~/.colima-ui/api_token".to_string()),
        });
    } else {
        checks.push(DoctorCheck {
            id: "api_token".to_string(),
            label: "API Token".to_string(),
            status: DoctorStatus::Warn,
            detail: "Missing or empty ~/.colima-ui/api_token".to_string(),
            fix_cmd: Some(launch_desktop_cmd()),
        });
    }

    // 3. Knowledge DB
    if input.knowledge_db_exists {
        checks.push(DoctorCheck {
            id: "knowledge_db".to_string(),
            label: "Knowledge DB".to_string(),
            status: DoctorStatus::Ok,
            detail: "SQLite knowledge store initialized".to_string(),
            fix_cmd: None,
        });
    } else {
        checks.push(DoctorCheck {
            id: "knowledge_db".to_string(),
            label: "Knowledge DB".to_string(),
            status: DoctorStatus::Warn,
            detail: "knowledge.db not initialized yet".to_string(),
            fix_cmd: Some("cui memories list".to_string()),
        });
    }

    // 4. Core Colima CLI
    checks.push(binary_check(
        "colima",
        "Colima CLI",
        input.colima_installed,
        &input.colima_version,
        DoctorStatus::Fail,
        "colima binary not found on PATH",
        "colima",
    ));

    // 5. Colima VM status
    if input.colima_installed && input.colima_running {
        checks.push(DoctorCheck {
            id: "colima_vm".to_string(),
            label: "Colima VM".to_string(),
            status: DoctorStatus::Ok,
            detail: "At least one Colima instance is running".to_string(),
            fix_cmd: None,
        });
    } else if input.colima_installed {
        checks.push(DoctorCheck {
            id: "colima_vm".to_string(),
            label: "Colima VM".to_string(),
            status: DoctorStatus::Warn,
            detail: "No running Colima instance detected".to_string(),
            fix_cmd: Some("colima start".to_string()),
        });
    } else {
        checks.push(DoctorCheck {
            id: "colima_vm".to_string(),
            label: "Colima VM".to_string(),
            status: DoctorStatus::Fail,
            detail: "Cannot start Colima VM until colima is installed".to_string(),
            fix_cmd: Some(format!("{} && colima start", install_pkg_cmd("colima"))),
        });
    }

    // 6. Docker CLI
    checks.push(binary_check(
        "docker",
        "Docker CLI",
        input.docker_installed,
        &input.docker_version,
        DoctorStatus::Fail,
        "docker binary not found on PATH",
        "docker",
    ));

    // 7. Docker socket reachability
    if let Some(sock) = input.docker_socket.as_deref().filter(|s| !s.is_empty()) {
        checks.push(DoctorCheck {
            id: "docker_socket".to_string(),
            label: "Docker Socket".to_string(),
            status: DoctorStatus::Ok,
            detail: format!("Reachable at {sock}"),
            fix_cmd: None,
        });
    } else {
        let fix = if input.colima_installed {
            "colima start".to_string()
        } else {
            format!("{} && colima start", install_pkg_cmd("colima"))
        };
        checks.push(DoctorCheck {
            id: "docker_socket".to_string(),
            label: "Docker Socket".to_string(),
            status: DoctorStatus::Warn,
            detail: "No reachable Docker socket detected".to_string(),
            fix_cmd: Some(fix),
        });
    }

    // 8-10. Companion CLIs (Lima, kubectl, Trivy)
    checks.push(binary_check(
        "limactl",
        "Lima CLI",
        input.limactl_installed,
        &input.limactl_version,
        DoctorStatus::Warn,
        "limactl binary not found on PATH",
        "lima",
    ));
    checks.push(binary_check(
        "kubectl",
        "kubectl CLI",
        input.kubectl_installed,
        &input.kubectl_version,
        DoctorStatus::Warn,
        "kubectl binary not found on PATH (needed for Kubernetes profiles)",
        "kubectl",
    ));
    checks.push(binary_check(
        "trivy",
        "Trivy Scanner",
        input.trivy_installed,
        &input.trivy_version,
        DoctorStatus::Warn,
        "trivy binary not found on PATH (needed for CVE scanning)",
        "trivy",
    ));

    checks
}

pub(crate) fn summarize_doctor_checks(checks: &[DoctorCheck]) -> DoctorSummary {
    let mut ok = 0usize;
    let mut warn = 0usize;
    let mut fail = 0usize;
    for check in checks {
        match check.status {
            DoctorStatus::Ok => ok += 1,
            DoctorStatus::Warn => warn += 1,
            DoctorStatus::Fail => fail += 1,
        }
    }
    DoctorSummary { ok, warn, fail }
}

fn tool_probe_fields(tools: &Value, name: &str) -> (bool, String) {
    let entry = tools.get(name);
    let installed = entry
        .and_then(|v| v.get("installed"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let version = entry
        .and_then(|v| v.get("version"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    (installed, version)
}

pub async fn handle_doctor(
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let creds = inspect_credentials();
    let live_port = match client {
        Some(c) => Some(c.port),
        None => probe_active_port().await,
    };
    let desktop_api_reachable = client.is_some();

    let db_path = creds.data_dir.join("knowledge.db");
    let knowledge_db_exists = db_path.exists();
    let settings = read_settings_readonly(&db_path);
    let resolved_ai = agent_loop::resolve_ai_config(&HeadlessChatRequest::default(), &settings);

    let (tools_res, env_resolutions_res, runtime_res) = tokio::join!(
        tokio::task::spawn_blocking(|| {
            let mut map = serde_json::Map::new();
            for tool in ["colima", "docker", "kubectl", "limactl", "trivy"] {
                map.insert(tool.to_string(), probe_binary_info(tool));
            }
            Value::Object(map)
        }),
        tokio::task::spawn_blocking(resolution::get_environment_resolutions),
        tokio::task::spawn_blocking(|| {
            let running = crate::instance_reader::list_instances_fast()
                .iter()
                .any(|i| i.status.eq_ignore_ascii_case("running"));
            let docker_socket = crate::path_util::detect_docker_host().map(|(sock, _)| sock);
            (running, docker_socket)
        }),
    );

    let tools = tools_res.map_err(|e| format!("Task join error: {e}"))?;
    let env_resolutions = env_resolutions_res.map_err(|e| format!("Task join error: {e}"))?;
    let (colima_running, docker_socket) =
        runtime_res.map_err(|e| format!("Task join error: {e}"))?;

    let (colima_installed, colima_version) = tool_probe_fields(&tools, "colima");
    let (docker_installed, docker_version) = tool_probe_fields(&tools, "docker");
    let (limactl_installed, limactl_version) = tool_probe_fields(&tools, "limactl");
    let (kubectl_installed, kubectl_version) = tool_probe_fields(&tools, "kubectl");
    let (trivy_installed, trivy_version) = tool_probe_fields(&tools, "trivy");

    let probe_input = DoctorProbeInput {
        desktop_api_reachable,
        bound_port: live_port.or(creds.recorded_port),
        token_file_present: creds.token_file_present,
        token_non_empty: creds.token_non_empty,
        token_permissions_0600: creds.token_permissions_0600,
        knowledge_db_exists,
        colima_installed,
        colima_version,
        colima_running,
        docker_installed,
        docker_version,
        docker_socket,
        limactl_installed,
        limactl_version,
        kubectl_installed,
        kubectl_version,
        trivy_installed,
        trivy_version,
    };

    let checks = evaluate_doctor_checks(&probe_input);
    let summary = summarize_doctor_checks(&checks);

    let report = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "desktop_api_reachable": desktop_api_reachable,
        "bound_port": live_port.or(creds.recorded_port),
        "recorded_port": creds.recorded_port,
        "token_file_present": creds.token_file_present && creds.token_non_empty,
        "token_permissions_0600": creds.token_permissions_0600,
        "ai_provider": resolved_ai.provider,
        "ai_model": resolved_ai.model,
        "knowledge_db_exists": knowledge_db_exists,
        "data_dir": creds.data_dir.to_string_lossy(),
        "tools": tools,
        "environment_resolutions": env_resolutions,
        "checks": checks,
        "summary": summary,
    });

    if use_json {
        print_json_ok(&report);
    } else {
        println!("ColimaUI Doctor (v{})", env!("CARGO_PKG_VERSION"));
        println!("────────────────────────────────────────────────────");
        println!(
            "Desktop API Reachable : {}",
            if desktop_api_reachable { "yes" } else { "no (standalone fallback ready)" }
        );
        println!(
            "Bound Port            : {}",
            live_port
                .or(creds.recorded_port)
                .map_or_else(|| "-".to_string(), |p| p.to_string())
        );
        println!(
            "Token File Present    : {} (0600 perms: {})",
            if creds.token_file_present && creds.token_non_empty {
                "yes"
            } else {
                "no"
            },
            if creds.token_permissions_0600 {
                "yes"
            } else {
                "no"
            }
        );
        println!(
            "AI Provider / Model   : {} / {}",
            resolved_ai.provider, resolved_ai.model
        );
        println!(
            "Knowledge DB Exists   : {}",
            if knowledge_db_exists { "yes" } else { "no" }
        );
        println!("\nHost Binaries:");
        if let Some(obj) = report.get("tools").and_then(Value::as_object) {
            for (name, info) in obj {
                let installed = info
                    .get("installed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let ver = info.get("version").and_then(Value::as_str).unwrap_or("-");
                let path = info.get("path").and_then(Value::as_str).unwrap_or("-");
                let mark = if installed { "✓" } else { "✗" };
                println!("  {mark} {:<10} {:<36} ({path})", name, truncate(ver, 35));
            }
        }
        println!("\nActionable Checks:");
        for check in &checks {
            let status_label = match check.status {
                DoctorStatus::Ok => "ok",
                DoctorStatus::Warn => "warn",
                DoctorStatus::Fail => "fail",
            };
            println!(
                "  [{status_label:<4}] {:<15} {}",
                check.label, check.detail
            );
            if let Some(cmd) = &check.fix_cmd {
                println!("         Fix: {cmd}");
            }
        }
        println!(
            "\nSummary: {} ok, {} warn, {} fail",
            summary.ok, summary.warn, summary.fail
        );
    }

    Ok(())
}

fn read_settings_readonly(db_path: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if !db_path.exists() {
        return map;
    }
    let Ok(conn) = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return map;
    };
    let Ok(mut stmt) = conn.prepare("SELECT setting_key, setting_value FROM app_settings") else {
        return map;
    };
    if let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) {
        for (k, v) in rows.filter_map(Result::ok) {
            map.insert(k, v);
        }
    }
    map
}

fn probe_binary_args(tool: &str) -> &'static [&'static str] {
    match tool {
        "kubectl" => &["version", "--client"],
        _ => &["--version"],
    }
}

fn extract_probe_version_line(stdout: &[u8], stderr: &[u8]) -> String {
    let text = if stdout.is_empty() {
        String::from_utf8_lossy(stderr)
    } else {
        String::from_utf8_lossy(stdout)
    };
    text.lines().next().unwrap_or("").trim().to_string()
}

fn probe_binary_info(tool: &str) -> Value {
    let resolved = crate::path_util::resolve_binary(tool);
    let mut cmd = std::process::Command::new(&resolved);
    crate::path_util::apply_path_to_cmd(&mut cmd);
    cmd.args(probe_binary_args(tool));

    match cmd.output() {
        Ok(out) => {
            let first_line = extract_probe_version_line(&out.stdout, &out.stderr);
            json!({
                "installed": true,
                "path": resolved,
                "version": first_line,
            })
        }
        Err(_) => json!({
            "installed": false,
            "path": resolved,
            "version": "",
        }),
    }
}

// ============================================================================
// 21. Headless AI Chat Handler
// ============================================================================

pub async fn handle_chat(
    args: ChatArgs,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let prompt = args.message.join(" ").trim().to_string();
    if prompt.is_empty() {
        return Err("Prompt must not be empty".to_string());
    }

    let i18n = I18n::new();
    if !use_json {
        print!("{}", i18n.t("thinking"));
        let _ = io::stdout().flush();
    }

    let req_payload = HeadlessChatRequest {
        prompt: prompt.clone(),
        provider: args.provider.clone(),
        model: args.model.clone(),
        allow_actions: args.yes,
        session_id: Some(args.session.clone()),
        mirror_ui: args.mirror_ui,
    };

    let outcome_res: Result<(String, Value, Option<String>), String> = if let Some(c) = client {
        let body = serde_json::to_value(&req_payload).map_err(|e| e.to_string())?;
        match c
            .post_json("/api/cli/chat", &[], &body, Duration::from_secs(180))
            .await
        {
            HttpOutcome::Ok(v) => {
                let reply = v
                    .get("reply")
                    .and_then(Value::as_str)
                    .map_or_else(|| v.to_string(), str::to_string);
                let tools_executed = v
                    .get("tools_executed")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                let navigated_to = v
                    .get("navigated_to")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                Ok((reply, tools_executed, navigated_to))
            }
            HttpOutcome::ApiErr(e) => Err(e),
            HttpOutcome::Unavailable(_) => {
                ensure_kb_init();
                agent_loop::run_headless_agent_detailed(req_payload)
                    .await
                    .map(|o| {
                        (
                            o.reply,
                            serde_json::to_value(&o.tools_executed).unwrap_or_else(|_| json!([])),
                            o.navigated_to,
                        )
                    })
            }
        }
    } else {
        ensure_kb_init();
        agent_loop::run_headless_agent_detailed(req_payload)
            .await
            .map(|o| {
                (
                    o.reply,
                    serde_json::to_value(&o.tools_executed).unwrap_or_else(|_| json!([])),
                    o.navigated_to,
                )
            })
    };

    if !use_json {
        print!("\r\x1b[2K");
        let _ = io::stdout().flush();
    }

    let (raw_reply, tools_executed, navigated_to) = outcome_res?;
    let (clean_reply, suggestions) = extract_suggestions(&raw_reply);

    if use_json {
        print_json_ok(&json!({
            "reply": clean_reply,
            "session_id": args.session,
            "allow_actions": args.yes,
            "mirror_ui": args.mirror_ui,
            "tools_executed": tools_executed,
            "navigated_to": navigated_to,
            "suggestions": suggestions,
        }));
    } else {
        println!("{clean_reply}");
        if !suggestions.is_empty() {
            println!("\nSuggested next prompts:");
            for s in &suggestions {
                println!("  • {s}");
            }
        }
    }

    Ok(())
}

// ============================================================================
// 22. MCP Server Handler
// ============================================================================

pub async fn handle_mcp() -> Result<(), String> {
    crate::mcp::run_stdio_server().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy_probe_input() -> DoctorProbeInput {
        DoctorProbeInput {
            desktop_api_reachable: true,
            bound_port: Some(11420),
            token_file_present: true,
            token_non_empty: true,
            token_permissions_0600: true,
            knowledge_db_exists: true,
            colima_installed: true,
            colima_version: "colima version 0.8.1".to_string(),
            colima_running: true,
            docker_installed: true,
            docker_version: "Docker version 27.3.1".to_string(),
            docker_socket: Some("unix:///Users/<user>/.colima/default/docker.sock".to_string()),
            limactl_installed: true,
            limactl_version: "limactl version 1.0.3".to_string(),
            kubectl_installed: true,
            kubectl_version: "Client Version: v1.31.0".to_string(),
            trivy_installed: true,
            trivy_version: "Version: 0.58.0".to_string(),
        }
    }

    #[test]
    fn evaluate_doctor_checks_all_ok_has_no_fix_commands() {
        let checks = evaluate_doctor_checks(&healthy_probe_input());
        let summary = summarize_doctor_checks(&checks);
        assert_eq!(summary, DoctorSummary { ok: 10, warn: 0, fail: 0 });
        for check in &checks {
            assert_eq!(check.status, DoctorStatus::Ok, "unexpected non-ok check: {}", check.id);
            assert!(check.fix_cmd.is_none(), "ok check {} must not carry fix_cmd", check.id);
        }
    }

    #[test]
    fn evaluate_doctor_checks_all_missing_emits_fix_cmd_for_every_warn_or_fail() {
        let input = DoctorProbeInput {
            desktop_api_reachable: false,
            bound_port: None,
            token_file_present: false,
            token_non_empty: false,
            token_permissions_0600: false,
            knowledge_db_exists: false,
            colima_installed: false,
            colima_version: String::new(),
            colima_running: false,
            docker_installed: false,
            docker_version: String::new(),
            docker_socket: None,
            limactl_installed: false,
            limactl_version: String::new(),
            kubectl_installed: false,
            kubectl_version: String::new(),
            trivy_installed: false,
            trivy_version: String::new(),
        };

        let checks = evaluate_doctor_checks(&input);
        let summary = summarize_doctor_checks(&checks);
        assert_eq!(summary.ok, 0);
        assert!(summary.fail >= 3, "expected colima, colima_vm, docker to fail");
        assert!(summary.warn >= 7);

        for check in &checks {
            assert_ne!(check.status, DoctorStatus::Ok);
            let cmd = check
                .fix_cmd
                .as_deref()
                .unwrap_or_else(|| panic!("warn/fail check {} missing fix_cmd", check.id));
            assert!(!cmd.trim().is_empty(), "empty fix_cmd on {}", check.id);
        }

        let trivy = checks.iter().find(|c| c.id == "trivy").expect("trivy check");
        assert_eq!(trivy.status, DoctorStatus::Warn);
        assert!(trivy.fix_cmd.as_deref().is_some_and(|c| c.contains("trivy")));
    }

    #[test]
    fn evaluate_doctor_checks_detects_permissive_token_and_stopped_vm() {
        let mut input = healthy_probe_input();
        input.desktop_api_reachable = false;
        input.bound_port = Some(11420);
        input.token_permissions_0600 = false;
        input.colima_running = false;
        input.docker_socket = None;

        let checks = evaluate_doctor_checks(&input);
        let summary = summarize_doctor_checks(&checks);
        assert_eq!(summary, DoctorSummary { ok: 6, warn: 4, fail: 0 });

        let api = checks.iter().find(|c| c.id == "desktop_api").expect("desktop_api");
        assert_eq!(api.status, DoctorStatus::Warn);
        assert!(api.detail.contains("11420"));
        assert!(api.fix_cmd.is_some());

        let token = checks.iter().find(|c| c.id == "api_token").expect("api_token");
        assert_eq!(token.status, DoctorStatus::Warn);
        assert_eq!(
            token.fix_cmd.as_deref(),
            Some("chmod 600 ~/.colima-ui/api_token")
        );

        let vm = checks.iter().find(|c| c.id == "colima_vm").expect("colima_vm");
        assert_eq!(vm.status, DoctorStatus::Warn);
        assert_eq!(vm.fix_cmd.as_deref(), Some("colima start"));

        let sock = checks.iter().find(|c| c.id == "docker_socket").expect("docker_socket");
        assert_eq!(sock.status, DoctorStatus::Warn);
        assert_eq!(sock.fix_cmd.as_deref(), Some("colima start"));
    }

    #[test]
    fn doctor_check_and_summary_serialize_with_expected_json_contract() {
        let checks = evaluate_doctor_checks(&healthy_probe_input());
        let summary = summarize_doctor_checks(&checks);
        let json_val = json!({
            "checks": checks,
            "summary": summary,
        });

        assert_eq!(json_val["checks"][0]["id"], "desktop_api");
        assert_eq!(json_val["checks"][0]["status"], "ok");
        assert!(json_val["checks"][0]["fix_cmd"].is_null());
        assert_eq!(json_val["summary"]["ok"], 10);
        assert_eq!(json_val["summary"]["warn"], 0);
        assert_eq!(json_val["summary"]["fail"], 0);
    }

    #[test]
    fn kubectl_probe_uses_plain_client_flag_and_extracts_version_line() {
        let args = probe_binary_args("kubectl");
        assert_eq!(args, ["version", "--client"]);
        assert!(
            !args.contains(&"--output=yaml"),
            "kubectl probe must not pass --output=yaml"
        );

        let version = extract_probe_version_line(
            b"Client Version: v1.36.2\nKustomize Version: v5.6.0\n",
            b"",
        );
        assert_eq!(version, "Client Version: v1.36.2");

        let from_stderr = extract_probe_version_line(b"", b"Client Version: v1.36.2\n");
        assert_eq!(from_stderr, "Client Version: v1.36.2");
    }
}
