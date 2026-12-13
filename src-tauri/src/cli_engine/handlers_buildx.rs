//! GraphProtocol-powered CLI handlers for `cui buildx ...`.

use std::time::Duration;

use serde_json::{Value, json};

use super::args::BuildxCommand;
use super::client::{DesktopClient, gap_call};
use super::output::{print_human_value, print_json_ok, truncate};

pub async fn handle_buildx(
    action: BuildxCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        BuildxCommand::Ls => {
            let val = gap_call(
                client,
                "query",
                "buildxList",
                json!({}),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No Buildx builders configured.");
                } else {
                    println!(
                        "{:<20} {:<18} {:<10} PLATFORMS",
                        "NAME", "DRIVER", "STATUS"
                    );
                    for b in arr {
                        let name = b.get("name").and_then(Value::as_str).unwrap_or("-");
                        let star = if b.get("isDefault").and_then(Value::as_bool).unwrap_or(false) {
                            format!("{name}*")
                        } else {
                            name.to_owned()
                        };
                        let driver = b.get("driver").and_then(Value::as_str).unwrap_or("-");
                        let status = b.get("status").and_then(Value::as_str).unwrap_or("-");
                        let platforms = b
                            .get("platforms")
                            .and_then(Value::as_array)
                            .map_or_default(|p| {
                                p.iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            });
                        println!(
                            "{:<20} {:<18} {:<10} {}",
                            truncate(&star, 19),
                            truncate(driver, 17),
                            status,
                            platforms
                        );
                    }
                }
            } else {
                print_human_value(&val);
            }
        }
        BuildxCommand::Inspect { name } => {
            let val = gap_call(
                client,
                "query",
                "buildxInspect",
                json!({ "name": name }),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
        }
        BuildxCommand::Create {
            name,
            driver,
            platform,
            use_builder,
            bootstrap,
        } => {
            let val = gap_call(
                client,
                "mutation",
                "buildxCreate",
                json!({
                    "name": name,
                    "driver": driver,
                    "platforms": platform,
                    "use": use_builder,
                    "bootstrap": bootstrap,
                }),
                Duration::from_secs(180),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
        }
        BuildxCommand::Use { name } => {
            let val = gap_call(
                client,
                "mutation",
                "buildxUse",
                json!({ "name": name }),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
        }
        BuildxCommand::Rm { name } => {
            let val = gap_call(
                client,
                "mutation",
                "buildxRemove",
                json!({ "name": name }),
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
