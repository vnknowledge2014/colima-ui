//! Dual-transport (`HttpOrDirect`) handlers for Kiri P1 CLI subcommands:
//! - `cui container diagnose <id>`
//! - `cui image needs <image>`
//! - `cui domains {list,status,start,stop,refresh,ca}`
//! - `cui import {detect,inspect,run}`

use std::time::Duration;

use serde_json::{json, Value};

use crate::commands::{
    container_diagnose,
    engine_migration::{self, ExternalEngineKind, MigrationPlan},
    image_needs, local_domains,
};

use super::args::{DomainsCaAction, DomainsCommand, ImportCommand};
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
