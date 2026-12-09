//! GraphProtocol-powered CLI handlers for Kiri P1 & P2 subcommands:
//! `cui container diagnose`, `cui image needs`, `cui domains`, `cui import`,
//! `cui share`, `cui watch`, `cui fs`, `cui secrets` (Thin Shell Keychain), `cui tls`.

use std::time::Duration;

use serde_json::{json, Value};

use crate::commands::{
    container_fs,
    engine_migration::{ExternalEngineKind, MigrationPlan},
    secret_store,
    share_tunnel::ShareProviderKind,
};

use super::args::{
    DomainsCaAction, DomainsCommand, FsCommand, ImportCommand, SecretsCommand, ShareCommand,
    TlsCommand, WatchCommand,
};
use super::client::{DesktopClient, gap_call};
use super::output::{print_human_value, print_json_ok, truncate};

/// Handle `cui container diagnose <id>`.
pub async fn handle_container_diagnose(
    id: String,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = gap_call(
        client,
        "query",
        "diagnoseStoppedContainer",
        json!({ "containerId": id }),
        Duration::from_secs(15),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let cause = val.get("cause").and_then(Value::as_str).unwrap_or("unknown");
        let title = val.get("title").and_then(Value::as_str).unwrap_or("");
        let summary = val.get("summary").and_then(Value::as_str).unwrap_or("");
        let confidence = val
            .get("confidence")
            .and_then(Value::as_str)
            .unwrap_or("low");
        println!("[{cause} / {confidence}] {title}");
        if !summary.is_empty() {
            println!("  {summary}");
        }
        if let Some(evidence) = val.get("evidenceLine").and_then(Value::as_str) {
            if !evidence.trim().is_empty() {
                println!("  Evidence: {evidence}");
            }
        }
        if let Some(fixes) = val.get("quickFixes").and_then(Value::as_array) {
            for fix in fixes {
                if let Some(kind) = fix.get("kind").and_then(Value::as_str) {
                    println!("  QuickFix: {kind} ({fix})");
                }
            }
        }
    }
    Ok(())
}

/// Handle `cui image needs <image>`.
pub async fn handle_image_needs(
    image: String,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = gap_call(
        client,
        "query",
        "imageNeeds",
        json!({ "image": image }),
        Duration::from_secs(15),
    )
    .await?;

    if use_json {
        print_json_ok(&val);
    } else {
        let img = val.get("image").and_then(Value::as_str).unwrap_or("");
        let source = val.get("source").and_then(Value::as_str).unwrap_or("");
        println!("Image: {img} (source: {source})");
        if let Some(req) = val.get("requiredEnv").and_then(Value::as_array) {
            if !req.is_empty() {
                println!("Required environment variables:");
                for item in req {
                    let key = item.get("key").and_then(Value::as_str).unwrap_or("");
                    let desc = item
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let secret_tag = if item.get("isSecret").and_then(Value::as_bool) == Some(true)
                    {
                        " [secret]"
                    } else {
                        ""
                    };
                    println!("  - {key}{secret_tag}: {desc}");
                }
            }
        }
        if let Some(ports) = val.get("exposedPorts").and_then(Value::as_array) {
            if !ports.is_empty() {
                let joined: Vec<&str> = ports.iter().filter_map(Value::as_str).collect();
                println!("Exposed ports: {}", joined.join(", "));
            }
        }
    }
    Ok(())
}

