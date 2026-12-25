use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Mutex;
use tokio::time::{interval, MissedTickBehavior};

use crate::commands::colima::ColimaInstance;
use crate::singleflight::SingleFlight;

/// Polling state shared between tasks
pub struct PollerState {
    pub instances: Arc<Mutex<Vec<ColimaInstance>>>,
    pub refresh_flight: Arc<SingleFlight>,
}

impl Default for PollerState {
    fn default() -> Self {
        Self {
            instances: Arc::new(Mutex::new(Vec::new())),
            refresh_flight: Arc::new(SingleFlight::new()),
        }
    }
}

/// Payload emitted to frontend
#[derive(Debug, Clone, Serialize)]
pub struct InstancesUpdate {
    pub instances: Vec<ColimaInstance>,
    pub timestamp: u64,
}

fn instances_changed(old: &[ColimaInstance], new: &[ColimaInstance]) -> bool {
    old.len() != new.len()
        || old.iter().zip(new.iter()).any(|(a, b)| {
            a.name != b.name
                || a.status != b.status
                || a.cpus != b.cpus
                || a.memory != b.memory
                || a.disk != b.disk
                || a.kubernetes != b.kubernetes
        })
}

/// Immediately read Colima instances from disk and broadcast `instances-update`
/// to both Desktop Tauri IPC (plus tray/capability invalidation) and SSE clients.
pub async fn broadcast_instances_now() {
    let Ok(parsed) =
        tokio::task::spawn_blocking(crate::instance_reader::list_instances_fast).await
    else {
        return;
    };
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    if let Some(app) = crate::docker_state::global_app_handle() {
        let state = app.state::<PollerState>();
        {
            let mut guard = state.instances.lock().await;
            if instances_changed(&guard, &parsed) {
                crate::commands::system_capabilities::invalidate();
            }
            *guard = parsed.clone();
        }
        crate::tray::refresh(app, &parsed);
    }

    let payload = serde_json::json!({
        "instances": parsed,
        "timestamp": ts,
    });
    crate::sse::emit_all("instances-update", &payload);
}

async fn refresh_once(handle: &AppHandle, instances: &Arc<Mutex<Vec<ColimaInstance>>>) {
    // Use the fast filesystem reader (shared with Tauri command and API server)
    let result = tokio::task::spawn_blocking(crate::instance_reader::list_instances_fast).await;

    if let Ok(parsed) = result {
        // Update shared state without holding the mutex across any `.await`
        {
            let mut guard = instances.lock().await;
            // An instance changing state flips Colima and Docker
            // between "installed but not running" and "usable", so the
            // capability cache must be dropped now rather than waiting
            // out its TTL — otherwise the UI keeps telling the user to
            // start something they just started.
            if instances_changed(&guard, &parsed) {
                crate::commands::system_capabilities::invalidate();
            }
            *guard = parsed.clone();
        }

        // The tray reads from this poller, not from sse.rs — that one
        // is a separate publisher for browser mode and never fires in
        // the desktop app.
        crate::tray::refresh(handle, &parsed);

        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        // Emit event to frontend
        let _ = handle.emit(
            "instances-update",
            InstancesUpdate {
                instances: parsed,
                timestamp: ts,
            },
        );
    }
}

/// Trigger an immediate instance refresh, coalesced lock-free via `SingleFlight`
/// with any in-flight 5s background tick or concurrent trigger.
pub async fn trigger_refresh_now(app: &AppHandle) {
    let state = app.state::<PollerState>();
    let handle = app.clone();
    let instances = state.instances.clone();
    let refresh_flight = state.refresh_flight.clone();

    refresh_flight
        .run(move || {
            let h = handle.clone();
            let inst = instances.clone();
            async move {
                refresh_once(&h, &inst).await;
            }
        })
        .await;
}

