//! GraphProtocol-powered CLI handlers for `cui labs ...` (`Podbag P2`).

use std::time::Duration;

use serde_json::{Value, json};

use super::args::LabsCommand;
use super::client::{DesktopClient, gap_call};
use super::output::{print_human_value, print_json_ok, truncate};

pub async fn handle_labs(
    action: LabsCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        LabsCommand::Ls => {
            let val = gap_call(client, "query", "labsList", json!({}), Duration::from_secs(10))
                .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                println!(
                    "{:<24} {:<14} {:<10} TITLE",
                    "ID", "DIFFICULTY", "PROGRESS"
                );
                for lab in arr {
                    let id = lab.get("id").and_then(Value::as_str).unwrap_or("-");
                    let diff = lab.get("difficulty").and_then(Value::as_str).unwrap_or("-");
                    let done = lab
                        .get("completedSteps")
                        .and_then(|v| v.as_u64().or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)))
                        .unwrap_or(0);
                    let total = lab
                        .get("totalSteps")
                        .and_then(|v| v.as_u64().or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)))
                        .unwrap_or(0);
                    let title = lab.get("title").and_then(Value::as_str).unwrap_or("-");
                    println!(
                        "{:<24} {:<14} {:<10} {}",
                        truncate(id, 23),
                        truncate(diff, 13),
                        format!("{done}/{total}"),
                        truncate(title, 48)
                    );
                }
            } else {
                print_human_value(&val);
            }
        }
        LabsCommand::Show { id } => {
            let val = gap_call(
                client,
                "query",
                "labGet",
                json!({ "id": id }),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
        }
        LabsCommand::Verify { lab_id, step_id } => {
            let val = gap_call(
                client,
                "mutation",
                "labVerifyStep",
                json!({ "labId": lab_id, "stepId": step_id }),
                Duration::from_secs(30),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                let passed = val.get("passed").and_then(Value::as_bool).unwrap_or(false);
                let msg = val.get("message").and_then(Value::as_str).unwrap_or("");
                let obs = val
                    .get("observedSummary")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let tag = if passed { "PASS" } else { "FAIL" };
                println!("[{tag}] {msg}");
                if !obs.is_empty() {
                    println!("  observed: {obs}");
                }
            }
        }
        LabsCommand::Reset { lab_id } => {
            let val = gap_call(
                client,
                "mutation",
                "labReset",
                json!({ "labId": lab_id }),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                println!("Reset progress for lab.");
            }
        }
    }
    Ok(())
}
