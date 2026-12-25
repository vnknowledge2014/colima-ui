use bollard::query_parameters::{EventsOptions, ListContainersOptions, ListImagesOptions};
use bollard::Docker;
use futures_util::stream::StreamExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tokio::sync::RwLock;

#[derive(Debug, Clone)]
pub(crate) struct DockerSnapshot {
    pub containers: Vec<serde_json::Value>,
    pub images: Vec<serde_json::Value>,
    pub updated_at_ms: u64,
    pub generation: u64,
    pub connected: bool,
    containers_ready: bool,
    images_ready: bool,
}

impl DockerSnapshot {
    const fn empty() -> Self {
        Self {
            containers: Vec::new(),
            images: Vec::new(),
            updated_at_ms: 0,
            generation: 0,
            connected: false,
            containers_ready: false,
            images_ready: false,
        }
    }
}

static GLOBAL_DOCKER_STATE: OnceLock<Arc<RwLock<DockerState>>> = OnceLock::new();
static GLOBAL_APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();
static RECONNECT_NOTIFY: OnceLock<Arc<tokio::sync::Notify>> = OnceLock::new();
static DOCKER_SNAPSHOT: OnceLock<arc_swap::ArcSwap<DockerSnapshot>> = OnceLock::new();
static SNAPSHOT_GENERATION: AtomicU64 = AtomicU64::new(1);

fn docker_snapshot() -> &'static arc_swap::ArcSwap<DockerSnapshot> {
    DOCKER_SNAPSHOT.get_or_init(|| arc_swap::ArcSwap::from_pointee(DockerSnapshot::empty()))
}

fn snapshot_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn next_snapshot_generation() -> u64 {
    SNAPSHOT_GENERATION.fetch_add(1, Ordering::Relaxed)
}

fn publish_snapshot_event(snap: &DockerSnapshot) {
    let _ = crate::event_ring::publish(
        "docker-snapshot-updated",
        serde_json::json!({
            "generation": snap.generation,
            "connected": snap.connected,
            "containerCount": snap.containers.len(),
            "imageCount": snap.images.len(),
            "updatedAtMs": snap.updated_at_ms,
        }),
    );
}

fn filter_snapshot_containers(
    containers: &[serde_json::Value],
    all: bool,
) -> Vec<serde_json::Value> {
    if all {
        containers.to_vec()
    } else {
        containers
            .iter()
            .filter(|c| {
                c.get("State")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|s| s.eq_ignore_ascii_case("running"))
            })
            .cloned()
            .collect()
    }
}

fn read_containers_from_cell(
    cell: &arc_swap::ArcSwap<DockerSnapshot>,
    all: bool,
) -> Option<Vec<serde_json::Value>> {
    let snap = cell.load();
    if !snap.connected || snap.generation == 0 || !snap.containers_ready {
        return None;
    }
    Some(filter_snapshot_containers(&snap.containers, all))
}

fn read_images_from_cell(
    cell: &arc_swap::ArcSwap<DockerSnapshot>,
) -> Option<Vec<serde_json::Value>> {
    let snap = cell.load();
    if !snap.connected || snap.generation == 0 || !snap.images_ready {
        return None;
    }
    Some(snap.images.clone())
}

fn store_containers_in_cell(
    cell: &arc_swap::ArcSwap<DockerSnapshot>,
    mapped: Vec<serde_json::Value>,
) -> Arc<DockerSnapshot> {
    let updated_at_ms = snapshot_now_ms();
    let generation = next_snapshot_generation();
    cell.rcu(|prev| {
        Arc::new(DockerSnapshot {
            containers: mapped.clone(),
            images: prev.images.clone(),
            updated_at_ms,
            generation,
            connected: true,
            containers_ready: true,
            images_ready: prev.images_ready,
        })
    });
    cell.load_full()
}

fn store_images_in_cell(
    cell: &arc_swap::ArcSwap<DockerSnapshot>,
    mapped: Vec<serde_json::Value>,
) -> Arc<DockerSnapshot> {
    let updated_at_ms = snapshot_now_ms();
    let generation = next_snapshot_generation();
    cell.rcu(|prev| {
        Arc::new(DockerSnapshot {
            containers: prev.containers.clone(),
            images: mapped.clone(),
            updated_at_ms,
            generation,
            connected: true,
            containers_ready: prev.containers_ready,
            images_ready: true,
        })
    });
    cell.load_full()
}

fn invalidate_cell(cell: &arc_swap::ArcSwap<DockerSnapshot>) {
    let updated_at_ms = snapshot_now_ms();
    cell.rcu(|prev| {
        Arc::new(DockerSnapshot {
            containers: prev.containers.clone(),
            images: prev.images.clone(),
            updated_at_ms,
            generation: 0,
            connected: prev.connected,
            containers_ready: false,
            images_ready: false,
        })
    });
}

