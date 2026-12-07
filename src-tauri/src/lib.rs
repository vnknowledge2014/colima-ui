pub mod error;
pub mod routes;
mod api_server;
pub use api_server::build_router;
pub mod commands;
pub mod pro;
pub mod subscription;
pub mod telemetry;
pub mod crash;
pub mod docker_state;
pub mod docker_events;
pub mod instance_reader;
pub mod shell_env;
pub mod path_util;
pub mod poller;
pub mod singleflight;
mod terminal_session;
pub mod adapters;
pub mod services;
pub mod mcp;
pub mod cli_engine;
pub mod a2a;
pub mod gap;

// Extracted from api_server.rs for single-responsibility
pub mod auth;
pub mod sse;
pub mod validation;
pub mod redact;
pub mod tls_roots;
pub mod tray;
pub mod platform;
pub mod helpers;
/// Long-running CLI commands whose output must not be buffered into RAM.
pub mod streaming_cmd;
pub mod transfer_registry;

use commands::ai_chat;
use commands::announcements;
use commands::colima;
use commands::compose;
use commands::compose_autofix;
use commands::compose_autofix_apply;
use commands::compose_diagnose;
use commands::containers;
use commands::diagnostics;
use commands::file_transfer;
use commands::runtime;
use commands::k8s_cluster;
use commands::k8s_resources;
use commands::kind;
use commands::knowledge_bank;
use commands::kubernetes;
use commands::lima;
use commands::metrics_collector;
use commands::models;
use commands::networks;
use commands::searxng;
use commands::security_scan;
use commands::shell_sandbox;
use commands::system;
use commands::terminal;
use commands::topology;
use commands::volumes;
use poller::PollerState;

