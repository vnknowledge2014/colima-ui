pub mod error;
pub mod routes;
mod api_server;
pub use api_server::{build_router, build_router_with_gateway};
pub mod commands;
pub mod pro;
pub mod subscription;
pub mod telemetry;
pub mod crash;
pub mod docker_state;
pub mod docker_events;
pub mod supervisor;
pub mod profile_actor;
pub mod circuit_guard;
pub mod event_ring;
pub mod instance_reader;
pub mod shell_env;
pub mod path_util;
pub mod poller;
pub mod singleflight;
mod terminal_session;
pub mod adapters;
pub mod services;
pub mod cli_engine;
pub mod gap;
pub mod ui_bridge;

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
use commands::diagnostics;
use commands::file_transfer;
use commands::metrics_collector;
use commands::system;
use commands::terminal;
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
            supervisor::register_external_daemon(
                "api-server",
                supervisor::RestartStrategy::OneForOne,
                api_server::start_api_server,
            );
            // Start background instance poller
            let poller_app = app.handle().clone();
            supervisor::register_external_daemon(
                "instance-poller",
                supervisor::RestartStrategy::OneForOne,
                move || poller::start_instance_poller(&poller_app),
            );

            // The app's single metrics sampling loop. It stays idle until a
            // client subscribes to the `metrics.sample` topic, so starting it
            // here costs nothing when nobody has opened the Activity page.
            supervisor::register_external_daemon(
                "metrics-collector",
                supervisor::RestartStrategy::OneForOne,
                metrics_collector::spawn_collector,
            );

            // Durable history, for installs entitled to it. A Free install
            // gets no writer and therefore no metrics.db at all.
            commands::metrics_store::start_if_entitled();

            // Scheduled rescans. A no-op unless the user switched them on, and
            // the loop re-checks entitlement before every round.
            supervisor::register_external_daemon(
                "security-watch",
                supervisor::RestartStrategy::OneForOne,
                commands::security_watch::start,
            );

            // Setup DockerState
            use std::sync::Arc;
            use tauri::Manager;
            use tokio::sync::RwLock;
            let docker_state = Arc::new(RwLock::new(docker_state::DockerState::new()));
            docker_state::init_global_docker_state(docker_state.clone(), app.handle().clone());
            app.manage(docker_state.clone());

            // Start Docker state watcher under OTP supervision (panic restart + backoff).
            let app_handle = app.handle().clone();
            let watcher_state = docker_state.clone();
            supervisor::spawn_supervised(
                "docker-watcher",
                supervisor::RestartStrategy::RestForOne,
                supervisor::RestartPolicy::default(),
                move || {
                    let ah = app_handle.clone();
                    let ds = watcher_state.clone();
                    async move {
                        docker_state::start_docker_watcher(ah, ds).await;
                    }
                },
            );

            // Self-healing listens and counts unconditionally; whether anything
            // is done about what it sees is decided per action, against the
            // kill switch and the subscription at the moment of acting. Wiring
            // it up on entitlement instead would leave a lapsed install with a
            // watcher it could not stop.
            supervisor::register_external_daemon(
                "self-heal-watcher",
                supervisor::RestartStrategy::OneForOne,
                commands::self_heal::spawn_watcher,
            );
            supervisor::register_external_daemon(
                "self-heal-sweeper",
                supervisor::RestartStrategy::OneForOne,
                commands::self_heal::spawn_sweeper,
            );

            // A detonation instance that outlived its session is a VM holding
            // RAM with nobody watching it. Teardown covers every path the app
            // controls; this covers the one it does not — being killed while a
            // sample was running.
            supervisor::register_external_daemon(
                "detonation-orphan-sweep",
                supervisor::RestartStrategy::OneForOne,
                commands::detonation::spawn_orphan_sweep,
            );

            // Resource Saver Mode
            let resource_saver_state = Arc::new(RwLock::new(commands::system::ResourceSaverState::default()));
            app.manage(resource_saver_state.clone());
            let saver_state = resource_saver_state.clone();
            supervisor::register_external_daemon(
                "resource-saver",
                supervisor::RestartStrategy::OneForOne,
                move || commands::system::start_resource_saver_daemon(saver_state),
            );

            // Tray last: it reads the poller's instance list, so the poller has
            // to exist first. Failure here is logged and ignored — several
            // Linux desktops have no system tray and the app works without one.
            tray::init(app.handle());

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // Native GraphProtocol (GAP v2.0.1) single control-plane + System-1 IPC bridge
            commands::gap::gap_execute,
            commands::gap::gap_decide,
            // Bootstrap & OS platform (Thin Shell)
            platform::get_platform,
            auth::api_token,
            // Interactive PTY terminal over Tauri IPC (Thin Shell)
            terminal::terminal_create,
            terminal::terminal_write,
            terminal::terminal_resize,
            terminal::terminal_poll_exit,
            terminal::terminal_close,
            // Token-by-token streaming LLM chat & unified AG-UI agent runtime (Thin Shell)
            ai_chat::ai_chat_stream,
            ai_chat::ai_agent_stream,
            ai_chat::ai_agent_resume,
            ai_chat::ai_truncate_messages_from,
            ai_chat::ai_list_schedules,
            ai_chat::ai_save_schedule,
            ai_chat::ai_delete_schedule,
            // OS Keychain Secret Storage (Thin Shell)
            commands::secret_store::get_secret_storage_status,
            commands::secret_store::save_ai_secret,
            commands::secret_store::delete_ai_secret,
            commands::secret_store::migrate_ai_secrets_to_keychain,
            // Multi-GB binary file transfers & OS native Finder/diagnostic dialogs (Thin Shell)
            file_transfer::image_save,
            file_transfer::image_load,
            file_transfer::copy_to_container,
            file_transfer::copy_from_container,
            file_transfer::cancel_transfer,
            file_transfer::transfer_list,
            diagnostics::save_diagnostic_bundle,
            commands::container_fs::open_container_fs_readonly,
            // OS binary installer stream & LaunchAgent/systemd autostart (Thin Shell)
            system::install_dependency,
            commands::autostart::configure_autostart,
            commands::autostart::get_autostart_status,
            // Best-effort closed-vocabulary UI telemetry funnel (Thin Shell)
            telemetry::telemetry_feature_used,
            telemetry::telemetry_pro_gate_reached,
            telemetry::telemetry_checkout_opened,
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|app, event| {
            // Reap every pty on the way out. Terminal sessions hold an ssh
            // process inside the VM; without this they survive the window that
            // owned them and there is no longer any UI to close them from.
            if let tauri::RunEvent::ExitRequested { .. } = event {
                supervisor::shutdown_all();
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