fn clear_cell_disconnected(cell: &arc_swap::ArcSwap<DockerSnapshot>) -> Arc<DockerSnapshot> {
    let snap = Arc::new(DockerSnapshot {
        containers: Vec::new(),
        images: Vec::new(),
        updated_at_ms: snapshot_now_ms(),
        generation: 0,
        connected: false,
        containers_ready: false,
        images_ready: false,
    });
    cell.store(Arc::clone(&snap));
    snap
}

/// Returns true when `state` is the process-wide global `DockerState` instance
/// (and not an isolated unit-test state).
pub(crate) fn is_global_docker_state(state: &Arc<RwLock<DockerState>>) -> bool {
    GLOBAL_DOCKER_STATE
        .get()
        .is_some_and(|global| Arc::ptr_eq(global, state))
}

/// Wait-free snapshot read for containers (< 10 us). Returns `None` when disconnected,
/// invalidated (`generation == 0`), or not yet populated with a full container list.
pub(crate) fn snapshot_containers_waitfree(all: bool) -> Option<Vec<serde_json::Value>> {
    read_containers_from_cell(docker_snapshot(), all)
}

/// Wait-free snapshot read for images (< 10 us). Returns `None` when disconnected,
/// invalidated (`generation == 0`), or not yet populated with a fresh image list.
pub(crate) fn snapshot_images_waitfree() -> Option<Vec<serde_json::Value>> {
    read_images_from_cell(docker_snapshot())
}

/// Invalidate the wait-free snapshot (`generation = 0`) so the next read hits the daemon fresh.
pub(crate) fn invalidate_docker_snapshot() {
    invalidate_cell(docker_snapshot());
}

/// Atomically warm the wait-free snapshot with a freshly fetched full container list.
pub(crate) fn store_fresh_containers(mapped: Vec<serde_json::Value>) {
    let _ = store_containers_in_cell(docker_snapshot(), mapped);
}

/// Atomically warm the wait-free snapshot with a freshly fetched image list.
pub(crate) fn store_fresh_images(mapped: Vec<serde_json::Value>) {
    let _ = store_images_in_cell(docker_snapshot(), mapped);
}

fn reconnect_notify() -> &'static Arc<tokio::sync::Notify> {
    RECONNECT_NOTIFY.get_or_init(|| Arc::new(tokio::sync::Notify::new()))
}

/// Initialize global references to DockerState and AppHandle for lifecycle notifications.
pub fn init_global_docker_state(state: Arc<RwLock<DockerState>>, app: AppHandle) {
    let _ = GLOBAL_DOCKER_STATE.set(state);
    let _ = GLOBAL_APP_HANDLE.set(app);
}

/// Access the Desktop `AppHandle` when running inside the Tauri application.
pub fn global_app_handle() -> Option<&'static AppHandle> {
    GLOBAL_APP_HANDLE.get()
}

/// Access the shared `DockerState` handle when initialized by the Desktop runtime.
pub fn global_docker_state() -> Option<Arc<RwLock<DockerState>>> {
    GLOBAL_DOCKER_STATE.get().cloned()
}

/// Centralized lifecycle helper called when an instance is stopping or being deleted.
/// Suppresses watcher reconnection, clears Docker caches, invalidates socket probe cache,
/// and broadcasts connection-lost and empty state events over both SSE and Tauri IPC.
pub fn notify_instance_stopping(profile: &str) {
    crate::path_util::invalidate_probe_cache();
    crate::commands::system_capabilities::invalidate();

    if let Some(state) = GLOBAL_DOCKER_STATE.get() {
        match state.try_write() {
            Ok(mut lock) => {
                lock.docker = None;
                lock.containers_cache = vec![];
                lock.images_cache = vec![];
                lock.suppressed = true;
            }
            Err(_) => {
                let state_clone = state.clone();
                tauri::async_runtime::spawn(async move {
                    let mut lock = state_clone.write().await;
                    lock.docker = None;
                    lock.containers_cache = vec![];
                    lock.images_cache = vec![];
                    lock.suppressed = true;
                });
            }
        }
    }

    let snap = clear_cell_disconnected(docker_snapshot());
    publish_snapshot_event(&snap);

    let payload = serde_json::json!({ "profile": profile });
    let empty_state = serde_json::json!({ "containers": [], "images": [] });
    crate::sse::publish_sse_event("docker-connection-lost", &payload);
    crate::sse::publish_sse_event("docker-state-updated", &empty_state);

    if let Some(app) = GLOBAL_APP_HANDLE.get() {
        let _ = app.emit("docker-connection-lost", payload);
        let _ = app.emit("docker-state-updated", empty_state);
    }
}

