//! GraphProtocol-powered CLI handlers for `cui mode ...`.

use std::time::Duration;

use serde_json::{Value, json};

use super::args::ModeCommand;
use super::client::{DesktopClient, gap_call};
use super::output::{print_human_value, print_json_ok};

fn val_u64(v: Option<&Value>) -> Option<u64> {
    v.and_then(|n| {
        n.as_u64().or_else(|| {
            n.as_f64()
                .filter(|f| f.is_finite() && *f >= 0.0 && f.fract() == 0.0)
                .map(|f| f as u64)
        })
    })
}

pub async fn handle_mode(
    action: ModeCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        ModeCommand::Status { profile } => {
            let val = gap_call(
                client,
                "query",
                "containerModes",
                json!({ "profile": profile }),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                let active = val.get("activeMode").and_then(Value::as_str).unwrap_or("normal");
                let in_sync = val.get("inSync").and_then(Value::as_bool).unwrap_or(false);
                let live_cnt = val_u64(val.get("liveRunningCount")).unwrap_or(0);
                let link_vm = val.get("linkVmResources").and_then(Value::as_bool).unwrap_or(false);
                let host_cpu = val_u64(val.get("hostCpu")).unwrap_or(0);
                let host_mem = val_u64(val.get("hostMemoryGib")).unwrap_or(0);
                let vm_cpu = val_u64(val.get("currentVmCpu"));
                let vm_mem = val_u64(val.get("currentVmMemoryGib"));
                let vm_str = match (vm_cpu, vm_mem) {
                    (Some(c), Some(m)) => format!("{c}C/{m}G"),
                    _ => "unknown".to_owned(),
                };
                println!(
                    "Container Modes ({profile}) — active: {active} | running: {live_cnt} | {} | vm-link: {} | vm: {vm_str} | host: {host_cpu}C/{host_mem}G",
                    if in_sync { "synced" } else { "modified" },
                    if link_vm { "on" } else { "off" }
                );
                if let Some(modes) = val.get("modes").and_then(Value::as_array) {
                    for m in modes {
                        let name = m.get("mode").and_then(Value::as_str).unwrap_or("-");
                        let init = m.get("initialized").and_then(Value::as_bool).unwrap_or(false);
                        let saved = val_u64(m.get("savedCount")).unwrap_or(0);
                        let cpu = val_u64(m.pointer("/vmProfile/cpu")).unwrap_or(0);
                        let mem = val_u64(m.pointer("/vmProfile/memoryGib")).unwrap_or(0);
                        let mark = if name == active { "*" } else { " " };
                        println!(
                            " {mark} {:<8}  saved={:<3}  init={:<5}  vm={}C/{}G",
                            name, saved, init, cpu, mem
                        );
                    }
                }
            }
        }
        ModeCommand::Switch {
            mode,
            profile,
            dry_run,
            init,
            restart_vm,
        } => {
            let init_strategy = init.as_deref().map(|s| match s {
                "copy" => "copy_current",
                "all" => "all_existing",
                other => other,
            });
            let mut input = json!({
                "profile": profile,
                "targetMode": mode,
                "dryRun": dry_run,
            });
            if let Some(st) = init_strategy {
                input["initStrategy"] = json!(st);
            }
            if restart_vm {
                input["applyVmRestart"] = json!(true);
            }
            let val = gap_call(
                client,
                "mutation",
                "switchContainerMode",
                input,
                Duration::from_secs(120),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if val.get("needsInit").and_then(Value::as_bool).unwrap_or(false) {
                println!(
                    "Mode `{mode}` has no saved snapshot yet. Re-run with --init empty|copy|all."
                );
            } else {
                print_human_value(&val);
            }
        }
        ModeCommand::Save { mode, profile } => {
            let mut input = json!({ "profile": profile, "source": "cli" });
            if let Some(m) = mode {
                input["mode"] = json!(m);
            }
            let val = gap_call(
                client,
                "mutation",
                "saveContainerModeSnapshot",
                input,
                Duration::from_secs(30),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                println!("Saved current running containers to mode snapshot.");
            }
        }
        ModeCommand::Pin { name, profile } => {
            let current = gap_call(
                client,
                "query",
                "containerModes",
                json!({ "profile": profile }),
                Duration::from_secs(15),
            )
            .await?;
            let mut pins: Vec<String> = current
                .get("pinnedContainers")
                .and_then(Value::as_array)
                .map_or_default(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                });
            let clean = name.trim().trim_start_matches('/').to_owned();
            if !pins.iter().any(|p| p == &clean) {
                pins.push(clean);
            }
            let val = gap_call(
                client,
                "mutation",
                "setContainerModeConfig",
                json!({ "profile": profile, "pinnedContainers": pins }),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                println!("Pinned `{name}` across all container modes.");
            }
        }
        ModeCommand::Unpin { name, profile } => {
            let current = gap_call(
                client,
                "query",
                "containerModes",
                json!({ "profile": profile }),
                Duration::from_secs(15),
            )
            .await?;
            let clean = name.trim().trim_start_matches('/');
            let pins: Vec<String> = current
                .get("pinnedContainers")
                .and_then(Value::as_array)
                .map_or_default(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .filter(|p| *p != clean)
                        .map(str::to_owned)
                        .collect()
                });
            let val = gap_call(
                client,
                "mutation",
                "setContainerModeConfig",
                json!({ "profile": profile, "pinnedContainers": pins }),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                println!("Unpinned `{name}` from container modes.");
            }
        }
        ModeCommand::Suggest {
            profile,
            apply,
            no_ai,
        } => {
            let val = gap_call(
                client,
                "mutation",
                "suggestContainerModeProfiles",
                json!({
                    "profile": profile,
                    "useAi": !no_ai,
                    "apply": apply,
                }),
                Duration::from_secs(30),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                let source = val.get("source").and_then(Value::as_str).unwrap_or("unknown");
                let model = val.get("model").and_then(Value::as_str);
                let summary = val.get("summary").and_then(Value::as_str).unwrap_or("");
                let host_cpu = val_u64(val.get("hostCpu")).unwrap_or(0);
                let host_mem = val_u64(val.get("hostMemoryGib")).unwrap_or(0);
                let host_free = val_u64(val.get("hostDiskFreeGib")).unwrap_or(0);
                let host_arch = val.get("hostArch").and_then(Value::as_str).unwrap_or("");
                let simd = val.get("simdTier").and_then(Value::as_str).unwrap_or("");
                let vm_str = match (
                    val_u64(val.get("currentVmCpu")),
                    val_u64(val.get("currentVmMemoryGib")),
                ) {
                    (Some(c), Some(m)) => format!("{c}C/{m}G"),
                    _ => "unknown".to_owned(),
                };
                let applied = val.get("applied").and_then(Value::as_bool).unwrap_or(false);
                let src_display = match model {
                    Some(m) if !m.is_empty() => format!("{source} ({m})"),
                    _ => source.to_owned(),
                };
                println!(
                    "VM Profile Suggestion ({profile}) — source: {src_display}{}",
                    if applied { " [APPLIED]" } else { "" }
                );
                println!("Host: {host_cpu}C / {host_mem}G RAM / {host_free}G free ({host_arch}, SIMD: {simd}) | Current VM: {vm_str}");
                if !summary.is_empty() {
                    println!("{summary}");
                }
                if let Some(modes) = val.get("modes").and_then(Value::as_object) {
                    for tier in ["minimum", "normal", "maximum"] {
                        if let Some(m) = modes.get(tier) {
                            let c = val_u64(m.get("cpu")).unwrap_or(0);
                            let mem = val_u64(m.get("memoryGib")).unwrap_or(0);
                            let rat = m.get("rationale").and_then(Value::as_str).unwrap_or("");
                            println!("  {tier:<8}  {c}C / {mem}G  — {rat}");
                        }
                    }
                }
                if let Some(reason) = val.get("fallbackReason").and_then(Value::as_str) {
                    if !reason.is_empty() {
                        println!("Note: {reason}");
                    }
                }
                if !applied {
                    println!("Run with `--apply` to save these targets and enable VM resource linking.");
                }
            }
        }
    }
    Ok(())
}