/// Handle `cui domains {list,status,start,stop,refresh,ca}`.
pub async fn handle_domains(
    action: DomainsCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        DomainsCommand::List => {
            let val = gap_call(
                client,
                "query",
                "localDomainsList",
                json!({}),
                Duration::from_secs(15),
            )
            .await?;

            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No *.colima.localhost routes detected.");
                } else {
                    println!("{:<36} {:<22} {:<8} URL", "HOSTNAME", "UPSTREAM", "ACTIVE");
                    for r in arr {
                        let host = r.get("hostname").and_then(Value::as_str).unwrap_or("-");
                        let upstream = r
                            .get("upstreamAddr")
                            .and_then(Value::as_str)
                            .unwrap_or("-");
                        let active = r
                            .get("active")
                            .and_then(Value::as_bool)
                            .map_or("no", |b| if b { "yes" } else { "no" });
                        let url = r.get("httpUrl").and_then(Value::as_str).unwrap_or("-");
                        println!(
                            "{:<36} {:<22} {:<8} {}",
                            truncate(host, 35),
                            truncate(upstream, 21),
                            active,
                            url
                        );
                    }
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        DomainsCommand::Status => {
            let val = gap_call(
                client,
                "query",
                "localDomainsStatus",
                json!({}),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        DomainsCommand::Start {
            http_port,
            https_port,
            tls,
        } => {
            let val = gap_call(
                client,
                "mutation",
                "localDomainsStart",
                json!({
                    "httpPort": http_port,
                    "httpsPort": https_port,
                    "tlsEnabled": tls,
                }),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        DomainsCommand::Stop => {
            let val = gap_call(
                client,
                "mutation",
                "localDomainsStop",
                json!({}),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        DomainsCommand::Refresh => {
            let val = gap_call(
                client,
                "mutation",
                "localDomainsRefresh",
                json!({}),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        DomainsCommand::Ca { action } => {
            let (kind, field, timeout) = match action.unwrap_or(DomainsCaAction::Status) {
                DomainsCaAction::Status => ("query", "localCaStatus", Duration::from_secs(10)),
                DomainsCaAction::Init => ("mutation", "localCaInit", Duration::from_secs(15)),
                DomainsCaAction::Install => ("mutation", "localCaInstall", Duration::from_secs(30)),
                DomainsCaAction::Uninstall => {
                    ("mutation", "localCaUninstall", Duration::from_secs(30))
                }
            };
            let val = gap_call(client, kind, field, json!({}), timeout).await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
    }
}

pub(crate) fn parse_external_engine_kind(raw: &str) -> Result<ExternalEngineKind, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "docker_desktop" | "docker-desktop" | "dockerdesktop" | "docker" => {
            Ok(ExternalEngineKind::DockerDesktop)
        }
        "orb_stack" | "orb-stack" | "orbstack" => Ok(ExternalEngineKind::OrbStack),
        "podman" => Ok(ExternalEngineKind::Podman),
        "rancher_desktop" | "rancher-desktop" | "rancherdesktop" | "rancher" => {
            Ok(ExternalEngineKind::RancherDesktop)
        }
        other => Err(format!(
            "Unknown external engine '{other}'. Expected one of: docker_desktop, orb_stack, podman, rancher_desktop"
        )),
    }
}

/// Handle `cui import {detect,inspect,run}`.
pub async fn handle_import(
    action: ImportCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        ImportCommand::Detect => {
            let val = gap_call(
                client,
                "query",
                "migrationEngines",
                json!({}),
                Duration::from_secs(15),
            )
            .await?;

            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No external container engine sockets found.");
                } else {
                    println!(
                        "{:<18} {:<10} {:<8} {:<8} SOCKET",
                        "ENGINE", "AVAILABLE", "IMAGES", "VOLUMES"
                    );
                    for e in arr {
                        let name = e.get("name").and_then(Value::as_str).unwrap_or("-");
                        let avail = e
                            .get("available")
                            .and_then(Value::as_bool)
                            .map_or("no", |b| if b { "yes" } else { "no" });
                        let imgs = e.get("image_count").and_then(Value::as_u64).unwrap_or(0);
                        let vols = e.get("volume_count").and_then(Value::as_u64).unwrap_or(0);
                        let sock = e.get("socket_path").and_then(Value::as_str).unwrap_or("-");
                        println!(
                            "{:<18} {:<10} {:<8} {:<8} {}",
                            truncate(name, 17),
                            avail,
                            imgs,
                            vols,
                            sock
                        );
                    }
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        ImportCommand::Inspect { socket_path } => {
            let val = gap_call(
                client,
                "query",
                "migrationInspect",
                json!({ "socketPath": socket_path }),
                Duration::from_secs(20),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        ImportCommand::Run {
            from,
            profile,
            images,
            volumes,
            dry_run,
        } => {
            let source_engine = parse_external_engine_kind(&from)?;
            let plan = MigrationPlan {
                source_engine,
                target_profile: profile,
                selected_images: images,
                selected_volumes: volumes,
                dry_run,
            };
            let body = serde_json::to_value(&plan).map_err(|e| e.to_string())?;
            let val = gap_call(
                client,
                "mutation",
                "migrationExecute",
                json!({ "plan": body }),
                Duration::from_secs(300),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
    }
}

pub(crate) fn parse_share_provider_kind(raw: &str) -> Result<ShareProviderKind, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cloudflared" | "cloudflare" => Ok(ShareProviderKind::Cloudflared),
        "tailscalefunnel" | "tailscale_funnel" | "tailscale-funnel" | "tailscale" => {
            Ok(ShareProviderKind::TailscaleFunnel)
        }
        other => Err(format!(
            "Unknown share provider '{other}'. Expected one of: cloudflared, tailscaleFunnel"
        )),
    }
}

/// Handle `cui share {providers,list,start,stop}`.
pub async fn handle_share(
    action: ShareCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        ShareCommand::Providers => {
            let val = gap_call(
                client,
                "query",
                "shareProviders",
                json!({}),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                println!(
                    "{:<34} {:<10} {:<16} INSTALL",
                    "PROVIDER", "INSTALLED", "VERSION"
                );
                for p in arr {
                    let name = p.get("name").and_then(Value::as_str).unwrap_or("-");
                    let inst = p
                        .get("installed")
                        .and_then(Value::as_bool)
                        .map_or("no", |b| if b { "yes" } else { "no" });
                    let ver = p.get("version").and_then(Value::as_str).unwrap_or("-");
                    let hint = p.get("installHint").and_then(Value::as_str).unwrap_or("-");
                    println!(
                        "{:<34} {:<10} {:<16} {}",
                        truncate(name, 33),
                        inst,
                        truncate(ver, 15),
                        hint
                    );
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        ShareCommand::List => {
            let val = gap_call(
                client,
                "query",
                "shareList",
                json!({}),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No active share tunnels.");
                } else {
                    println!(
                        "{:<18} {:<16} {:<8} {:<8} {:<8} PUBLIC URL",
                        "ID", "PROVIDER", "PORT", "REQS", "STATUS"
                    );
                    for t in arr {
                        let id = t.get("id").and_then(Value::as_str).unwrap_or("-");
                        let prov = t.get("provider").and_then(Value::as_str).unwrap_or("-");
                        let port = t.get("targetPort").and_then(Value::as_u64).unwrap_or(0);
                        let reqs = t
                            .get("requestsCount")
                            .and_then(Value::as_u64)
                            .unwrap_or(0);
                        let status = t.get("status").and_then(Value::as_str).unwrap_or("-");
                        let url = t.get("publicUrl").and_then(Value::as_str).unwrap_or("-");
                        println!(
                            "{:<18} {:<16} {:<8} {:<8} {:<8} {}",
                            truncate(id, 17),
                            truncate(prov, 15),
                            port,
                            reqs,
                            status,
                            url
                        );
                    }
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        ShareCommand::Start {
            container_id,
            port,
            provider,
            container_name,
        } => {
            let kind = parse_share_provider_kind(&provider)?;
            let val = gap_call(
                client,
                "mutation",
                "shareStart",
                json!({
                    "provider": kind,
                    "containerId": container_id,
                    "containerName": container_name,
                    "targetPort": port,
                }),
                Duration::from_secs(20),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        ShareCommand::Stop { tunnel_id } => {
            let val = gap_call(
                client,
                "mutation",
                "shareStop",
                json!({ "tunnelId": tunnel_id }),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
    }
}

/// Handle `cui watch {mounts,list,start,stop}`.
pub async fn handle_watch(
    action: WatchCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        WatchCommand::Mounts { container_id } => {
            let val = gap_call(
                client,
                "query",
                "watchMounts",
                json!({ "containerId": container_id }),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No bind mounts detected.");
                } else {
                    println!("{:<38} {:<30} MODE", "HOST PATH", "GUEST PATH");
                    for m in arr {
                        let hp = m.get("hostPath").and_then(Value::as_str).unwrap_or("-");
                        let gp = m.get("guestPath").and_then(Value::as_str).unwrap_or("-");
                        let rw = m
                            .get("rw")
                            .and_then(Value::as_bool)
                            .map_or("ro", |b| if b { "rw" } else { "ro" });
                        println!("{:<38} {:<30} {}", truncate(hp, 37), truncate(gp, 29), rw);
                    }
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        WatchCommand::List => {
            let val = gap_call(
                client,
                "query",
                "watchList",
                json!({}),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No active file watch bridges.");
                } else {
                    println!(
                        "{:<18} {:<16} {:<10} {:<8} HOST -> GUEST",
                        "ID", "CONTAINER", "RUNNING", "SYNCED"
                    );
                    for b in arr {
                        let id = b.get("id").and_then(Value::as_str).unwrap_or("-");
                        let cname = b.get("containerName").and_then(Value::as_str).unwrap_or("-");
                        let running = b
                            .get("running")
                            .and_then(Value::as_bool)
                            .map_or("no", |v| if v { "yes" } else { "no" });
                        let synced = b
                            .get("eventsSynced")
                            .and_then(Value::as_u64)
                            .unwrap_or(0);
                        let hp = b.get("hostPath").and_then(Value::as_str).unwrap_or("-");
                        let gp = b.get("guestPath").and_then(Value::as_str).unwrap_or("-");
                        println!(
                            "{:<18} {:<16} {:<10} {:<8} {} -> {}",
                            truncate(id, 17),
                            truncate(cname, 15),
                            running,
                            synced,
                            hp,
                            gp
                        );
                    }
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        WatchCommand::Start {
            container_id,
            host_path,
            guest_path,
        } => {
            let val = gap_call(
                client,
                "mutation",
                "watchStart",
                json!({
                    "containerId": container_id,
                    "hostPath": host_path,
                    "guestPath": guest_path,
                }),
                Duration::from_secs(20),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        WatchCommand::Stop { bridge_id } => {
            let val = gap_call(
                client,
                "mutation",
                "watchStop",
                json!({ "bridgeId": bridge_id }),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
    }
}

/// Handle `cui fs {ls,cat,open}`.
pub async fn handle_fs(
    action: FsCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        FsCommand::Ls { container_id, path } => {
            let val = gap_call(
                client,
                "query",
                "containerFsBrowse",
                json!({ "containerId": container_id, "path": path }),
                Duration::from_secs(15),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("(empty directory)");
                } else {
                    println!("{:<12} {:<10} {:<20} NAME", "MODE", "SIZE", "MODIFIED");
                    for e in arr {
                        let mode = e.get("mode").and_then(Value::as_str).unwrap_or("-");
                        let size = e.get("size").and_then(Value::as_u64).unwrap_or(0);
                        let mod_time = e.get("modified").and_then(Value::as_str).unwrap_or("-");
                        let name = e.get("name").and_then(Value::as_str).unwrap_or("-");
                        let suffix =
                            if e.get("isDir").and_then(Value::as_bool) == Some(true) {
                                "/"
                            } else {
                                ""
                            };
                        println!(
                            "{:<12} {:<10} {:<20} {}{}",
                            truncate(mode, 11),
                            size,
                            truncate(mod_time, 19),
                            name,
                            suffix
                        );
                    }
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        FsCommand::Cat { container_id, path } => {
            let val = gap_call(
                client,
                "query",
                "containerFsPreview",
                json!({ "containerId": container_id, "path": path }),
                Duration::from_secs(20),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if val.get("isBinary").and_then(Value::as_bool) == Some(true) {
                let p = val.get("path").and_then(Value::as_str).unwrap_or("");
                let sz = val.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0);
                println!("Binary file {p} ({sz} bytes) — preview skipped.");
            } else {
                let content = val.get("content").and_then(Value::as_str).unwrap_or("");
                print!("{content}");
                if !content.ends_with('\n') {
                    println!();
                }
                if val.get("truncated").and_then(Value::as_bool) == Some(true) {
                    println!("[truncated at 256 KiB]");
                }
            }
            Ok(())
        }
        FsCommand::Open {
            container_id,
            subpath,
        } => {
            // Opening read-only container filesystem in OS Finder is a host Thin Shell action.
            let opened = container_fs::open_container_fs_readonly(container_id, subpath).await?;
            let val = serde_json::to_value(opened).map_err(|e| e.to_string())?;
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
    }
}

/// Handle `cui secrets {status,migrate}` via OS Keychain Thin Shell directly.
pub async fn handle_secrets(
    action: SecretsCommand,
    _client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = match action {
        SecretsCommand::Status => {
            let st = secret_store::get_secret_storage_status().await?;
            serde_json::to_value(st).map_err(|e| e.to_string())?
        }
        SecretsCommand::Migrate => {
            let st = secret_store::migrate_ai_secrets_to_keychain().await?;
            serde_json::to_value(st).map_err(|e| e.to_string())?
        }
    };
    if use_json {
        print_json_ok(&val);
    } else {
        print_human_value(&val);
    }
    Ok(())
}

/// Handle `cui tls status`.
pub async fn handle_tls(
    action: TlsCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    match action {
        TlsCommand::Status => {
            let val = gap_call(
                client,
                "query",
                "tlsTrustStatus",
                json!({}),
                Duration::from_secs(10),
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                let os_roots = val.get("osRootsLoaded").and_then(Value::as_u64).unwrap_or(0);
                let moz_roots = val
                    .get("mozillaRootsLoaded")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let env_roots = val
                    .get("customEnvRootsLoaded")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let total = val.get("totalRoots").and_then(Value::as_u64).unwrap_or(0);
                let env_var = val
                    .get("customCaEnvVar")
                    .and_then(Value::as_str)
                    .unwrap_or("none");
                println!(
                    "TLS Trust Store: {total} roots (OS Keychain: {os_roots}, Mozilla WebPKI: {moz_roots}, Custom Env [{env_var}]: {env_roots})"
                );
                if let Some(errs) = val.get("osErrors").and_then(Value::as_array) {
                    for e in errs {
                        if let Some(msg) = e.as_str() {
                            println!("  Warning: {msg}");
                        }
                    }
                }
            }
            Ok(())
        }
    }
}