/// Centralized lifecycle helper called when an instance has started or is starting.
/// Invalidates socket probe cache and unsets the suppressed flag so the watcher can reconnect.
pub fn notify_instance_started(_profile: &str) {
    crate::path_util::invalidate_probe_cache();
    crate::commands::system_capabilities::invalidate();

    if let Some(state) = GLOBAL_DOCKER_STATE.get() {
        match state.try_write() {
            Ok(mut lock) => {
                lock.suppressed = false;
            }
            Err(_) => {
                let state_clone = state.clone();
                tauri::async_runtime::spawn(async move {
                    let mut lock = state_clone.write().await;
                    lock.suppressed = false;
                });
            }
        }
    }
    invalidate_docker_snapshot();
    reconnect_notify().notify_waiters();
}

/// Immediately push an updated containers snapshot to both Desktop Tauri IPC
/// and SSE clients, preserving the cached images list without an extra daemon query.
pub(crate) async fn broadcast_containers_now(mapped_containers: Vec<serde_json::Value>) {
    let images = if let Some(state) = GLOBAL_DOCKER_STATE.get() {
        let mut lock = state.write().await;
        lock.containers_cache = mapped_containers.clone();
        lock.images_cache.clone()
    } else {
        Vec::new()
    };
    let snap = store_containers_in_cell(docker_snapshot(), mapped_containers.clone());
    publish_snapshot_event(&snap);
    crate::sse::emit_all(
        "docker-state-updated",
        &serde_json::json!({
            "containers": mapped_containers,
            "images": images,
        }),
    );
}

/// Returns true if an instance stop/delete operation is actively suppressing reconnection.
pub fn is_suppressed() -> bool {
    GLOBAL_DOCKER_STATE
        .get()
        .and_then(|s| s.try_read().ok().map(|g| g.suppressed))
        .unwrap_or(false)
}

/// Connect to Docker via the Colima socket.
/// This is essential because macOS .app bundles don't inherit DOCKER_HOST,
/// and Colima doesn't create /var/run/docker.sock (which Bollard defaults to).
/// Connect to whichever daemon this machine has.
///
/// `pub(crate)` because the SSE watcher needs the *same* answer: it once had its
/// own copy, and when that copy was removed in favour of calling this, the
/// difference between them turned out to be the `connect_with_defaults()`
/// fallback — i.e. every machine running Docker Desktop rather than colima.
fn normalize_docker_host_uri(host: &str) -> String {
    let trimmed = host.trim();
    if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("unix://{trimmed}")
    }
}

/// Connect to `host` with an unpinned API version (`bollard 0.22+` sends `/v1.57`
/// on explicit `connect_with_unix`, which Docker 29.5.2 / API 1.54 rejects with HTTP 400).
/// `Docker::connect_with_host` unpins the version so requests resolve against the daemon default
/// until `negotiate_version()` pins to `min(client, server)`.
fn connect_host_unpinned(host: &str) -> Result<Docker, bollard::errors::Error> {
    Docker::connect_with_host(&normalize_docker_host_uri(host))
        .map(|d| d.with_timeout(std::time::Duration::from_secs(5)))
}

pub(crate) fn connect_bollard() -> Option<Docker> {
    // Try Colima socket detection first
    if let Some((host, _)) = crate::path_util::detect_docker_host() {
        // host is like "unix:///Users/mike/.colima/default/docker.sock"
        if let Ok(d) = connect_host_unpinned(&host) {
            return Some(d);
        }
    }
    // Fallback to defaults (works if /var/run/docker.sock exists or DOCKER_HOST is set)
    Docker::connect_with_defaults()
        .ok()
        .map(|d| d.with_timeout(std::time::Duration::from_secs(5)))
}

pub struct DockerState {
    pub docker: Option<Docker>,
    pub containers_cache: Vec<serde_json::Value>,
    pub images_cache: Vec<serde_json::Value>,
    /// When true, the watcher must NOT reconnect or push data.
    /// Set by stop_instance/delete_instance before running the colima command.
    /// The watcher auto-clears this when the socket is truly gone (detect_docker_host() returns None).
    pub suppressed: bool,
    /// True once the watcher has emitted a containerd-unsupported warning.
    /// Reset when no containerd profile is running, so a later switch to
    /// containerd is still reported.
    pub containerd_warned: bool,
}