/// Kill every pty on the way out.
///
/// Terminal sessions hold an ssh process inside the VM. Once the window is
/// gone there is no UI left to close them from, so they would survive the app.
fn reap_terminal_sessions(app: &tauri::AppHandle) {
    use tauri::Manager;
    // Clone the Arc out of managed state: the `State` guard borrows the handle.
    let mgr = (*app.state::<terminal_session::SharedSessionManager>()).clone();
    // Bound to a statement rather than used directly in `if let`: a scrutinee
    // temporary lives to the end of the enclosing block, which would outlive
    // `mgr` itself. Declared after `mgr`, so it drops first.
    let locked = mgr.lock();
    if let Ok(mut m) = locked {
        m.close_all();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Launchd gives GUI apps a bare environment. Two fixes, both needed for
    // the colima/dockerd socket discovery to behave like a user shell:
    //
    // 1. export XDG_CONFIG_HOME when absent — without it, colima 0.10.x falls
    //    back to a legacy ~/.colima, creating hollow stub dirs via MkdirAll on
    //    every spawned command, and then prefers that stub over the real XDG
    //    config home on all later resolutions.
    // 2. the gate is the LAYOUT, not the var: colima only resolves
    //    $XDG_CONFIG_HOME/colima when that dir exists — pre-create it so the
    //    resolution lands in the XDG home (also covers a machine whose
    //    XDG_CONFIG_HOME points at a relocated root never yet initialized).
    //
    // Adopt the rest of the user's shell env (LIMA_HOME, DOCKER_*, KUBECONFIG,
    // PATH) — one-shot via shell_env::adopt(); already-set vars stay.
    // Adopt the user's non-login shell env FIRST so:
    //  1. `LAUNCHD_ENV` records the genuine pre-adoption process env for the
    //     Environment page duality view before any fallback `set_var` runs.
    //  2. A custom `XDG_CONFIG_HOME` exported in `.zshenv` wins over our
    //     `$HOME/.config` fallback below.
    shell_env::adopt();

    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    let xdg_absent = match std::env::var("XDG_CONFIG_HOME") {
        Ok(v) => v.trim().is_empty(),
        Err(_) => true,
    };
    if xdg_absent {
        std::env::set_var("XDG_CONFIG_HOME", format!("{}/.config", home));
    }
    let colima_home_explicit = std::env::var("COLIMA_HOME")
        .ok()
        .is_some_and(|v| !v.trim().is_empty());
    if !colima_home_explicit && !instance_reader::legacy_colima_holds_state(&home) {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            let _ = std::fs::create_dir_all(std::path::PathBuf::from(&xdg).join("colima"));
        }
    }

    // Redact secrets from panic output before anything else can panic.
    crash::install();

    // Fix PATH so we can find colima, docker, limactl etc.
    // when launched from Finder/Dock (which doesn't inherit shell PATH)
    path_util::fix_path_env();

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_http::init())
        // Native file pickers for import/export. The picker records the user's
        // intent in the UI; it is not an authorization boundary — written paths
        // are confined in commands::file_transfer regardless of how they arrived.
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(PollerState::default())
        // One manager for the whole app: terminal tabs are Tauri commands, and
        // they all have to reach the same set of live ptys.
        .manage(terminal_session::create_session_manager())
        .setup(|app| {
            // Initialize Knowledge Bank (SQLite) idempotently
            let _ = ai_chat::ensure_knowledge_bank_initialized();
            // Best-effort background migration of legacy plaintext API keys into OS Keychain.
            tauri::async_runtime::spawn_blocking(|| {
                let _ = commands::secret_store::migrate_plaintext_settings_to_keychain();
            });

            // Record app startup (consent-gated; no-ops unless telemetry is on).
            // After DB init so the consent read has a table to read from.
            let app_version = app.package_info().version.to_string();
            tauri::async_runtime::spawn(async move {
                telemetry::record_app_started(app_version).await;
            });

            // Start HTTP API server for browser-mode access
            api_server::start_api_server();
            // Start background instance poller
            poller::start_instance_poller(app.handle());

            // The app's single metrics sampling loop. It stays idle until a
            // client subscribes to the `metrics.sample` topic, so starting it
            // here costs nothing when nobody has opened the Activity page.
            metrics_collector::spawn_collector();

            // Durable history, for installs entitled to it. A Free install
            // gets no writer and therefore no metrics.db at all.
            commands::metrics_store::start_if_entitled();

            // Scheduled rescans. A no-op unless the user switched them on, and
            // the loop re-checks entitlement before every round.
            commands::security_watch::start();

            // Setup DockerState
            use std::sync::Arc;
            use tauri::Manager;
            use tokio::sync::RwLock;
            let docker_state = Arc::new(RwLock::new(docker_state::DockerState::new()));
            docker_state::init_global_docker_state(docker_state.clone(), app.handle().clone());
            app.manage(docker_state.clone());

            // Start Docker state watcher
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                docker_state::start_docker_watcher(app_handle, docker_state).await;
            });

            // Self-healing listens and counts unconditionally; whether anything
            // is done about what it sees is decided per action, against the
            // kill switch and the subscription at the moment of acting. Wiring
            // it up on entitlement instead would leave a lapsed install with a
            // watcher it could not stop.
            commands::self_heal::spawn_watcher();
            commands::self_heal::spawn_sweeper();

            // A detonation instance that outlived its session is a VM holding
            // RAM with nobody watching it. Teardown covers every path the app
            // controls; this covers the one it does not — being killed while a
            // sample was running.
            commands::detonation::spawn_orphan_sweep();
            
            // Resource Saver Mode
            let resource_saver_state = Arc::new(RwLock::new(commands::system::ResourceSaverState::default()));
            app.manage(resource_saver_state.clone());
            commands::system::start_resource_saver_daemon(resource_saver_state);

            // Tray last: it reads the poller's instance list, so the poller has
            // to exist first. Failure here is logged and ignored — several
            // Linux desktops have no system tray and the app works without one.
            tray::init(app.handle());

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // Runtime info
            runtime::get_runtime_info,
            // Colima commands
            colima::list_instances,
            colima::start_instance,
            colima::stop_instance,
            colima::delete_instance,
            colima::instance_status,
            colima::get_ssh_command,
            colima::kubernetes_action,
            colima::collect_diagnostic_logs,
            commands::resolution::get_environment_resolutions,
            colima::create_worker_node,
            // Colima config (colima.yaml is the single source of truth)
            commands::colima_config::get_colima_config,
            commands::colima_config::preview_colima_config,
            commands::colima_config::apply_colima_config,
            // Docker commands
            containers::list_containers,
            containers::start_container,
            containers::stop_container,
            containers::restart_container,
            containers::remove_container,
            containers::container_logs,
            containers::list_images,
            containers::inspect_container,
            containers::remove_image,
            containers::pull_image,
            containers::prune_images,
            containers::inspect_image,
            containers::tag_image,
            containers::system_prune,
            containers::system_df,
            containers::container_stats,
            containers::all_container_stats,
            containers::container_top,
            containers::container_exec,
            containers::run_container,
            containers::rename_container,
            containers::pause_container,
            containers::unpause_container,
            containers::docker_diagnose,
            commands::container_diagnose::diagnose_stopped_container,
            commands::image_needs::inspect_image_needs,
            // Local Domains & Constrained Root CA
            commands::local_domains::get_local_domains_status,
            commands::local_domains::list_local_domains,
            commands::local_domains::start_local_domains_proxy,
            commands::local_domains::stop_local_domains_proxy,
            commands::local_domains::refresh_local_domains,
            commands::local_domains::get_local_ca_status,
            commands::local_domains::init_local_ca,
            commands::local_domains::install_local_ca,
            commands::local_domains::uninstall_local_ca,
            // Engine Migration
            commands::engine_migration::detect_external_engines,
            commands::engine_migration::inspect_engine_migration_source,
            commands::engine_migration::migrate_from_external_engine,
            // Volume commands
            volumes::list_volumes,
            volumes::create_volume,
            volumes::remove_volume,
            volumes::prune_volumes,
            volumes::inspect_volume,
            // Network commands
            networks::list_networks,
            networks::create_network,
            networks::remove_network,
            networks::inspect_network,
            networks::prune_networks,
            // Docker topology graph
            topology::get_topology,
            // Live metrics sampling period
            metrics_collector::set_metrics_interval,
            // Diagnostic bundle for bug reports
            diagnostics::diagnostic_bundle,
            diagnostics::save_diagnostic_bundle,
            // File + image transfers (background, cancellable)
            file_transfer::image_save,
            file_transfer::image_load,
            file_transfer::copy_to_container,
            file_transfer::copy_from_container,
            file_transfer::cancel_transfer,
            file_transfer::transfer_list,
            announcements::announcements_fetch,
            // Image vulnerability scanning
            security_scan::security_scan_image,
            security_scan::security_scan_cancel,
            security_scan::security_sbom_export,
            security_scan::security_audit_image,
            commands::security_triage::security_triage,
            commands::security_triage::security_autofix_propose,
            commands::security_history::security_score_history,
            commands::security_policy::security_policy_list,
            commands::security_policy::security_policy_save,
            commands::security_policy::security_policy_delete,
            commands::security_watch::security_watch_state,
            commands::security_watch::security_watch_set_enabled,
            commands::security_watch::security_watch_set_interval,
            commands::detonation::detonation_start,
            commands::detonation::detonation_cancel,
            commands::detonation::detonation_get,
            commands::detonation::detonation_list,
            commands::detonation::detonation_export,
            commands::falco_bridge::falco_state,
            commands::falco_bridge::falco_events,
            commands::falco_bridge::falco_set_watching,
            commands::falco_bridge::falco_watching,
            commands::falco_triage::falco_explain_payload,
            commands::security_rules::security_rule_pack,
            // Metrics history and alerts (Pro)
            commands::alerts::alerts_list_rules,
            commands::alerts::alerts_save_rule,
            commands::alerts::alerts_delete_rule,
            commands::alerts::alerts_recent_events,
            commands::alerts::alerts_backtest,
            // Self-healing rules (Pro; the kill switch is not gated)
            commands::self_heal::self_heal_list_rules,
            commands::self_heal::self_heal_save_rule,
            commands::self_heal::self_heal_recent_log,
            commands::self_heal::self_heal_is_enabled,
            commands::self_heal::self_heal_set_enabled,
            // Local action history
            commands::activity::activity_query,
            commands::activity_feed::activity_feed,
            commands::activity_feed::activity_export,
            commands::security_catalog::security_alternatives,
            // Model commands
            models::list_models,
            models::pull_model,
            models::serve_model,
            models::delete_model,
            // System commands
            system::check_system,
            system::get_colima_version,
            system::check_tool,
            system::check_homebrew,
            system::install_dependency,
            system::host_specs,
            commands::autostart::configure_autostart,
            commands::autostart::get_autostart_status,
            commands::engine_resources::engine_resources,
            commands::system_capabilities::get_system_capabilities,
            system::get_app_context,
            system::read_reference,
            tls_roots::get_tls_trust_status,
            // Compose commands
            compose::list_compose_projects,
            compose::compose_up,
            compose::compose_down,
            compose::compose_restart,
            compose::compose_stop,
            compose::compose_start,
            compose::compose_logs,
            compose::compose_ps,
            compose_diagnose::compose_validate,
            compose_diagnose::compose_diagnose,
            compose_autofix::compose_autofix_propose,
            compose_autofix_apply::compose_autofix_apply,
            compose_autofix_apply::compose_autofix_undo,
            compose_autofix_apply::compose_autofix_history,
            commands::compose_intel::inspect_compose_stack_intel,
            pro::pro_status,
            telemetry::telemetry_consent,
            telemetry::telemetry_should_prompt,
            telemetry::telemetry_set_consent,
            telemetry::telemetry_preview,
            telemetry::telemetry_feature_used,
            telemetry::telemetry_pro_gate_reached,
            telemetry::telemetry_checkout_opened,
            subscription::subscription_state,
            subscription::subscription_store,
            subscription::subscription_clear,
            // Kubernetes commands
            kubernetes::k8s_check,
            kubernetes::k8s_namespaces,
            kubernetes::k8s_pods,
            kubernetes::k8s_services,
            kubernetes::k8s_deployments,
            kubernetes::k8s_pod_logs,
            kubernetes::k8s_delete_pod,
            kubernetes::k8s_describe,
            kubernetes::k8s_exec,
            // Resource-scoped k8s operations. These shipped as HTTP routes
            // only, so they worked in browser mode and failed in the app.
            k8s_resources::k8s_apply,
            k8s_resources::k8s_yaml,
            k8s_resources::k8s_delete_resource,
            k8s_resources::k8s_restart,
            k8s_resources::k8s_generic_scale,
            k8s_resources::k8s_crds,
            k8s_resources::k8s_crd_resources,
            k8s_resources::k8s_pod_containers,
            k8s_resources::k8s_container_logs,
            // Cluster-scoped k8s operations.
            k8s_cluster::k8s_contexts,
            k8s_cluster::k8s_current_context,
            k8s_cluster::k8s_set_context,
            k8s_cluster::k8s_nodes_json,
            k8s_cluster::k8s_events_json,
            k8s_cluster::k8s_node_action,
            k8s_cluster::k8s_pf_list,
            k8s_cluster::k8s_pf_start,
            k8s_cluster::k8s_pf_stop,
            k8s_cluster::k8s_cluster_health,
            k8s_cluster::k8s_benchmark,
            // kind clusters.
            kind::kind_list,
            kind::kind_create,
            kind::kind_delete,
            kubernetes::k8s_scale,
            kubernetes::k8s_nodes,
            kubernetes::k8s_events,
            kubernetes::k8s_resources,
            // Lima commands
            lima::lima_create,
            lima::lima_list,
            lima::lima_start,
            lima::lima_stop,
            lima::lima_delete,
            lima::lima_info,
            lima::lima_shell,
            lima::lima_templates,
            // AI Chat
            ai_chat::ai_chat,
            ai_chat::ai_chat_stream,
            ai_chat::ai_list_models,
            ai_chat::ai_chat_load_history,
            ai_chat::ai_chat_save_message,
            ai_chat::ai_chat_clear_history,
            ai_chat::ai_chat_list_conversations,
            ai_chat::ai_chat_create_conversation,
            ai_chat::ai_chat_rename_conversation,
            ai_chat::ai_chat_delete_conversation,
            // Terminal (pty over IPC)
            terminal::terminal_create,
            terminal::terminal_write,
            terminal::terminal_resize,
            terminal::terminal_poll_exit,
            terminal::terminal_close,
            // AI Diagnostics — SearXNG + HTML→MD
            searxng::searxng_search,
            searxng::fetch_page_as_markdown,
            // Knowledge Bank
            commands::kb_articles::kb_list_articles,
            commands::kb_articles::kb_get_article,
            commands::kb_articles::kb_search_articles,
            knowledge_bank::kb_query,
            knowledge_bank::kb_feedback,
            knowledge_bank::kb_save_solution,
            knowledge_bank::kb_learn,
            knowledge_bank::kb_save_anti_pattern,
            knowledge_bank::add_memory,
            knowledge_bank::search_memory,
            knowledge_bank::get_all_memories,
            knowledge_bank::update_memory,
            knowledge_bank::delete_memory,
            knowledge_bank::save_preset_snapshot,
            knowledge_bank::load_preset_snapshot,
            knowledge_bank::list_all_preset_snapshots,
            knowledge_bank::get_setting,
            knowledge_bank::set_setting,
            knowledge_bank::get_all_settings,
            knowledge_bank::get_preset,
            knowledge_bank::get_all_presets,
            knowledge_bank::save_preset,
            knowledge_bank::delete_preset,
            // Shell Sandbox
            shell_sandbox::sandbox_classify,
            shell_sandbox::sandbox_execute,
            shell_sandbox::sandbox_execute_approved,
            // System and API Server
            api_server::get_platform,
            // The desktop webview's only way to get the HTTP API token, now
            // that the public endpoint that used to serve it is gone. Needed
            // for SSE, which cannot send an Authorization header.
            api_server::api_token,
            system::set_resource_saver,
            commands::agent_loop::run_headless_agent,
            // P2.2 Keychain Secret Storage
            commands::secret_store::get_secret_storage_status,
            commands::secret_store::save_ai_secret,
            commands::secret_store::delete_ai_secret,
            commands::secret_store::migrate_ai_secrets_to_keychain,
            // P2.3 Public Share Tunnels
            commands::share_tunnel::detect_share_providers,
            commands::share_tunnel::list_share_tunnels,
            commands::share_tunnel::start_share_tunnel,
            commands::share_tunnel::stop_share_tunnel,
            // P2.4 Host File Watch Bridge & Read-Only Container FS
            commands::file_watch_bridge::detect_container_bind_mounts,
            commands::file_watch_bridge::list_file_watch_bridges,
            commands::file_watch_bridge::start_file_watch_bridge,
            commands::file_watch_bridge::stop_file_watch_bridge,
            commands::container_fs::browse_container_fs,
            commands::container_fs::preview_container_file,
            commands::container_fs::open_container_fs_readonly,
            commands::container_fs::cleanup_container_fs_views,
            // Native GraphProtocol (GAP v1.2.4)
            commands::gap::gap_status,
            commands::gap::gap_metagraph,
            commands::gap::gap_search,
            commands::gap::gap_execute,
            commands::gap::gap_explain,
            commands::gap::gap_list_receipts,
            commands::gap::gap_verify_receipt,
            commands::gap::gap_list_approvals,
            commands::gap::gap_decide_approval,
            commands::gap::gap_export_pubkey,
            commands::gap::gap_export_provo,
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|app, event| {
            // Reap every pty on the way out. Terminal sessions hold an ssh
            // process inside the VM; without this they survive the window that
            // owned them and there is no longer any UI to close them from.
            if let tauri::RunEvent::ExitRequested { .. } = event {
                reap_terminal_sessions(app);
                commands::share_tunnel::reap_all_tunnels();
                commands::file_watch_bridge::reap_all_watch_bridges();
                // Same reasoning for streamed commands: a `docker save` started
                // from a window that is going away has nothing left to report to,
                // and would otherwise keep writing a file nobody is waiting for.
                streaming_cmd::kill_all_streams();
                auth::cleanup_session_credentials();
            }
        });
}