/// Start background polling for instance status
pub fn start_instance_poller(app: &AppHandle) {
    let handle = app.clone();

    // Get or create state
    let state = app.state::<PollerState>();
    let instances = state.instances.clone();
    let refresh_flight = state.refresh_flight.clone();

    tauri::async_runtime::spawn(async move {
        let mut tick = interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            tick.tick().await;
            let h = handle.clone();
            let inst = instances.clone();
            refresh_flight
                .run(move || {
                    let h = h.clone();
                    let inst = inst.clone();
                    async move {
                        refresh_once(&h, &inst).await;
                    }
                })
                .await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    fn sample_instance(name: &str, status: &str) -> ColimaInstance {
        ColimaInstance {
            name: name.to_string(),
            status: status.to_string(),
            arch: "aarch64".to_string(),
            cpus: 2,
            memory: 2,
            disk: 60,
            runtime: "docker".to_string(),
            address: String::new(),
            kubernetes: false,
        }
    }

    #[test]
    fn poller_state_default_is_backward_compatible() {
        let state = PollerState::default();
        assert!(state.instances.try_lock().is_ok_and(|g| g.is_empty()));
        assert!(state.refresh_flight.is_idle());
    }

    #[test]
    fn instances_changed_detects_name_status_and_length_diffs() {
        let running = vec![sample_instance("default", "Running")];
        let same = vec![sample_instance("default", "Running")];
        let stopped = vec![sample_instance("default", "Stopped")];
        let renamed = vec![sample_instance("dev", "Running")];
        let extra = vec![
            sample_instance("default", "Running"),
            sample_instance("dev", "Stopped"),
        ];

        assert!(!instances_changed(&running, &same));
        assert!(instances_changed(&running, &stopped));
        assert!(instances_changed(&running, &renamed));
        assert!(instances_changed(&running, &extra));

        let mut resized = sample_instance("default", "Running");
        resized.cpus = 8;
        assert!(instances_changed(&running, &[resized]));

        let mut more_ram = sample_instance("default", "Running");
        more_ram.memory = 16;
        assert!(instances_changed(&running, &[more_ram]));
    }

    #[test]
    fn instances_update_serializes_expected_fields() {
        let payload = InstancesUpdate {
            instances: vec![sample_instance("default", "Running")],
            timestamp: 1_700_000_000,
        };
        let val = serde_json::to_value(&payload).expect("serialize InstancesUpdate");
        assert_eq!(val["timestamp"], 1_700_000_000);
        assert_eq!(val["instances"][0]["name"], "default");
        assert_eq!(val["instances"][0]["status"], "Running");
    }

    #[tokio::test]
    async fn poller_refresh_flight_coalesces_overlapping_triggers() {
        let state = PollerState::default();
        let scans = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());

        let flight0 = Arc::clone(&state.refresh_flight);
        let scans0 = Arc::clone(&scans);
        let in_flight0 = Arc::clone(&in_flight);
        let release0 = Arc::clone(&release);

        let tick_task = tokio::spawn(async move {
            flight0
                .run(move || {
                    let s = Arc::clone(&scans0);
                    let inf = Arc::clone(&in_flight0);
                    let rel = Arc::clone(&release0);
                    async move {
                        let pass = s.fetch_add(1, Ordering::SeqCst) + 1;
                        if pass == 1 {
                            inf.notify_one();
                            rel.notified().await;
                        }
                    }
                })
                .await;
        });

        in_flight.notified().await;

        let mut on_demand = Vec::new();
        for _ in 0..8 {
            let f = Arc::clone(&state.refresh_flight);
            let s = Arc::clone(&scans);
            on_demand.push(tokio::spawn(async move {
                f.run(move || {
                    let s = Arc::clone(&s);
                    async move {
                        s.fetch_add(1, Ordering::SeqCst);
                    }
                })
                .await;
            }));
        }

        for h in on_demand {
            h.await.expect("on-demand refresh completes");
        }
        release.notify_one();
        tick_task.await.expect("tick refresh completes");

        assert_eq!(scans.load(Ordering::SeqCst), 2);
        assert!(state.refresh_flight.is_idle());
    }
}