impl DockerState {
    /// Creates a new DockerState. Never panics — if Docker is unavailable,
    /// `docker` is `None` and caches start empty.
    pub fn new() -> Self {
        let docker = connect_bollard();
        if docker.is_none() {
            let containerd = crate::instance_reader::running_containerd_profiles();
            if containerd.is_empty() {
                eprintln!("[DockerState] Docker daemon not reachable — starting with empty state");
            } else {
                eprintln!(
                    "[DockerState] Docker daemon not reachable — running Colima profile(s) use the unsupported containerd runtime: {}. Use `colima start --runtime docker`.",
                    containerd.join(", ")
                );
            }
        }
        Self {
            docker,
            containers_cache: vec![],
            images_cache: vec![],
            suppressed: false,
            containerd_warned: false,
        }
    }

    /// Returns a reference to the Docker client, or an error if not connected.
    #[allow(dead_code)]
    pub fn docker(&self) -> Result<&Docker, String> {
        self.docker.as_ref().ok_or_else(|| "Docker daemon is not connected".to_string())
    }
}

impl Default for DockerState {
    fn default() -> Self {
        Self::new()
    }
}

/// Resilient Docker event watcher with auto-reconnect.
/// Runs forever: connects → streams events → on disconnect, clears state → retries.
/// Push-based (no polling) — same approach as OrbStack.
pub async fn start_docker_watcher(app: AppHandle, state: Arc<RwLock<DockerState>>) {
    init_global_docker_state(state.clone(), app.clone());
    loop {
        // Check suppression flag — stop/delete in progress, don't reconnect
        {
            let is_suppressed = state.read().await.suppressed;
            if is_suppressed {
                // Socket might still exist during shutdown — check if it's truly gone
                if crate::path_util::detect_docker_host().is_none() {
                    // Socket gone → clear suppression so watcher can reconnect when instance starts again
                    state.write().await.suppressed = false;
                }
                tokio::select! {
                    _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                    _ = reconnect_notify().notified() => {}
                }
                continue;
            }
        }

        // Try to connect (or reconnect) to Docker daemon via Colima socket
        let docker = match connect_bollard() {
            Some(d) => {
                // Negotiate API version against the daemon (e.g. Docker 29.5.2 caps at 1.54
                // while bollard 0.22 defaults to 1.57). Falls back to unversioned ping.
                match tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    d.clone().negotiate_version(),
                )
                .await
                {
                    Ok(Ok(negotiated)) => {
                        eprintln!(
                            "[DockerWatcher] Connected to Docker daemon (API v{})",
                            negotiated.client_version()
                        );
                        negotiated
                    }
                    _ => match tokio::time::timeout(std::time::Duration::from_secs(5), d.ping()).await {
                        Ok(Ok(_)) => {
                            eprintln!("[DockerWatcher] Connected to Docker daemon (unversioned API)");
                            d
                        }
                        _ => {
                            eprintln!("[DockerWatcher] Docker ping failed or timed out");
                            tokio::select! {
                                _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                                _ = reconnect_notify().notified() => {}
                            }
                            continue;
                        }
                    },
                }
            }
            None => {
                let containerd = crate::instance_reader::running_containerd_profiles();
                if !containerd.is_empty() {
                    let mut lock = state.write().await;
                    if !lock.containerd_warned {
                        lock.containerd_warned = true;
                        let payload = serde_json::json!({
                            "runtime": "containerd",
                            "profiles": containerd,
                        });
                        crate::sse::publish_sse_event("docker-unsupported-runtime", &payload);
                        let _ = app.emit("docker-unsupported-runtime", payload.clone());
                        eprintln!(
                            "[DockerWatcher] containerd runtime is unsupported for profile(s): {}. Use `colima start --runtime docker`.",
                            containerd.join(", ")
                        );
                    }
                } else {
                    state.write().await.containerd_warned = false;
                }
                tokio::select! {
                    _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                    _ = reconnect_notify().notified() => {}
                }
                continue;
            }
        };

        // Update DockerState with fresh connection (so list_containers/list_images use it)
        {
            let mut lock = state.write().await;
            // Double-check suppression in case stop was called between connect and here
            if lock.suppressed {
                continue;
            }
            lock.docker = Some(docker.clone());
        }

        // Initial fetch on (re)connect — push to frontend immediately.
        //
        // Both transports, not just Tauri. Browser-mode clients are driven by
        // container events, and a recovery produces none: after a VM restart
        // with nothing running there is simply nothing to report, so a client
        // that only reacts to events would sit on pre-outage data forever.
        if let Ok(data) = update_cache(&docker, &state).await {
            crate::sse::publish_sse_event("docker-state-updated", &data);
            let _ = app.emit("docker-state-updated", data);
        }
        // Notify frontend of reconnection so it can refetch volumes/networks/compose
        crate::sse::publish_sse_event("docker-reconnected", &serde_json::json!({}));
        let _ = app.emit("docker-reconnected", serde_json::json!({}));

        let (detected_host, detected_profile) = match crate::path_util::detect_docker_host() {
            Some((h, p)) => (h, p),
            None => (String::new(), "default".to_string()),
        };

        // Stream Docker events until connection drops
        // Trailing-edge debounce: when events arrive in rapid bursts (e.g., docker stop
        // fires kill→stop→die within ~200ms), wait for the burst to settle before
        // refreshing. This ensures we always capture the FINAL state, not an
        // intermediate transition state.
        let mut stream = docker.events(Some(EventsOptions::default()));
        let debounce_ms: u64 = 500; // wait 500ms after last event before fetching
        let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(5));
        heartbeat.tick().await; // Consume initial immediate tick

        let mut connection_lost_reason: Option<String> = None;

        loop {
            // Wait for the next event or periodic 5s ping heartbeat
            let event = tokio::select! {
                _ = heartbeat.tick() => {
                    let ping_res = tokio::time::timeout(std::time::Duration::from_secs(2), docker.ping()).await;
                    let is_ok = matches!(&ping_res, Ok(Ok(_)));
                    if !is_ok {
                        let reason = match ping_res {
                            Err(_) => "docker.ping() timed out after 2s".to_string(),
                            Ok(Err(e)) => format!("docker.ping() failed: {}", e),
                            _ => "docker ping failed".to_string(),
                        };
                        eprintln!("[DockerWatcher] Heartbeat ping failed ({}) — dropping connection", reason);
                        connection_lost_reason = Some(reason);
                        break;
                    }
                    continue;
                }
                ev = stream.next() => ev,
            };

            match event {
                Some(Ok(ev)) => {
                    // Fork before debouncing. This watcher only needs "something
                    // changed", but the events themselves carry information the
                    // debounce is about to destroy — five restarts in ten seconds
                    // collapse into one refresh here, and a crash-loop rule reading
                    // only this path would never see the loop. See `docker_events`.
                    if let Some(e) = crate::docker_events::from_bollard(&ev) {
                        crate::docker_events::publish(e);
                    }

                    // Event received — now drain any further events within the debounce window
                    // (trailing-edge: keep resetting the timer while events keep coming)
                    loop {
                        match tokio::time::timeout(
                            std::time::Duration::from_millis(debounce_ms),
                            stream.next(),
                        )
                        .await
                        {
                            Ok(Some(Ok(ev))) => {
                                // Drained for this watcher's purposes, but still
                                // published: these are exactly the events a burst
                                // is made of, and they are the ones that matter to
                                // anything counting.
                                if let Some(e) = crate::docker_events::from_bollard(&ev) {
                                    crate::docker_events::publish(e);
                                }
                                // Another event within the window — keep draining
                                continue;
                            }
                            Ok(Some(Err(e))) => {
                                // Stream error during drain — break to outer error handling
                                connection_lost_reason = Some(format!("event stream error during drain: {}", e));
                                break;
                            }
                            Ok(None) => {
                                // Stream ended during drain
                                connection_lost_reason = Some("event stream ended during drain".to_string());
                                break;
                            }
                            Err(_) => {
                                // Timeout — debounce window elapsed with no new events.
                                // NOW fetch the final state.
                                break;
                            }
                        }
                    }
                    if connection_lost_reason.is_some() {
                        break;
                    }
                    // Fetch and emit the settled state to BOTH Tauri IPC and SSE
                    if let Ok(data) = update_cache(&docker, &state).await {
                        crate::sse::publish_sse_event("docker-state-updated", &data);
                        let _ = app.emit("docker-state-updated", data);
                    }
                }
                Some(Err(e)) => {
                    // Event stream error — break to reconnect logic
                    connection_lost_reason = Some(format!("event stream error: {}", e));
                    break;
                }
                None => {
                    // Stream ended
                    connection_lost_reason = Some("event stream ended".to_string());
                    break;
                }
            }
        }

        // Stream ended or ping failed — check if Docker is actually gone or just a transient stream error
        let is_transient = if connection_lost_reason.as_deref().is_some_and(|r| r.starts_with("docker.ping()")) {
            false
        } else {
            matches!(
                tokio::time::timeout(std::time::Duration::from_secs(2), docker.ping()).await,
                Ok(Ok(_))
            )
        };

        if is_transient {
            // Docker is still alive — transient stream error.
            // Don't clear state, just reconnect the event stream.
            eprintln!("[DockerWatcher] Event stream interrupted but Docker is alive — reconnecting stream");
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            continue;
        }

        // Docker is truly unreachable — clear stale data and notify frontend
        {
            let mut lock = state.write().await;
            lock.docker = None;
            lock.containers_cache = vec![];
            lock.images_cache = vec![];
        }
        let snap = clear_cell_disconnected(docker_snapshot());
        publish_snapshot_event(&snap);
        crate::path_util::invalidate_probe_cache();

        let (host, profile) = match crate::path_util::detect_docker_host() {
            Some((h, p)) => (h, p),
            None => (detected_host.clone(), detected_profile.clone()),
        };
        let reason = connection_lost_reason.unwrap_or_else(|| "Docker daemon connection lost".to_string());
        let lost_payload = serde_json::json!({
            "host": host,
            "profile": profile,
            "reason": reason,
        });
        let empty = serde_json::json!({ "containers": [], "images": [] });

        crate::sse::publish_sse_event("docker-connection-lost", &lost_payload);
        crate::sse::publish_sse_event("docker-state-updated", &empty);
        let _ = app.emit("docker-connection-lost", lost_payload);
        let _ = app.emit("docker-state-updated", empty);

        eprintln!("[DockerWatcher] Connection lost — will retry in 2s");
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

