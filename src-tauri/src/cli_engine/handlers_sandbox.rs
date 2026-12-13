//! GraphProtocol-powered CLI handlers for `cui sandbox ...` and `cui sandbox mcp`.

use std::time::Duration;

use serde_json::{Value, json};

use crate::commands::sandbox;

use super::args::SandboxCommand;
use super::client::{DesktopClient, gap_call};
use super::output::{print_human_value, print_json_ok, truncate};

pub async fn handle_sandbox_mcp(sandbox: Option<String>, repo: Option<String>) -> Result<(), String> {
    let scope = sandbox::ScopedSandboxMcpScope::from_flags(sandbox.as_deref(), repo.as_deref())?;
    sandbox::serve_scoped_mcp_stdio(scope).await
}

pub async fn handle_sandbox(
    action: SandboxCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        SandboxCommand::Ls => {
            let val = gap_call(
                client,
                "query",
                "sandboxList",
                json!({}),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No AI coding sandboxes found.");
                } else {
                    println!(
                        "{:<14} {:<16} {:<16} {:<14} REPO",
                        "ID", "NAME", "IMAGE", "STATUS"
                    );
                    for sb in arr {
                        println!(
                            "{:<14} {:<16} {:<16} {:<14} {}",
                            sb.get("id").and_then(Value::as_str).unwrap_or("-"),
                            truncate(sb.get("name").and_then(Value::as_str).unwrap_or("-"), 15),
                            truncate(sb.get("image").and_then(Value::as_str).unwrap_or("-"), 15),
                            sb.get("status").and_then(Value::as_str).unwrap_or("-"),
                            sb.get("repoPath").and_then(Value::as_str).unwrap_or("-"),
                        );
                    }
                }
            } else {
                print_human_value(&val);
            }
        }
        SandboxCommand::Branches { repo } => {
            let val = gap_call(
                client,
                "query",
                "sandboxBranches",
                json!({ "repo": repo }),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
        }
        SandboxCommand::Create {
            name,
            repo,
            reference,
            image,
            allow_network,
            workspace_only,
        } => {
            let val = gap_call(
                client,
                "mutation",
                "sandboxCreate",
                json!({
                    "name": name,
                    "repo": repo,
                    "reference": reference,
                    "image": image,
                    "allowNetwork": allow_network,
                    "workspaceOnly": workspace_only,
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
        SandboxCommand::Exec { id, argv } => {
            let val = gap_call(
                client,
                "mutation",
                "sandboxExec",
                json!({ "id": id, "argv": argv }),
                Duration::from_secs(90),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                let stdout = val.get("stdout").and_then(Value::as_str).unwrap_or("");
                let stderr = val.get("stderr").and_then(Value::as_str).unwrap_or("");
                if !stdout.is_empty() {
                    print!("{stdout}");
                }
                if !stderr.is_empty() {
                    eprint!("{stderr}");
                }
            }
        }
        SandboxCommand::Diff { id } => {
            let val = gap_call(
                client,
                "query",
                "sandboxDiff",
                json!({ "id": id }),
                Duration::from_secs(30),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(diff) = val.get("diff").and_then(Value::as_str) {
                println!("{diff}");
            } else {
                print_human_value(&val);
            }
        }
        SandboxCommand::Patch { id, output } => {
            let val = gap_call(
                client,
                "mutation",
                "sandboxExportPatch",
                json!({ "id": id, "outputPath": output }),
                Duration::from_secs(30),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(patch) = val.get("patch").and_then(Value::as_str) {
                print!("{patch}");
            } else {
                print_human_value(&val);
            }
        }
        SandboxCommand::Apply { id, repo, dry_run } => {
            let val = gap_call(
                client,
                "mutation",
                "sandboxApplyPatch",
                json!({ "id": id, "repo": repo, "dryRun": dry_run }),
                Duration::from_secs(30),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
        }
        SandboxCommand::Rm { id } => {
            let val = gap_call(
                client,
                "mutation",
                "sandboxRemove",
                json!({ "id": id }),
                Duration::from_secs(30),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
        }
        SandboxCommand::Mcp { sandbox, repo } => {
            return handle_sandbox_mcp(sandbox, repo).await;
        }
    }
    Ok(())
}
