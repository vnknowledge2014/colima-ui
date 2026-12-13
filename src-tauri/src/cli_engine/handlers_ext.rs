//! GraphProtocol-powered CLI handlers for `cui ext ...` (`Podbag P2`).

use std::fs;
use std::time::Duration;

use serde_json::{Value, json};

use super::args::ExtCommand;
use super::client::{DesktopClient, gap_call};
use super::output::{print_human_value, print_json_ok, truncate};

fn read_manifest_file(file: &str) -> Result<String, String> {
    let meta = fs::metadata(file).map_err(|e| format!("Failed reading manifest '{file}': {e}"))?;
    if meta.len() > 128 * 1024 {
        return Err(format!("Manifest file '{file}' exceeds maximum readable size (128 KiB)."));
    }
    fs::read_to_string(file).map_err(|e| format!("Failed reading manifest '{file}': {e}"))
}

pub async fn handle_ext(
    action: ExtCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        ExtCommand::Ls => {
            let val = gap_call(client, "query", "extensionsList", json!({}), Duration::from_secs(10))
                .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No declarative extensions found.");
                } else {
                    println!(
                        "{:<24} {:<14} {:<10} {:<10} DESCRIPTION",
                        "ID", "CATEGORY", "SOURCE", "ENABLED"
                    );
                    for item in arr {
                        let id = item.get("id").and_then(Value::as_str).unwrap_or("-");
                        let cat = item.get("category").and_then(Value::as_str).unwrap_or("-");
                        let source = item.get("source").and_then(Value::as_str).unwrap_or("-");
                        let enabled = item
                            .get("enabled")
                            .and_then(Value::as_bool)
                            .map_or("false", |b| if b { "true" } else { "false" });
                        let desc = item
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        println!(
                            "{:<24} {:<14} {:<10} {:<10} {}",
                            truncate(id, 23),
                            truncate(cat, 13),
                            truncate(source, 9),
                            enabled,
                            truncate(desc, 48)
                        );
                    }
                }
            } else {
                print_human_value(&val);
            }
        }
        ExtCommand::Validate { file } => {
            let manifest = read_manifest_file(&file)?;
            let val = gap_call(
                client,
                "query",
                "extensionValidate",
                json!({ "manifest": manifest }),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                let valid = val.get("valid").and_then(Value::as_bool).unwrap_or(false);
                if valid {
                    let id = val
                        .get("manifest")
                        .and_then(|m| m.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("-");
                    println!("Manifest valid: {id}");
                } else {
                    let errs = val
                        .get("errors")
                        .and_then(Value::as_array)
                        .map_or_else(
                            || "Validation failed".to_owned(),
                            |a| {
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join("; ")
                            },
                        );
                    return Err(errs);
                }
                if let Some(warnings) = val.get("warnings").and_then(Value::as_array) {
                    for w in warnings.iter().filter_map(Value::as_str) {
                        eprintln!("warning: {w}");
                    }
                }
            }
        }
        ExtCommand::Install { file } => {
            let manifest = read_manifest_file(&file)?;
            let val = gap_call(
                client,
                "mutation",
                "extensionInstall",
                json!({ "manifest": manifest }),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                let id = val.get("id").and_then(Value::as_str).unwrap_or("-");
                println!("Installed declarative extension '{id}'.");
            }
        }
        ExtCommand::Enable { id } => {
            let val = gap_call(
                client,
                "mutation",
                "extensionSetEnabled",
                json!({ "id": id, "enabled": true }),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                println!("Extension enabled.");
            }
        }
        ExtCommand::Disable { id } => {
            let val = gap_call(
                client,
                "mutation",
                "extensionSetEnabled",
                json!({ "id": id, "enabled": false }),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                println!("Extension disabled.");
            }
        }
        ExtCommand::Rm { id } => {
            let val = gap_call(
                client,
                "mutation",
                "extensionRemove",
                json!({ "id": id }),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                println!("Removed extension.");
            }
        }
        ExtCommand::Run {
            id,
            action,
            input,
            dry_run,
        } => {
            let action_input = match input {
                Some(raw) => serde_json::from_str::<Value>(&raw)
                    .map_err(|e| format!("Invalid --input JSON: {e}"))?,
                None => Value::Null,
            };
            let val = gap_call(
                client,
                "mutation",
                "extensionRunAction",
                json!({
                    "id": id,
                    "actionId": action,
                    "actionInput": action_input,
                    "dryRun": dry_run,
                }),
                Duration::from_secs(30),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
        }
    }
    Ok(())
}
