//! Dual-transport (`HttpOrDirect`) handlers for Kiri P1 CLI subcommands:
//! - `cui container diagnose <id>`
//! - `cui image needs <image>`
//! - `cui domains {list,status,start,stop,refresh,ca}`
//! - `cui import {detect,inspect,run}`

use std::time::Duration;

use serde_json::{json, Value};

use crate::commands::{
    container_diagnose, container_fs,
    engine_migration::{self, ExternalEngineKind, MigrationPlan},
    file_watch_bridge, image_needs, local_domains, secret_store,
    share_tunnel::{self, ShareProviderKind},
};
use crate::tls_roots;

use super::args::{
    DomainsCaAction, DomainsCommand, FsCommand, ImportCommand, SecretsCommand, ShareCommand,
    TlsCommand, WatchCommand,
};
use super::client::{DesktopClient, HttpOutcome};
use super::output::{print_human_value, print_json_ok, truncate};

/// Handle `cui container diagnose <id>`.
pub async fn handle_container_diagnose(
    id: String,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = if let Some(c) = client {
        match c
            .get(
                "/api/containers/diagnose",
                &[("containerId", id.as_str())],
                Duration::from_secs(15),
            )
            .await
        {
            HttpOutcome::Ok(v) => v,
            HttpOutcome::ApiErr(e) => return Err(e),
            HttpOutcome::Unavailable(_) => {
                let diag = container_diagnose::diagnose_stopped_container(id).await?;
                serde_json::to_value(diag).map_err(|e| e.to_string())?
            }
        }
    } else {
        let diag = container_diagnose::diagnose_stopped_container(id).await?;
        serde_json::to_value(diag).map_err(|e| e.to_string())?
    };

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
    let val = if let Some(c) = client {
        match c
            .get(
                "/api/images/needs",
                &[("image", image.as_str())],
                Duration::from_secs(15),
            )
            .await
        {
            HttpOutcome::Ok(v) => v,
            HttpOutcome::ApiErr(e) => return Err(e),
            HttpOutcome::Unavailable(_) => {
                let report = image_needs::inspect_image_needs(image).await?;
                serde_json::to_value(report).map_err(|e| e.to_string())?
            }
        }
    } else {
        let report = image_needs::inspect_image_needs(image).await?;
        serde_json::to_value(report).map_err(|e| e.to_string())?
    };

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
                    let secret_tag = if item.get("isSecret").and_then(Value::as_bool) == Some(true) {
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
            let val = if let Some(c) = client {
                match c
                    .get("/api/local-domains", &[], Duration::from_secs(15))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let routes = local_domains::list_local_domains()
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(routes).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let routes = local_domains::list_local_domains()
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(routes).map_err(|e| e.to_string())?
            };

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
            let val = if let Some(c) = client {
                match c
                    .get("/api/local-domains/status", &[], Duration::from_secs(10))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let st = local_domains::get_local_domains_status()
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(st).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let st = local_domains::get_local_domains_status()
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(st).map_err(|e| e.to_string())?
            };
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
            let val = if let Some(c) = client {
                let body = json!({
                    "httpPort": http_port,
                    "httpsPort": https_port,
                    "tlsEnabled": tls,
                });
                match c
                    .post_json("/api/local-domains/start", &[], &body, Duration::from_secs(15))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let st = local_domains::start_local_domains_proxy(http_port, https_port, tls)
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(st).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let st = local_domains::start_local_domains_proxy(http_port, https_port, tls)
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(st).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        DomainsCommand::Stop => {
            let val = if let Some(c) = client {
                match c
                    .post_empty("/api/local-domains/stop", &[], Duration::from_secs(10))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let st = local_domains::stop_local_domains_proxy()
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(st).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let st = local_domains::stop_local_domains_proxy()
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(st).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        DomainsCommand::Refresh => {
            let val = if let Some(c) = client {
                match c
                    .post_empty("/api/local-domains/refresh", &[], Duration::from_secs(15))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let routes = local_domains::refresh_local_domains()
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(routes).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let routes = local_domains::refresh_local_domains()
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(routes).map_err(|e| e.to_string())?
            };
            if use_json {
                print_json_ok(&val);
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        DomainsCommand::Ca { action } => {
            let sub = action.unwrap_or(DomainsCaAction::Status);
            let val = match sub {
                DomainsCaAction::Status => {
                    if let Some(c) = client {
                        match c
                            .get("/api/local-domains/ca/status", &[], Duration::from_secs(10))
                            .await
                        {
                            HttpOutcome::Ok(v) => v,
                            HttpOutcome::ApiErr(e) => return Err(e),
                            HttpOutcome::Unavailable(_) => {
                                let ca = local_domains::get_local_ca_status()
                                    .await
                                    .map_err(|e| e.to_string())?;
                                serde_json::to_value(ca).map_err(|e| e.to_string())?
                            }
                        }
                    } else {
                        let ca = local_domains::get_local_ca_status()
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(ca).map_err(|e| e.to_string())?
                    }
                }
                DomainsCaAction::Init => {
                    if let Some(c) = client {
                        match c
                            .post_empty("/api/local-domains/ca/init", &[], Duration::from_secs(15))
                            .await
                        {
                            HttpOutcome::Ok(v) => v,
                            HttpOutcome::ApiErr(e) => return Err(e),
                            HttpOutcome::Unavailable(_) => {
                                let ca = local_domains::init_local_ca()
                                    .await
                                    .map_err(|e| e.to_string())?;
                                serde_json::to_value(ca).map_err(|e| e.to_string())?
                            }
                        }
                    } else {
                        let ca = local_domains::init_local_ca()
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(ca).map_err(|e| e.to_string())?
                    }
                }
                DomainsCaAction::Install => {
                    if let Some(c) = client {
                        match c
                            .post_empty(
                                "/api/local-domains/ca/install",
                                &[],
                                Duration::from_secs(30),
                            )
                            .await
                        {
                            HttpOutcome::Ok(v) => v,
                            HttpOutcome::ApiErr(e) => return Err(e),
                            HttpOutcome::Unavailable(_) => {
                                let ca = local_domains::install_local_ca()
                                    .await
                                    .map_err(|e| e.to_string())?;
                                serde_json::to_value(ca).map_err(|e| e.to_string())?
                            }
                        }
                    } else {
                        let ca = local_domains::install_local_ca()
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(ca).map_err(|e| e.to_string())?
                    }
                }
                DomainsCaAction::Uninstall => {
                    if let Some(c) = client {
                        match c
                            .post_empty(
                                "/api/local-domains/ca/uninstall",
                                &[],
                                Duration::from_secs(30),
                            )
                            .await
                        {
                            HttpOutcome::Ok(v) => v,
                            HttpOutcome::ApiErr(e) => return Err(e),
                            HttpOutcome::Unavailable(_) => {
                                let ca = local_domains::uninstall_local_ca()
                                    .await
                                    .map_err(|e| e.to_string())?;
                                serde_json::to_value(ca).map_err(|e| e.to_string())?
                            }
                        }
                    } else {
                        let ca = local_domains::uninstall_local_ca()
                            .await
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(ca).map_err(|e| e.to_string())?
                    }
                }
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
            let val = if let Some(c) = client {
                match c
                    .get("/api/migration/engines", &[], Duration::from_secs(15))
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let engines = engine_migration::detect_external_engines().await?;
                        serde_json::to_value(engines).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let engines = engine_migration::detect_external_engines().await?;
                serde_json::to_value(engines).map_err(|e| e.to_string())?
            };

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
            let val = if let Some(c) = client {
                match c
                    .get(
                        "/api/migration/inspect",
                        &[("socketPath", socket_path.as_str())],
                        Duration::from_secs(20),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let inv =
                            engine_migration::inspect_engine_migration_source(socket_path).await?;
                        serde_json::to_value(inv).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let inv = engine_migration::inspect_engine_migration_source(socket_path).await?;
                serde_json::to_value(inv).map_err(|e| e.to_string())?
            };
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
            let val = if let Some(c) = client {
                let body = serde_json::to_value(&plan).map_err(|e| e.to_string())?;
                match c
                    .post_json(
                        "/api/migration/execute",
                        &[],
                        &body,
                        Duration::from_secs(600),
                    )
                    .await
                {
                    HttpOutcome::Ok(v) => v,
                    HttpOutcome::ApiErr(e) => return Err(e),
                    HttpOutcome::Unavailable(_) => {
                        let report = engine_migration::migrate_from_external_engine(plan).await?;
                        serde_json::to_value(report).map_err(|e| e.to_string())?
                    }
                }
            } else {
                let report = engine_migration::migrate_from_external_engine(plan).await?;
                serde_json::to_value(report).map_err(|e| e.to_string())?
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

async fn http_get_or<F, Fut, T>(
    client: Option<&DesktopClient>,
    path: &str,
    query: &[(&str, &str)],
    timeout: Duration,
    direct: F,
) -> Result<Value, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
    T: serde::Serialize,
{
    if let Some(c) = client {
        match c.get(path, query, timeout).await {
            HttpOutcome::Ok(v) => return Ok(v),
            HttpOutcome::ApiErr(e) => return Err(e),
            HttpOutcome::Unavailable(_) => {}
        }
    }
    let val = direct().await?;
    serde_json::to_value(val).map_err(|e| e.to_string())
}

async fn http_post_or<F, Fut, T>(
    client: Option<&DesktopClient>,
    path: &str,
    body: Option<&Value>,
    timeout: Duration,
    direct: F,
) -> Result<Value, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
    T: serde::Serialize,
{
    if let Some(c) = client {
        let outcome = match body {
            Some(b) => c.post_json(path, &[], b, timeout).await,
            None => c.post_empty(path, &[], timeout).await,
        };
        match outcome {
            HttpOutcome::Ok(v) => return Ok(v),
            HttpOutcome::ApiErr(e) => return Err(e),
            HttpOutcome::Unavailable(_) => {}
        }
    }
    let val = direct().await?;
    serde_json::to_value(val).map_err(|e| e.to_string())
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
            let val = http_get_or(
                client,
                "/api/share-tunnels/providers",
                &[],
                Duration::from_secs(10),
                share_tunnel::detect_share_providers,
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                println!("{:<34} {:<10} {:<16} INSTALL", "PROVIDER", "INSTALLED", "VERSION");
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
            let val = http_get_or(
                client,
                "/api/share-tunnels",
                &[],
                Duration::from_secs(10),
                share_tunnel::list_share_tunnels,
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No active share tunnels.");
                } else {
                    println!("{:<18} {:<16} {:<8} {:<8} {:<8} PUBLIC URL", "ID", "PROVIDER", "PORT", "REQS", "STATUS");
                    for t in arr {
                        let id = t.get("id").and_then(Value::as_str).unwrap_or("-");
                        let prov = t.get("provider").and_then(Value::as_str).unwrap_or("-");
                        let port = t.get("targetPort").and_then(Value::as_u64).unwrap_or(0);
                        let reqs = t.get("requestsCount").and_then(Value::as_u64).unwrap_or(0);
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
            let body = json!({
                "provider": kind,
                "containerId": container_id,
                "containerName": container_name,
                "targetPort": port,
            });
            let val = http_post_or(
                client,
                "/api/share-tunnels/start",
                Some(&body),
                Duration::from_secs(20),
                || share_tunnel::start_share_tunnel(kind, container_id, container_name, port),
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
            let body = json!({ "tunnelId": tunnel_id });
            let val = http_post_or(
                client,
                "/api/share-tunnels/stop",
                Some(&body),
                Duration::from_secs(15),
                || share_tunnel::stop_share_tunnel(tunnel_id),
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
            let cid = container_id.clone();
            let val = http_get_or(
                client,
                "/api/watch-bridges/mounts",
                &[("containerId", container_id.as_str())],
                Duration::from_secs(15),
                || file_watch_bridge::detect_container_bind_mounts(cid),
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
                        let rw = m.get("rw").and_then(Value::as_bool).map_or("ro", |b| if b { "rw" } else { "ro" });
                        println!("{:<38} {:<30} {}", truncate(hp, 37), truncate(gp, 29), rw);
                    }
                }
            } else {
                print_human_value(&val);
            }
            Ok(())
        }
        WatchCommand::List => {
            let val = http_get_or(
                client,
                "/api/watch-bridges",
                &[],
                Duration::from_secs(10),
                file_watch_bridge::list_file_watch_bridges,
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else if let Some(arr) = val.as_array() {
                if arr.is_empty() {
                    println!("No active file watch bridges.");
                } else {
                    println!("{:<18} {:<16} {:<10} {:<8} HOST -> GUEST", "ID", "CONTAINER", "RUNNING", "SYNCED");
                    for b in arr {
                        let id = b.get("id").and_then(Value::as_str).unwrap_or("-");
                        let cname = b.get("containerName").and_then(Value::as_str).unwrap_or("-");
                        let running = b.get("running").and_then(Value::as_bool).map_or("no", |v| if v { "yes" } else { "no" });
                        let synced = b.get("eventsSynced").and_then(Value::as_u64).unwrap_or(0);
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
            let body = json!({
                "containerId": container_id,
                "hostPath": host_path,
                "guestPath": guest_path,
            });
            let val = http_post_or(
                client,
                "/api/watch-bridges/start",
                Some(&body),
                Duration::from_secs(20),
                || file_watch_bridge::start_file_watch_bridge(container_id, host_path, guest_path),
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
            let body = json!({ "bridgeId": bridge_id });
            let val = http_post_or(
                client,
                "/api/watch-bridges/stop",
                Some(&body),
                Duration::from_secs(15),
                || file_watch_bridge::stop_file_watch_bridge(bridge_id),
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
            let cid = container_id.clone();
            let p = path.clone();
            let val = http_get_or(
                client,
                "/api/container-fs/browse",
                &[("containerId", container_id.as_str()), ("path", path.as_str())],
                Duration::from_secs(15),
                || container_fs::browse_container_fs(cid, p),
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
                        let suffix = if e.get("isDir").and_then(Value::as_bool) == Some(true) {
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
            let cid = container_id.clone();
            let p = path.clone();
            let val = http_get_or(
                client,
                "/api/container-fs/preview",
                &[("containerId", container_id.as_str()), ("path", path.as_str())],
                Duration::from_secs(20),
                || container_fs::preview_container_file(cid, p),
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
            let body = json!({
                "containerId": container_id,
                "subpath": subpath,
            });
            let val = http_post_or(
                client,
                "/api/container-fs/open",
                Some(&body),
                Duration::from_secs(60),
                || container_fs::open_container_fs_readonly(container_id, subpath),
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

/// Handle `cui secrets {status,migrate}`.
pub async fn handle_secrets(
    action: SecretsCommand,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let val = match action {
        SecretsCommand::Status => {
            http_get_or(
                client,
                "/api/secrets/status",
                &[],
                Duration::from_secs(10),
                secret_store::get_secret_storage_status,
            )
            .await?
        }
        SecretsCommand::Migrate => {
            http_post_or(
                client,
                "/api/secrets/migrate",
                None,
                Duration::from_secs(15),
                secret_store::migrate_ai_secrets_to_keychain,
            )
            .await?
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
            let val = http_get_or(
                client,
                "/api/tls/trust-status",
                &[],
                Duration::from_secs(10),
                tls_roots::get_tls_trust_status,
            )
            .await?;
            if use_json {
                print_json_ok(&val);
            } else {
                let os_roots = val.get("osRootsLoaded").and_then(Value::as_u64).unwrap_or(0);
                let moz_roots = val.get("mozillaRootsLoaded").and_then(Value::as_u64).unwrap_or(0);
                let env_roots = val.get("customEnvRootsLoaded").and_then(Value::as_u64).unwrap_or(0);
                let total = val.get("totalRoots").and_then(Value::as_u64).unwrap_or(0);
                let env_var = val.get("customCaEnvVar").and_then(Value::as_str).unwrap_or("none");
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