/// Map bollard ContainerSummary to our JSON format (public for reuse by command handlers)
pub fn map_containers(containers: &[bollard::models::ContainerSummary]) -> Vec<serde_json::Value> {
    let mut mapped = Vec::new();
    for c in containers {
        let names = c.names.clone().unwrap_or_default().join(", ").replace("/", "");
        let ports = match &c.ports {
            Some(ports) => ports
                .iter()
                .map(|p| {
                    let typ_str = p
                        .typ
                        .as_ref()
                        .map_or_else(
                            || "tcp".to_string(),
                            |t| format!("{:?}", t).to_lowercase().replace("\"", ""),
                        );
                    if let Some(ip) = &p.ip {
                        format!(
                            "{}:{}->{}/{}",
                            ip,
                            p.public_port.unwrap_or(0),
                            p.private_port,
                            typ_str
                        )
                    } else {
                        format!("{}/{}", p.private_port, typ_str)
                    }
                })
                .collect::<Vec<String>>()
                .join(", "),
            None => "".to_string(),
        };

        mapped.push(serde_json::json!({
            "Id": c.id.clone().unwrap_or_default(),
            "Names": names,
            "Image": c.image.clone().unwrap_or_default(),
            "Status": c.status.clone().unwrap_or_default(),
            "State": c.state.unwrap_or(bollard::models::ContainerSummaryStateEnum::EMPTY),
            "Ports": ports,
            "CreatedAt": c.created.unwrap_or(0).to_string(),
            "Size": c.size_rw.unwrap_or(0).to_string(),
            "Command": c.command.clone().unwrap_or_default(),
            // Compose grouping reads com.docker.compose.project from here.
            // Always an object, never null, so the frontend does not have to
            // special-case a container with no labels.
            "Labels": c.labels.clone().unwrap_or_default(),
        }));
    }
    mapped
}

/// Map bollard ImageSummary to our JSON format (public for reuse by command handlers)
pub fn map_images(images: &[bollard::models::ImageSummary]) -> Vec<serde_json::Value> {
    let mut mapped = Vec::new();
    for i in images {
        let tags = &i.repo_tags;
        let (repo, tag) = if !tags.is_empty() && tags[0] != "<none>:<none>" {
            let repo_tag = &tags[0];
            match repo_tag.rfind(':') {
                Some(colon_idx) if colon_idx > repo_tag.rfind('/').unwrap_or(0) => (
                    repo_tag[..colon_idx].to_string(),
                    repo_tag[colon_idx + 1..].to_string(),
                ),
                _ => (repo_tag.clone(), "latest".to_string()),
            }
        } else {
            ("<none>".to_string(), "<none>".to_string())
        };

        mapped.push(serde_json::json!({
            "Id": i.id.replace("sha256:", ""),
            "Repository": repo,
            "Tag": tag,
            "Size": i.size.to_string(),
            "CreatedAt": i.created.to_string(),
        }));
    }
    mapped
}

pub(crate) async fn update_cache(
    docker: &Docker,
    state: &Arc<RwLock<DockerState>>,
) -> Result<serde_json::Value, String> {
    let containers = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        docker.list_containers(Some(ListContainersOptions {
            all: true,
            ..Default::default()
        })),
    )
    .await
    {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => {
            eprintln!("[DockerWatcher] list_containers error: {}", e);
            return Err(format!("update_cache: list_containers error: {}", e));
        }
        Err(_) => {
            return Err("update_cache: list_containers timed out".to_string());
        }
    };

    let images_opt = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        docker.list_images(Some(ListImagesOptions {
            all: false,
            ..Default::default()
        })),
    )
    .await
    {
        Ok(Ok(i)) => Some(i),
        Ok(Err(e)) => {
            eprintln!("[DockerWatcher] list_images error (continuing with containers): {}", e);
            None
        }
        Err(_) => {
            eprintln!("[DockerWatcher] list_images timed out (continuing with containers)");
            None
        }
    };

    let mapped_containers = map_containers(&containers);
    let mapped_images_opt = images_opt.as_deref().map(map_images);

    let final_images = {
        let mut lock = state.write().await;
        lock.containers_cache = mapped_containers.clone();
        if let Some(ref mapped_images) = mapped_images_opt {
            lock.images_cache = mapped_images.clone();
            mapped_images.clone()
        } else {
            lock.images_cache.clone()
        }
    };

    if is_global_docker_state(state) {
        let updated_at_ms = snapshot_now_ms();
        let generation = next_snapshot_generation();
        docker_snapshot().rcu(|prev| {
            let (images, images_ready) = if let Some(ref fresh_images) = mapped_images_opt {
                (fresh_images.clone(), true)
            } else {
                (prev.images.clone(), prev.images_ready)
            };
            Arc::new(DockerSnapshot {
                containers: mapped_containers.clone(),
                images,
                updated_at_ms,
                generation,
                connected: true,
                containers_ready: true,
                images_ready,
            })
        });
        let snap = docker_snapshot().load();
        publish_snapshot_event(&snap);
    }

    Ok(serde_json::json!({
        "containers": mapped_containers,
        "images": final_images
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_state_initializes_empty_when_no_daemon() {
        let state = DockerState {
            docker: None,
            containers_cache: vec![],
            images_cache: vec![],
            suppressed: false,
            containerd_warned: false,
        };
        assert!(state.docker().is_err());
        assert!(state.containers_cache.is_empty());
        assert!(state.images_cache.is_empty());
    }

    #[test]
    fn map_containers_formats_ports_and_labels_consistently() {
        let summary: bollard::models::ContainerSummary = serde_json::from_value(serde_json::json!({
            "Id": "1234567890abcdef",
            "Names": ["/my-app"],
            "Image": "nginx:latest",
            "Status": "Up 2 hours",
            "State": "running",
            "Ports": [{
                "IP": "0.0.0.0",
                "PrivatePort": 80,
                "PublicPort": 8080,
                "Type": "tcp"
            }],
            "Created": 1700000000,
            "SizeRw": 1024,
            "Command": "nginx -g 'daemon off;'",
            "Labels": {
                "com.docker.compose.project": "demo"
            }
        })).expect("deserialize ContainerSummary");

        let mapped = map_containers(&[summary]);
        assert_eq!(mapped.len(), 1);
        assert_eq!(mapped[0]["Id"], "1234567890abcdef");
        assert_eq!(mapped[0]["Names"], "my-app");
        assert_eq!(mapped[0]["Ports"], "0.0.0.0:8080->80/tcp");
        assert_eq!(mapped[0]["Labels"]["com.docker.compose.project"], "demo");
    }

    #[test]
    fn map_images_strips_sha_prefix_and_handles_tags() {
        let img = bollard::models::ImageSummary {
            id: "sha256:abcdef1234567890".to_string(),
            repo_tags: vec!["alpine:3.18".to_string()],
            size: 5000000,
            created: 1700000000,
            ..Default::default()
        };

        let mapped = map_images(&[img]);
        assert_eq!(mapped.len(), 1);
        assert_eq!(mapped[0]["Id"], "abcdef1234567890");
        assert_eq!(mapped[0]["Repository"], "alpine");
        assert_eq!(mapped[0]["Tag"], "3.18");
    }

    #[test]
    fn map_images_preserves_registry_port_with_and_without_tag() {
        let tagged = bollard::models::ImageSummary {
            id: "sha256:111".to_string(),
            repo_tags: vec!["localhost:5000/org/app:v1.2".to_string()],
            size: 100,
            created: 1700000000,
            ..Default::default()
        };
        let untagged_registry = bollard::models::ImageSummary {
            id: "sha256:222".to_string(),
            repo_tags: vec!["localhost:5000/org/app".to_string()],
            size: 200,
            created: 1700000000,
            ..Default::default()
        };
        let untagged_plain = bollard::models::ImageSummary {
            id: "sha256:333".to_string(),
            repo_tags: vec!["org/app".to_string()],
            size: 300,
            created: 1700000000,
            ..Default::default()
        };
        let dangling = bollard::models::ImageSummary {
            id: "sha256:444".to_string(),
            repo_tags: vec!["<none>:<none>".to_string()],
            size: 400,
            created: 1700000000,
            ..Default::default()
        };

        let mapped = map_images(&[tagged, untagged_registry, untagged_plain, dangling]);
        assert_eq!(mapped[0]["Repository"], "localhost:5000/org/app");
        assert_eq!(mapped[0]["Tag"], "v1.2");

        assert_eq!(mapped[1]["Repository"], "localhost:5000/org/app");
        assert_eq!(mapped[1]["Tag"], "latest");

        assert_eq!(mapped[2]["Repository"], "org/app");
        assert_eq!(mapped[2]["Tag"], "latest");

        assert_eq!(mapped[3]["Repository"], "<none>");
        assert_eq!(mapped[3]["Tag"], "<none>");
    }

    #[test]
    fn normalize_docker_host_uri_handles_bare_and_schemed_paths() {
        assert_eq!(
            normalize_docker_host_uri("/Users/demo/.colima/default/docker.sock"),
            "unix:///Users/demo/.colima/default/docker.sock"
        );
        assert_eq!(
            normalize_docker_host_uri("unix:///var/run/docker.sock"),
            "unix:///var/run/docker.sock"
        );
        assert_eq!(
            normalize_docker_host_uri("tcp://127.0.0.1:2375"),
            "tcp://127.0.0.1:2375"
        );
    }

    #[test]
    fn connect_host_unpinned_accepts_existing_socket_path_with_5s_timeout() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let tmp = std::env::temp_dir().join(format!("colima-ui-bollard-test-{nanos}.sock"));
        std::fs::write(&tmp, b"").expect("create temp placeholder");
        let res = connect_host_unpinned(&tmp.to_string_lossy());
        let _ = std::fs::remove_file(&tmp);
        let docker = res.expect("connect_host_unpinned should succeed for existing path");
        assert_eq!(docker.timeout(), std::time::Duration::from_secs(5));
    }

    #[tokio::test]
    async fn update_cache_fails_with_err_when_disconnected() {
        if let Ok(docker) = Docker::connect_with_unix("/tmp/nonexistent_mock_socket.sock", 1, bollard::API_DEFAULT_VERSION) {
            let state = Arc::new(RwLock::new(DockerState {
                docker: Some(docker.clone()),
                containers_cache: vec![serde_json::json!({"Id": "prev"})],
                images_cache: vec![],
                suppressed: false,
                containerd_warned: false,
            }));
            let res = update_cache(&docker, &state).await;
            assert!(res.is_err(), "update_cache must return Err on failure rather than Ok with empty vectors");
            let lock = state.read().await;
            assert_eq!(lock.containers_cache.len(), 1, "Cache must not be clobbered on failure");
        }
    }

    #[test]
    fn waitfree_snapshot_store_filter_invalidate_and_disconnect() {
        let cell = arc_swap::ArcSwap::from_pointee(DockerSnapshot::empty());
        assert!(read_containers_from_cell(&cell, true).is_none());
        assert!(read_images_from_cell(&cell).is_none());

        let containers = vec![
            serde_json::json!({ "Id": "c1", "State": "running" }),
            serde_json::json!({ "Id": "c2", "State": "exited" }),
        ];
        let snap1 = store_containers_in_cell(&cell, containers);
        assert!(snap1.connected);
        assert!(snap1.generation > 0);
        // Only containers were warmed; images must still report None instead of fake [].
        assert_eq!(read_containers_from_cell(&cell, true).unwrap().len(), 2);
        let running = read_containers_from_cell(&cell, false).unwrap();
        assert_eq!(running.len(), 1);
        assert_eq!(running[0]["Id"], "c1");
        assert!(read_images_from_cell(&cell).is_none());

        let images = vec![serde_json::json!({ "Id": "img1", "Repository": "alpine" })];
        let snap2 = store_images_in_cell(&cell, images);
        assert!(snap2.generation > snap1.generation);
        assert_eq!(read_images_from_cell(&cell).unwrap().len(), 1);
        assert_eq!(read_containers_from_cell(&cell, true).unwrap().len(), 2);

        invalidate_cell(&cell);
        assert_eq!(cell.load().generation, 0);
        assert!(read_containers_from_cell(&cell, true).is_none());
        assert!(read_images_from_cell(&cell).is_none());

        // Re-warming only images after invalidation must not expose stale containers.
        let _ = store_images_in_cell(&cell, vec![serde_json::json!({ "Id": "img2" })]);
        assert_eq!(read_images_from_cell(&cell).unwrap()[0]["Id"], "img2");
        assert!(read_containers_from_cell(&cell, true).is_none());

        let cleared = clear_cell_disconnected(&cell);
        assert!(!cleared.connected);
        assert_eq!(cleared.generation, 0);
        assert!(read_images_from_cell(&cell).is_none());
        assert!(read_containers_from_cell(&cell, true).is_none());
    }
}
