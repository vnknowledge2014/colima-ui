//! Zero-config `*.colima.localhost` reverse proxy with `step_aside()` port-yield.
//!
//! Features:
//! - Deterministically maps running containers (and Docker Compose services) to
//!   `<container>.colima.localhost` and `<service>.<project>.colima.localhost`.
//! - Binds strictly to loopback (`127.0.0.1:<http_port>` and optional HTTPS on
//!   `127.0.0.1:<https_port>` via `tokio-rustls` + SNI leaf certs signed by our
//!   `NameConstraints`-protected local Root CA).
//! - `StepAsideState`: detects when any running container publishes the proxy's
//!   configured host bind port, cleanly yields (`stepped_aside = true`, dropping
//!   the listener so the container binds with zero conflict), and automatically
//!   reclaims the port once the conflicting container stops.
//! - Bidirectional `tokio::io::copy_bidirectional` forwarding supporting both
//!   HTTP/1.1 and upgraded WebSocket streams while preserving `Host` and adding
//!   `X-Forwarded-For` / `X-Forwarded-Proto`.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, Notify, RwLock, watch};
use tokio::task::JoinHandle;

use crate::commands::activity::{self, ActivityEntry, ActivityKind};
use crate::commands::local_tls::{self, CaStatus};
use crate::error::ColimaError;

/// Default unprivileged HTTP proxy port.
pub const DEFAULT_HTTP_PORT: u16 = 8080;
/// Default unprivileged HTTPS proxy port.
pub const DEFAULT_HTTPS_PORT: u16 = 8443;
/// Domain suffix managed by the local reverse proxy.
pub const LOCAL_DOMAIN_SUFFIX: &str = "colima.localhost";

const MAX_HEADER_BYTES: usize = 32 * 1024;
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const RECONCILE_INTERVAL: Duration = Duration::from_secs(5);

/// A published host port on a container endpoint.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublishedPort {
    pub host_ip: String,
    pub host_port: u16,
    pub container_port: u16,
    pub protocol: String,
}

/// Normalized container metadata used to derive deterministic `.colima.localhost` routes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContainerEndpoint {
    pub container_id: String,
    pub container_name: String,
    pub running: bool,
    pub compose_project: Option<String>,
    pub compose_service: Option<String>,
    pub published_ports: Vec<PublishedPort>,
}

/// One resolved `.colima.localhost` proxy route.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DomainRoute {
    pub hostname: String,
    pub container_id: String,
    pub container_name: String,
    pub compose_project: Option<String>,
    pub compose_service: Option<String>,
    pub upstream_addr: String,
    pub upstream_port: u16,
    pub http_url: String,
    pub https_url: Option<String>,
    pub active: bool,
}

/// Outcome of reconciling `StepAsideState` with running container port bindings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepAsideAction {
    None,
    Yield { port: u16, container: String },
    Reclaim,
}

/// State machine tracking proxy ports, conflict yield (`step_aside`), and reclaim.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StepAsideState {
    pub http_port: u16,
    pub https_port: u16,
    pub tls_enabled: bool,
    pub desired_running: bool,
    pub actively_listening: bool,
    pub stepped_aside: bool,
    pub conflict_port: Option<u16>,
    pub conflict_container: Option<String>,
    pub conflict_reason: Option<String>,
    pub last_error: Option<String>,
}

impl Default for StepAsideState {
    fn default() -> Self {
        Self {
            http_port: DEFAULT_HTTP_PORT,
            https_port: DEFAULT_HTTPS_PORT,
            tls_enabled: false,
            desired_running: false,
            actively_listening: false,
            stepped_aside: false,
            conflict_port: None,
            conflict_container: None,
            conflict_reason: None,
            last_error: None,
        }
    }
}

impl StepAsideState {
    /// Reconcile proxy state against live `containers`, deciding whether the proxy
    /// must yield (`StepAsideAction::Yield`) or reclaim (`StepAsideAction::Reclaim`).
    pub fn reconcile_with_containers(&mut self, containers: &[ContainerEndpoint]) -> StepAsideAction {
        if !self.desired_running {
            self.stepped_aside = false;
            self.conflict_port = None;
            self.conflict_container = None;
            self.conflict_reason = None;
            return StepAsideAction::None;
        }

        let https = if self.tls_enabled {
            Some(self.https_port)
        } else {
            None
        };

        if let Some((port, container)) = detect_port_conflicts(containers, self.http_port, https) {
            let reason = format!(
                "Port {port} is claimed by running container '{container}'; proxy stepped aside cleanly."
            );
            let changed = !self.stepped_aside
                || self.conflict_port != Some(port)
                || self.conflict_container.as_deref() != Some(container.as_str());
            self.stepped_aside = true;
            self.actively_listening = false;
            self.conflict_port = Some(port);
            self.conflict_container = Some(container.clone());
            self.conflict_reason = Some(reason);
            if changed {
                return StepAsideAction::Yield { port, container };
            }
            return StepAsideAction::None;
        }

        if self.stepped_aside {
            self.stepped_aside = false;
            self.conflict_port = None;
            self.conflict_container = None;
            self.conflict_reason = None;
            return StepAsideAction::Reclaim;
        }

        StepAsideAction::None
    }
}

/// Public snapshot of the local domains proxy and CA status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalDomainsStatus {
    pub running: bool,
    pub tls_enabled: bool,
    pub http_port: u16,
    pub https_port: u16,
    pub stepped_aside: bool,
    pub conflict_port: Option<u16>,
    pub conflict_container: Option<String>,
    pub conflict_reason: Option<String>,
    pub route_count: usize,
    pub last_error: Option<String>,
    pub ca_status: CaStatus,
}

/// Sanitize an arbitrary container, service, or project name into a valid RFC 1123
/// lowercase DNS label (`[a-z0-9-]`, max 63 characters, no leading/trailing `-`).
pub fn sanitize_dns_label(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('/');
    let mut out = String::with_capacity(trimmed.len().min(63));
    let mut last_dash = false;

    for ch in trimmed.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 63 {
            break;
        }
    }

    while out.ends_with('-') {
        out.pop();
    }

    if out.is_empty() {
        "container".to_string()
    } else {
        out
    }
}

/// Detect whether any running container publishes a TCP port colliding with the
/// proxy's configured HTTP or HTTPS bind port.
pub fn detect_port_conflicts(
    containers: &[ContainerEndpoint],
    http_port: u16,
    https_port: Option<u16>,
) -> Option<(u16, String)> {
    let mut sorted: Vec<&ContainerEndpoint> = containers.iter().filter(|c| c.running).collect();
    sorted.sort_by(|a, b| {
        a.container_name
            .cmp(&b.container_name)
            .then_with(|| a.container_id.cmp(&b.container_id))
    });

    for container in sorted {
        for p in &container.published_ports {
            if !p.protocol.eq_ignore_ascii_case("tcp") {
                continue;
            }
            if p.host_port == 0 {
                continue;
            }
            if p.host_port == http_port || https_port == Some(p.host_port) {
                let name = if container.container_name.trim().is_empty() {
                    container.container_id.clone()
                } else {
                    container.container_name.clone()
                };
                return Some((p.host_port, name));
            }
        }
    }
    None
}

/// Deterministically build `.colima.localhost` routes from `containers`.
///
/// Generates `<sanitized-container>.colima.localhost` for every container with a
/// published TCP port, plus `<service>.<project>.colima.localhost` when Docker
/// Compose labels are present.
pub fn build_routes_from_containers(
    containers: &[ContainerEndpoint],
    http_port: u16,
    https_port: u16,
    tls_enabled: bool,
) -> Vec<DomainRoute> {
    let mut ordered: Vec<&ContainerEndpoint> = containers.iter().collect();
    ordered.sort_by(|a, b| {
        b.running
            .cmp(&a.running)
            .then_with(|| a.container_name.cmp(&b.container_name))
            .then_with(|| a.container_id.cmp(&b.container_id))
    });

    let mut by_host: BTreeMap<String, DomainRoute> = BTreeMap::new();

    for container in ordered {
        let Some(upstream_port) = select_primary_upstream_port(&container.published_ports) else {
            continue;
        };

        let container_label = sanitize_dns_label(&container.container_name);
        let primary_host = format!("{container_label}.{LOCAL_DOMAIN_SUFFIX}");
        let mut hostnames = vec![primary_host.clone()];

        if let (Some(project), Some(service)) = (
            container.compose_project.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            container.compose_service.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        ) {
            let compose_host = format!(
                "{}.{}.{}",
                sanitize_dns_label(service),
                sanitize_dns_label(project),
                LOCAL_DOMAIN_SUFFIX
            );
            if compose_host != primary_host {
                hostnames.push(compose_host);
            }
        }

        let upstream_addr = format!("127.0.0.1:{upstream_port}");
        let display_name = if container.container_name.trim().is_empty() {
            container.container_id.clone()
        } else {
            container.container_name.trim_start_matches('/').to_string()
        };

        for hostname in hostnames {
            let http_url = format_http_url(&hostname, http_port);
            let https_url = if tls_enabled {
                Some(format_https_url(&hostname, https_port))
            } else {
                None
            };
            by_host.entry(hostname.clone()).or_insert_with(|| DomainRoute {
                hostname,
                container_id: container.container_id.clone(),
                container_name: display_name.clone(),
                compose_project: container.compose_project.clone(),
                compose_service: container.compose_service.clone(),
                upstream_addr: upstream_addr.clone(),
                upstream_port,
                http_url,
                https_url,
                active: container.running,
            });
        }
    }

    by_host.into_values().collect()
}

fn format_http_url(hostname: &str, http_port: u16) -> String {
    if http_port == 80 {
        format!("http://{hostname}")
    } else {
        format!("http://{hostname}:{http_port}")
    }
}

fn format_https_url(hostname: &str, https_port: u16) -> String {
    if https_port == 443 {
        format!("https://{hostname}")
    } else {
        format!("https://{hostname}:{https_port}")
    }
}

fn select_primary_upstream_port(ports: &[PublishedPort]) -> Option<u16> {
    const PREFERRED_CONTAINER_PORTS: &[u16] = &[80, 8080, 3000, 5173, 8000, 4000, 5000, 9000, 443, 8443];

    let mut tcp_ports: Vec<&PublishedPort> = ports
        .iter()
        .filter(|p| p.protocol.eq_ignore_ascii_case("tcp") && p.host_port > 0)
        .collect();

    if tcp_ports.is_empty() {
        return None;
    }

    tcp_ports.sort_by_key(|p| {
        let rank = PREFERRED_CONTAINER_PORTS
            .iter()
            .position(|&pref| pref == p.container_port)
            .unwrap_or(PREFERRED_CONTAINER_PORTS.len());
        (rank, p.host_port)
    });

    Some(tcp_ports[0].host_port)
}

/// Parse Docker `Ports` display strings (e.g. `"0.0.0.0:8080->80/tcp, [::]:8080->80/tcp, 443/tcp"`)
/// into structured `PublishedPort` entries.
pub fn parse_docker_ports_str(ports_str: &str) -> Vec<PublishedPort> {
    let mut out = Vec::new();
    for part in ports_str.split(',') {
        let token = part.trim();
        let Some((left, right)) = token.split_once("->") else {
            continue;
        };
        let Some((cport_s, proto)) = right.split_once('/') else {
            continue;
        };
        let Ok(container_port) = cport_s.trim().parse::<u16>() else {
            continue;
        };
        let Some((host_ip, hport_s)) = left.rsplit_once(':') else {
            continue;
        };
        let Ok(host_port) = hport_s.trim().parse::<u16>() else {
            continue;
        };
        out.push(PublishedPort {
            host_ip: host_ip.trim().to_string(),
            host_port,
            container_port,
            protocol: proto.trim().to_ascii_lowercase(),
        });
    }
    out
}

/// Convert serialized container JSON records (from `docker_state` or `containers::list_containers_cli`)
/// into `ContainerEndpoint` values.
pub fn endpoints_from_container_values(values: &[serde_json::Value]) -> Vec<ContainerEndpoint> {
    values
        .iter()
        .map(|v| {
            let id = v
                .get("Id")
                .or_else(|| v.get("ID"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let raw_names = v
                .get("Names")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let first_name = raw_names
                .split(',')
                .next()
                .unwrap_or("")
                .trim()
                .trim_start_matches('/')
                .to_string();
            let state_str = v
                .get("State")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let running = state_str.eq_ignore_ascii_case("running");
            let ports_str = v.get("Ports").and_then(|x| x.as_str()).unwrap_or("");
            let labels = v.get("Labels").and_then(|x| x.as_object());
            let compose_project = labels
                .and_then(|m| m.get("com.docker.compose.project"))
                .and_then(|x| x.as_str())
                .map(str::to_string);
            let compose_service = labels
                .and_then(|m| m.get("com.docker.compose.service"))
                .and_then(|x| x.as_str())
                .map(str::to_string);

            ContainerEndpoint {
                container_id: id,
                container_name: first_name,
                running,
                compose_project,
                compose_service,
                published_ports: parse_docker_ports_str(ports_str),
            }
        })
        .collect()
}

async fn fetch_live_container_endpoints() -> Vec<ContainerEndpoint> {
    if let Some(docker) = crate::docker_state::connect_bollard().await {
        let opts = bollard::query_parameters::ListContainersOptions {
            all: false,
            ..Default::default()
        };
        if let Ok(Ok(list)) =
            tokio::time::timeout(Duration::from_secs(3), docker.list_containers(Some(opts))).await
        {
            let values = crate::docker_state::map_containers(&list);
            return endpoints_from_container_values(&values);
        }
    }
    match crate::commands::containers::list_containers_cli(false).await {
        Ok(values) => endpoints_from_container_values(&values),
        Err(_) => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Async Reverse Proxy Runtime (127.0.0.1 HTTP + optional HTTPS via tokio-rustls)
// ---------------------------------------------------------------------------

struct RunningListeners {
    shutdown_tx: watch::Sender<bool>,
    handles: Vec<JoinHandle<()>>,
}

struct ProxyManager {
    state: Mutex<StepAsideState>,
    routes: Arc<RwLock<HashMap<String, DomainRoute>>>,
    ordered_routes: Arc<RwLock<Vec<DomainRoute>>>,
    listeners: Mutex<Option<RunningListeners>>,
    supervisor: Mutex<Option<JoinHandle<()>>>,
    state_notify: Arc<Notify>,
}

static PROXY_MANAGER: LazyLock<Arc<ProxyManager>> = LazyLock::new(|| {
    Arc::new(ProxyManager {
        state: Mutex::new(StepAsideState::default()),
        routes: Arc::new(RwLock::new(HashMap::new())),
        ordered_routes: Arc::new(RwLock::new(Vec::new())),
        listeners: Mutex::new(None),
        supervisor: Mutex::new(None),
        state_notify: Arc::new(Notify::new()),
    })
});

impl ProxyManager {
    async fn replace_routes(&self, new_routes: Vec<DomainRoute>) {
        let mut map = HashMap::with_capacity(new_routes.len());
        for route in &new_routes {
            map.insert(route.hostname.clone(), route.clone());
        }
        *self.routes.write().await = map;
        *self.ordered_routes.write().await = new_routes;
    }

    async fn drop_listeners(&self) {
        let running = self.listeners.lock().await.take();
        if let Some(rl) = running {
            let _ = rl.shutdown_tx.send(true);
            for h in rl.handles {
                let _ = h.await;
            }
        }
        let mut st = self.state.lock().await;
        st.actively_listening = false;
        self.state_notify.notify_waiters();
    }

    async fn bind_listeners(&self, http_port: u16, https_port: u16, tls_enabled: bool) -> Result<(), String> {
        self.drop_listeners().await;

        let http_addr: SocketAddr = ([127, 0, 0, 1], http_port).into();
        let http_listener = TcpListener::bind(http_addr)
            .await
            .map_err(|e| format!("Failed to bind HTTP proxy on {http_addr}: {e}"))?;

        let tls_pair = if tls_enabled {
            let ca = local_tls::init_or_load_ca()?;
            let acceptor = local_tls::build_tls_acceptor(ca)?;
            let https_addr: SocketAddr = ([127, 0, 0, 1], https_port).into();
            let https_listener = TcpListener::bind(https_addr)
                .await
                .map_err(|e| format!("Failed to bind HTTPS proxy on {https_addr}: {e}"))?;
            Some((https_listener, acceptor))
        } else {
            None
        };

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut handles = Vec::new();

        handles.push(spawn_http_accept_loop(
            http_listener,
            self.routes.clone(),
            shutdown_rx.clone(),
        ));

        if let Some((https_listener, acceptor)) = tls_pair {
            handles.push(spawn_https_accept_loop(
                https_listener,
                acceptor,
                self.routes.clone(),
                shutdown_rx,
            ));
        }

        *self.listeners.lock().await = Some(RunningListeners {
            shutdown_tx,
            handles,
        });

        let mut st = self.state.lock().await;
        st.actively_listening = true;
        st.last_error = None;
        self.state_notify.notify_waiters();
        Ok(())
    }

    async fn reconcile_now(&self, containers: &[ContainerEndpoint]) {
        let (http_port, https_port, tls_enabled, action, should_listen) = {
            let mut st = self.state.lock().await;
            let http_port = st.http_port;
            let https_port = st.https_port;
            let tls_enabled = st.tls_enabled;
            let action = st.reconcile_with_containers(containers);
            let should_listen = st.desired_running && !st.stepped_aside && !st.actively_listening;
            (http_port, https_port, tls_enabled, action, should_listen)
        };

        let built = build_routes_from_containers(containers, http_port, https_port, tls_enabled);
        self.replace_routes(built).await;

        match action {
            StepAsideAction::Yield { .. } => {
                self.drop_listeners().await;
            }
            StepAsideAction::Reclaim => {
                if let Err(err) = self.bind_listeners(http_port, https_port, tls_enabled).await {
                    let mut st = self.state.lock().await;
                    st.last_error = Some(err);
                    st.actively_listening = false;
                }
            }
            StepAsideAction::None if should_listen => {
                if let Err(err) = self.bind_listeners(http_port, https_port, tls_enabled).await {
                    let mut st = self.state.lock().await;
                    st.last_error = Some(err);
                    st.actively_listening = false;
                }
            }
            StepAsideAction::None => {}
        }
    }

    async fn start(
        self: &Arc<Self>,
        http_port: u16,
        https_port: u16,
        tls_enabled: bool,
    ) -> Result<LocalDomainsStatus, String> {
        if http_port == 0 {
            return Err("HTTP proxy port must be >= 1".to_string());
        }
        if tls_enabled && (https_port == 0 || https_port == http_port) {
            return Err("HTTPS proxy port must be >= 1 and differ from HTTP port".to_string());
        }

        let endpoints = fetch_live_container_endpoints().await;
        {
            let mut st = self.state.lock().await;
            st.http_port = http_port;
            st.https_port = https_port;
            st.tls_enabled = tls_enabled;
            st.desired_running = true;
            st.last_error = None;
        }

        self.reconcile_now(&endpoints).await;

        // Ensure background supervisor loop is active while desired_running == true.
        let mut sup_guard = self.supervisor.lock().await;
        if sup_guard.as_ref().is_none_or(JoinHandle::is_finished) {
            let mgr = Arc::clone(self);
            *sup_guard = Some(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(RECONCILE_INTERVAL).await;
                    let still_running = mgr.state.lock().await.desired_running;
                    if !still_running {
                        break;
                    }
                    let live = fetch_live_container_endpoints().await;
                    mgr.reconcile_now(&live).await;
                }
            }));
        }
        drop(sup_guard);

        let st = self.state.lock().await.clone();
        if let Some(err) = st.last_error.filter(|_| !st.stepped_aside) {
            return Err(err);
        }
        Ok(self.status_snapshot().await)
    }

    async fn stop(&self) -> LocalDomainsStatus {
        {
            let mut st = self.state.lock().await;
            st.desired_running = false;
            st.stepped_aside = false;
            st.conflict_port = None;
            st.conflict_container = None;
            st.conflict_reason = None;
            st.last_error = None;
        }
        if let Some(sup) = self.supervisor.lock().await.take() {
            sup.abort();
        }
        self.drop_listeners().await;
        self.status_snapshot().await
    }

    async fn status_snapshot(&self) -> LocalDomainsStatus {
        let st = self.state.lock().await.clone();
        let route_count = self.ordered_routes.read().await.len();
        LocalDomainsStatus {
            running: st.actively_listening,
            tls_enabled: st.tls_enabled,
            http_port: st.http_port,
            https_port: st.https_port,
            stepped_aside: st.stepped_aside,
            conflict_port: st.conflict_port,
            conflict_container: st.conflict_container,
            conflict_reason: st.conflict_reason,
            route_count,
            last_error: st.last_error,
            ca_status: local_tls::get_ca_status(),
        }
    }
}

/// Handle returned by [`spawn_http_proxy_server`] for test/embedded control.
pub struct ProxyStopHandle {
    shutdown_tx: watch::Sender<bool>,
    handle: JoinHandle<()>,
}

impl ProxyStopHandle {
    pub async fn stop(self) {
        let _ = self.shutdown_tx.send(true);
        let _ = self.handle.await;
    }
}

/// Bind an HTTP/1.1 + WebSocket reverse proxy listener on `bind_addr` (must be loopback).
pub async fn spawn_http_proxy_server(
    bind_addr: SocketAddr,
    routes: Arc<RwLock<HashMap<String, DomainRoute>>>,
) -> Result<(SocketAddr, ProxyStopHandle), String> {
    if !bind_addr.ip().is_loopback() {
        return Err("Proxy listener must bind strictly to loopback".to_string());
    }
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|e| format!("Bind failed on {bind_addr}: {e}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("Failed to inspect local addr: {e}"))?;
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let handle = spawn_http_accept_loop(listener, routes, shutdown_rx);
    Ok((local_addr, ProxyStopHandle { shutdown_tx, handle }))
}

/// Bind an HTTPS (SNI) reverse proxy listener on `bind_addr` (must be loopback).
#[cfg(test)]
async fn spawn_https_proxy_server(
    bind_addr: SocketAddr,
    acceptor: tokio_rustls::TlsAcceptor,
    routes: Arc<RwLock<HashMap<String, DomainRoute>>>,
) -> Result<(SocketAddr, ProxyStopHandle), String> {
    if !bind_addr.ip().is_loopback() {
        return Err("Proxy listener must bind strictly to loopback".to_string());
    }
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|e| format!("Bind failed on {bind_addr}: {e}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("Failed to inspect local addr: {e}"))?;
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let handle = spawn_https_accept_loop(listener, acceptor, routes, shutdown_rx);
    Ok((local_addr, ProxyStopHandle { shutdown_tx, handle }))
}

fn spawn_http_accept_loop(
    listener: TcpListener,
    routes: Arc<RwLock<HashMap<String, DomainRoute>>>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let routes_ref = routes.clone();
                            tokio::spawn(async move {
                                let _ = handle_proxy_connection(stream, "http", None, routes_ref).await;
                            });
                        }
                        Err(_) => {
                            tokio::time::sleep(Duration::from_millis(25)).await;
                        }
                    }
                }
            }
        }
    })
}

fn spawn_https_accept_loop(
    listener: TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
    routes: Arc<RwLock<HashMap<String, DomainRoute>>>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    match accepted {
                        Ok((tcp_stream, _)) => {
                            let tls = acceptor.clone();
                            let routes_ref = routes.clone();
                            tokio::spawn(async move {
                                if let Ok(tls_stream) = tls.accept(tcp_stream).await {
                                    let sni = tls_stream
                                        .get_ref()
                                        .1
                                        .server_name()
                                        .map(str::to_string);
                                    let _ = handle_proxy_connection(
                                        tls_stream,
                                        "https",
                                        sni,
                                        routes_ref,
                                    )
                                    .await;
                                }
                            });
                        }
                        Err(_) => {
                            tokio::time::sleep(Duration::from_millis(25)).await;
                        }
                    }
                }
            }
        }
    })
}

async fn handle_proxy_connection<S>(
    mut client: S,
    proto: &str,
    sni_fallback: Option<String>,
    routes: Arc<RwLock<HashMap<String, DomainRoute>>>,
) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];

    let header_end = loop {
        if let Some(pos) = find_double_crlf(&buf) {
            break pos;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            write_http_error(
                &mut client,
                431,
                "Request Header Fields Too Large",
                "HTTP request headers exceeded 32 KiB limit.",
                &[],
            )
            .await?;
            return Ok(());
        }
        let n = match tokio::time::timeout(HEADER_READ_TIMEOUT, client.read(&mut chunk)).await {
            Ok(Ok(0)) => return Ok(()),
            Ok(Ok(n)) => n,
            Ok(Err(e)) => return Err(e),
            Err(_) => return Ok(()),
        };
        buf.extend_from_slice(&chunk[..n]);
    };

    let head_bytes = &buf[..header_end];
    let tail_bytes = &buf[header_end + 4..];

    let head_str = String::from_utf8_lossy(head_bytes);
    let host_from_header = extract_host_header(&head_str);
    let lookup_host = host_from_header
        .as_deref()
        .or(sni_fallback.as_deref())
        .map(normalize_host_header)
        .filter(|h| !h.is_empty());

    let (route_opt, active_routes) = {
        let guard = routes.read().await;
        let found = lookup_host
            .as_ref()
            .and_then(|h| guard.get(h))
            .filter(|r| r.active)
            .cloned();
        let active: Vec<DomainRoute> = guard.values().filter(|r| r.active).cloned().collect();
        (found, active)
    };

    let Some(route) = route_opt else {
        let missing = lookup_host.unwrap_or_else(|| "<missing Host header>".to_string());
        write_http_error(
            &mut client,
            404,
            "Not Found",
            &format!("No active container route registered for '{missing}'."),
            &active_routes,
        )
        .await?;
        return Ok(());
    };

    let upstream_addr: SocketAddr = ([127, 0, 0, 1], route.upstream_port).into();
    let mut upstream = match tokio::time::timeout(
        UPSTREAM_CONNECT_TIMEOUT,
        TcpStream::connect(upstream_addr),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        Ok(Err(e)) => {
            write_http_error(
                &mut client,
                502,
                "Bad Gateway",
                &format!(
                    "Upstream container '{}' at {} failed to respond: {e}",
                    route.container_name, route.upstream_addr
                ),
                &active_routes,
            )
            .await?;
            return Ok(());
        }
        Err(_) => {
            write_http_error(
                &mut client,
                504,
                "Gateway Timeout",
                &format!(
                    "Timed out connecting to upstream '{}' at {}.",
                    route.container_name, route.upstream_addr
                ),
                &active_routes,
            )
            .await?;
            return Ok(());
        }
    };

    let rewritten_head = inject_forwarded_headers(&head_str, proto);
    upstream.write_all(rewritten_head.as_bytes()).await?;
    if !tail_bytes.is_empty() {
        upstream.write_all(tail_bytes).await?;
    }
    upstream.flush().await?;

    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

fn find_double_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn extract_host_header(head: &str) -> Option<String> {
    for line in head.split("\r\n").skip(1) {
        let Some((name, val)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("host") {
            return Some(val.trim().to_string());
        }
    }
    None
}

fn normalize_host_header(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_port = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split(']').next().unwrap_or(trimmed)
    } else if let Some((host, _port)) = trimmed.rsplit_once(':') {
        host
    } else {
        trimmed
    };
    without_port.trim_end_matches('.').to_ascii_lowercase()
}

fn inject_forwarded_headers(head: &str, proto: &str) -> String {
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut out = String::with_capacity(head.len() + 96);
    out.push_str(request_line);
    out.push_str("\r\n");

    let mut has_xff = false;
    let mut has_xfp = false;

    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((name, val)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("x-forwarded-for") {
                has_xff = true;
                out.push_str("X-Forwarded-For: ");
                out.push_str(val.trim());
                out.push_str(", 127.0.0.1\r\n");
                continue;
            }
            if name.trim().eq_ignore_ascii_case("x-forwarded-proto") {
                has_xfp = true;
            }
        }
        out.push_str(line);
        out.push_str("\r\n");
    }

    if !has_xff {
        out.push_str("X-Forwarded-For: 127.0.0.1\r\n");
    }
    if !has_xfp {
        out.push_str("X-Forwarded-Proto: ");
        out.push_str(proto);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

async fn write_http_error<S>(
    stream: &mut S,
    status_code: u16,
    reason: &str,
    message: &str,
    active_routes: &[DomainRoute],
) -> std::io::Result<()>
where
    S: AsyncWrite + Unpin,
{
    let routes_html = if active_routes.is_empty() {
        "<li><em>No active *.colima.localhost routes registered.</em></li>".to_string()
    } else {
        active_routes
            .iter()
            .map(|r| {
                format!(
                    "<li><a href=\"{url}\">{host}</a> &rarr; <code>{upstream}</code> ({name})</li>",
                    url = escape_html(&r.http_url),
                    host = escape_html(&r.hostname),
                    upstream = escape_html(&r.upstream_addr),
                    name = escape_html(&r.container_name),
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    let body = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{code} {reason}</title>\
        <style>body{{font-family:system-ui,sans-serif;background:#0a0e17;color:#e6edf3;padding:32px;max-width:720px;margin:auto;}}\
        h1{{font-size:1.25rem;margin:0 0 8px;}}p{{color:#8d99ae;}}ul{{padding-left:18px;}}\
        a{{color:#60a5fa;text-decoration:none;}}code{{color:#34d399;}}</style></head>\
        <body><h1>{code} {reason}</h1><p>{msg}</p>\
        <h2>Active *.colima.localhost routes</h2><ul>{routes}</ul></body></html>",
        code = status_code,
        reason = escape_html(reason),
        msg = escape_html(message),
        routes = routes_html,
    );

    let response = format!(
        "HTTP/1.1 {status_code} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Tauri Commands (also reused by HTTP routes, CLI engine, and MCP server)
// ---------------------------------------------------------------------------

/// Return current local reverse proxy status, `step_aside` conflict info, and CA status.
#[tauri::command]
pub async fn get_local_domains_status() -> Result<LocalDomainsStatus, ColimaError> {
    Ok(PROXY_MANAGER.status_snapshot().await)
}

/// List current `.colima.localhost` container routes (auto-refreshing from Docker).
#[tauri::command]
pub async fn list_local_domains() -> Result<Vec<DomainRoute>, ColimaError> {
    refresh_local_domains().await
}

/// Start (or reconfigure) the local `*.colima.localhost` reverse proxy on loopback.
#[tauri::command]
pub async fn start_local_domains_proxy(
    http_port: Option<u16>,
    https_port: Option<u16>,
    tls_enabled: Option<bool>,
) -> Result<LocalDomainsStatus, ColimaError> {
    let hp = http_port.unwrap_or(DEFAULT_HTTP_PORT);
    let hsp = https_port.unwrap_or(DEFAULT_HTTPS_PORT);
    let tls = tls_enabled.unwrap_or_else(|| local_tls::get_ca_status().initialized);

    let res = PROXY_MANAGER.start(hp, hsp, tls).await;
    activity::record(
        ActivityEntry::new(
            ActivityKind::Lifecycle,
            "start",
            "local_domains_proxy",
            LOCAL_DOMAIN_SUFFIX,
        )
        .named("Local Domains Proxy")
        .detail(format!(
            "Start *.colima.localhost proxy on 127.0.0.1:{hp} (tls={tls}, https_port={hsp})"
        ))
        .outcome_of(&res),
    );
    res.map_err(ColimaError::from)
}

/// Stop the local `*.colima.localhost` reverse proxy cleanly and release bound ports.
#[tauri::command]
pub async fn stop_local_domains_proxy() -> Result<LocalDomainsStatus, ColimaError> {
    let status = PROXY_MANAGER.stop().await;
    activity::record(
        ActivityEntry::new(
            ActivityKind::Lifecycle,
            "stop",
            "local_domains_proxy",
            LOCAL_DOMAIN_SUFFIX,
        )
        .named("Local Domains Proxy")
        .detail("Stopped *.colima.localhost reverse proxy"),
    );
    Ok(status)
}

/// Refresh the live `.colima.localhost` routing table and run `step_aside()` conflict checks.
#[tauri::command]
pub async fn refresh_local_domains() -> Result<Vec<DomainRoute>, ColimaError> {
    let endpoints = fetch_live_container_endpoints().await;
    PROXY_MANAGER.reconcile_now(&endpoints).await;
    Ok(PROXY_MANAGER.ordered_routes.read().await.clone())
}

/// Inspect the local constrained Root CA status without modifying disk or OS trust.
#[tauri::command]
pub async fn get_local_ca_status() -> Result<CaStatus, ColimaError> {
    crate::helpers::run_blocking(|| Ok(local_tls::get_ca_status()))
        .await
        .map_err(ColimaError::from)
}

/// Initialize (or load) the local `NameConstraints`-restricted Root CA (`0600` key).
#[tauri::command]
pub async fn init_local_ca() -> Result<CaStatus, ColimaError> {
    crate::helpers::run_blocking(|| {
        let res = local_tls::init_or_load_ca();
        activity::record(
            ActivityEntry::new(
                ActivityKind::Config,
                "init_ca",
                "local_ca",
                local_tls::CA_COMMON_NAME,
            )
            .named(local_tls::CA_COMMON_NAME)
            .detail("Initialize constrained local Root CA (.colima.localhost only)")
            .outcome_of(&res),
        );
        res.map(|_| local_tls::get_ca_status())
    })
    .await
    .map_err(ColimaError::from)
}

/// Explicitly trust the local constrained Root CA in the OS user trust store.
#[tauri::command]
pub async fn install_local_ca() -> Result<CaStatus, ColimaError> {
    crate::helpers::run_blocking(local_tls::install_local_ca)
        .await
        .map_err(ColimaError::from)
}

/// Remove the local constrained Root CA from the OS trust store and local storage.
#[tauri::command]
pub async fn uninstall_local_ca() -> Result<CaStatus, ColimaError> {
    crate::helpers::run_blocking(local_tls::uninstall_local_ca)
        .await
        .map_err(ColimaError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, BufReader};

    fn sample_endpoint(
        id: &str,
        name: &str,
        running: bool,
        host_port: u16,
        container_port: u16,
        compose: Option<(&str, &str)>,
    ) -> ContainerEndpoint {
        ContainerEndpoint {
            container_id: id.to_string(),
            container_name: name.to_string(),
            running,
            compose_project: compose.map(|(p, _)| p.to_string()),
            compose_service: compose.map(|(_, s)| s.to_string()),
            published_ports: vec![PublishedPort {
                host_ip: "0.0.0.0".to_string(),
                host_port,
                container_port,
                protocol: "tcp".to_string(),
            }],
        }
    }

    #[test]
    fn sanitize_dns_label_enforces_rfc1123() {
        assert_eq!(sanitize_dns_label("/My_App.01"), "my-app-01");
        assert_eq!(sanitize_dns_label("--hello__world--"), "hello-world");
        assert_eq!(sanitize_dns_label("___"), "container");
        assert_eq!(sanitize_dns_label(""), "container");
        let long = "a".repeat(80);
        assert_eq!(sanitize_dns_label(&long).len(), 63);
        let trailing_dash_after_trunc = format!("{}--b", "a".repeat(62));
        let sanitized = sanitize_dns_label(&trailing_dash_after_trunc);
        assert!(sanitized.len() <= 63);
        assert!(!sanitized.ends_with('-'));
    }

    #[test]
    fn build_routes_generates_container_and_compose_hostnames() {
        let containers = vec![
            sample_endpoint("c1", "/web_frontend", true, 3000, 3000, None),
            sample_endpoint("c2", "myproj-api-1", true, 4000, 8080, Some(("My_Proj", "API_v2"))),
            sample_endpoint("c3", "stopped-db", false, 5432, 5432, None),
        ];

        let routes = build_routes_from_containers(&containers, 8080, 8443, true);
        let hosts: Vec<&str> = routes.iter().map(|r| r.hostname.as_str()).collect();
        assert!(hosts.contains(&"web-frontend.colima.localhost"));
        assert!(hosts.contains(&"myproj-api-1.colima.localhost"));
        assert!(hosts.contains(&"api-v2.my-proj.colima.localhost"));

        let web = routes
            .iter()
            .find(|r| r.hostname == "web-frontend.colima.localhost")
            .unwrap();
        assert_eq!(web.upstream_addr, "127.0.0.1:3000");
        assert_eq!(web.http_url, "http://web-frontend.colima.localhost:8080");
        assert_eq!(
            web.https_url.as_deref(),
            Some("https://web-frontend.colima.localhost:8443")
        );
        assert!(web.active);

        let stopped = routes
            .iter()
            .find(|r| r.hostname == "stopped-db.colima.localhost")
            .unwrap();
        assert!(!stopped.active);
    }

    #[test]
    fn build_routes_omits_default_ports_80_and_443_in_urls() {
        let containers = vec![sample_endpoint("c1", "docs", true, 9001, 80, None)];
        let routes = build_routes_from_containers(&containers, 80, 443, true);
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].http_url, "http://docs.colima.localhost");
        assert_eq!(
            routes[0].https_url.as_deref(),
            Some("https://docs.colima.localhost")
        );
    }

    #[test]
    fn parse_docker_ports_str_handles_ipv4_ipv6_and_unpublished() {
        let parsed = parse_docker_ports_str(
            "0.0.0.0:8080->80/tcp, [::]:8080->80/tcp, 127.0.0.1:5353->53/udp, 443/tcp",
        );
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].host_port, 8080);
        assert_eq!(parsed[0].container_port, 80);
        assert_eq!(parsed[0].protocol, "tcp");
        assert_eq!(parsed[2].protocol, "udp");
        assert_eq!(select_primary_upstream_port(&parsed), Some(8080));
    }

    #[test]
    fn step_aside_detects_conflict_yields_and_reclaims_when_stopped() {
        let mut sa = StepAsideState {
            http_port: 8080,
            https_port: 8443,
            tls_enabled: true,
            desired_running: true,
            actively_listening: true,
            ..Default::default()
        };

        let conflict_containers = vec![sample_endpoint("c1", "traefik", true, 8080, 80, None)];
        let act1 = sa.reconcile_with_containers(&conflict_containers);
        assert_eq!(
            act1,
            StepAsideAction::Yield {
                port: 8080,
                container: "traefik".to_string()
            }
        );
        assert!(sa.stepped_aside);
        assert!(!sa.actively_listening);
        assert_eq!(sa.conflict_port, Some(8080));
        assert_eq!(sa.conflict_container.as_deref(), Some("traefik"));

        // While conflict remains, reconcile returns None and stays stepped aside.
        assert_eq!(
            sa.reconcile_with_containers(&conflict_containers),
            StepAsideAction::None
        );
        assert!(sa.stepped_aside);

        // When conflicting container stops, proxy reclaims automatically.
        let stopped_containers = vec![sample_endpoint("c1", "traefik", false, 8080, 80, None)];
        assert_eq!(
            sa.reconcile_with_containers(&stopped_containers),
            StepAsideAction::Reclaim
        );
        assert!(!sa.stepped_aside);
        assert_eq!(sa.conflict_port, None);
        assert_eq!(sa.conflict_container, None);
    }

    #[test]
    fn step_aside_detects_https_port_conflict_too() {
        let mut sa = StepAsideState {
            http_port: 8080,
            https_port: 8443,
            tls_enabled: true,
            desired_running: true,
            actively_listening: true,
            ..Default::default()
        };
        let containers = vec![sample_endpoint("c2", "caddy", true, 8443, 443, None)];
        let act = sa.reconcile_with_containers(&containers);
        assert_eq!(
            act,
            StepAsideAction::Yield {
                port: 8443,
                container: "caddy".to_string()
            }
        );
        assert!(sa.stepped_aside);
    }

    #[test]
    fn normalize_host_header_handles_port_trailing_dot_and_case() {
        assert_eq!(
            normalize_host_header("API.Colima.Localhost.:8080"),
            "api.colima.localhost"
        );
        assert_eq!(normalize_host_header("web.colima.localhost"), "web.colima.localhost");
    }

    #[tokio::test]
    async fn end_to_end_http_proxy_routes_by_host_and_forwards_headers() {
        // 1. Spawn mock upstream HTTP server on 127.0.0.1:0
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        let upstream_task = tokio::spawn(async move {
            let (mut sock, _) = upstream_listener.accept().await.unwrap();
            let mut reader = BufReader::new(&mut sock);
            let mut captured = String::new();
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).await.unwrap();
                if n == 0 || line == "\r\n" {
                    break;
                }
                captured.push_str(&line);
            }
            let body = format!("hello-from-upstream\n{captured}");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            sock.flush().await.unwrap();
        });

        // 2. Register route for web.colima.localhost -> mock upstream
        let mut route_map = HashMap::new();
        route_map.insert(
            "web.colima.localhost".to_string(),
            DomainRoute {
                hostname: "web.colima.localhost".to_string(),
                container_id: "mock-web".to_string(),
                container_name: "web".to_string(),
                compose_project: None,
                compose_service: None,
                upstream_addr: upstream_addr.to_string(),
                upstream_port: upstream_addr.port(),
                http_url: "http://web.colima.localhost".to_string(),
                https_url: None,
                active: true,
            },
        );
        let shared_routes = Arc::new(RwLock::new(route_map));
        let (proxy_addr, stop_handle) =
            spawn_http_proxy_server(([127, 0, 0, 1], 0).into(), shared_routes.clone())
                .await
                .expect("start test proxy");

        // 3. Send real HTTP/1.1 request with Host: web.colima.localhost
        let mut client = TcpStream::connect(proxy_addr).await.unwrap();
        client
            .write_all(
                format!(
                    "GET /hello HTTP/1.1\r\nHost: web.colima.localhost:{}\r\nConnection: close\r\n\r\n",
                    proxy_addr.port()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        client.flush().await.unwrap();

        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "expected 200 OK, got: {response}"
        );
        assert!(response.contains("hello-from-upstream"));
        assert!(response.contains(&format!("Host: web.colima.localhost:{}", proxy_addr.port())));
        assert!(response.contains("X-Forwarded-For: 127.0.0.1"));
        assert!(response.contains("X-Forwarded-Proto: http"));

        // 4. Send request for unknown host -> crisp 404 listing active routes
        let mut client404 = TcpStream::connect(proxy_addr).await.unwrap();
        client404
            .write_all(b"GET / HTTP/1.1\r\nHost: unknown.colima.localhost\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        client404.flush().await.unwrap();
        let mut resp404 = String::new();
        client404.read_to_string(&mut resp404).await.unwrap();
        assert!(resp404.starts_with("HTTP/1.1 404 Not Found"), "got: {resp404}");
        assert!(resp404.contains("web.colima.localhost"));

        stop_handle.stop().await;
        upstream_task.await.unwrap();
    }

    #[tokio::test]
    async fn proxy_stop_releases_listener_port_for_immediate_rebind() {
        let routes = Arc::new(RwLock::new(HashMap::new()));
        let (addr, stop_handle) =
            spawn_http_proxy_server(([127, 0, 0, 1], 0).into(), routes)
                .await
                .expect("bind initial proxy");

        // While active, a second bind on the exact same loopback port fails.
        assert!(TcpListener::bind(addr).await.is_err());

        // Stopping cleanly releases the socket so another service (or container) can bind immediately.
        stop_handle.stop().await;
        let rebound = TcpListener::bind(addr)
            .await
            .expect("port must be freed immediately after proxy stop");
        drop(rebound);
    }

    #[tokio::test]
    async fn end_to_end_https_sni_proxy_verifies_constrained_ca_and_forwards() {
        // 1. Initialize an isolated CA in temp_dir and build TlsAcceptor
        let ca_dir = std::env::temp_dir().join(format!(
            "cui-https-proxy-test-{}-{}",
            std::process::id(),
            crate::path_util::random_hex_u64()
        ));
        let ca = local_tls::init_or_load_ca_at(&ca_dir).expect("init test CA");
        let acceptor = local_tls::build_tls_acceptor(ca.clone()).expect("build TlsAcceptor");

        // 2. Spawn mock upstream TCP HTTP server
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        let upstream_task = tokio::spawn(async move {
            let (mut sock, _) = upstream_listener.accept().await.unwrap();
            let mut reader = BufReader::new(&mut sock);
            let mut captured = String::new();
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).await.unwrap();
                if n == 0 || line == "\r\n" {
                    break;
                }
                captured.push_str(&line);
            }
            let body = format!("tls-ok\n{captured}");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            sock.flush().await.unwrap();
        });

        // 3. Spawn HTTPS SNI reverse proxy on 127.0.0.1:0
        let mut route_map = HashMap::new();
        route_map.insert(
            "api.colima.localhost".to_string(),
            DomainRoute {
                hostname: "api.colima.localhost".to_string(),
                container_id: "mock-api".to_string(),
                container_name: "api".to_string(),
                compose_project: None,
                compose_service: None,
                upstream_addr: upstream_addr.to_string(),
                upstream_port: upstream_addr.port(),
                http_url: "http://api.colima.localhost".to_string(),
                https_url: Some("https://api.colima.localhost".to_string()),
                active: true,
            },
        );
        let shared_routes = Arc::new(RwLock::new(route_map));
        let (proxy_addr, stop_handle) =
            spawn_https_proxy_server(([127, 0, 0, 1], 0).into(), acceptor, shared_routes)
                .await
                .expect("start HTTPS test proxy");

        // 4. Connect with a rustls client trusting ONLY our constrained Local Root CA
        let mut root_store = rustls::RootCertStore::empty();
        root_store
            .add(rustls::pki_types::CertificateDer::from(ca.cert_der.clone()))
            .expect("add constrained CA to RootCertStore");
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let client_cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(root_store)
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client_cfg));

        let tcp = TcpStream::connect(proxy_addr).await.unwrap();
        let server_name =
            rustls::pki_types::ServerName::try_from("api.colima.localhost").unwrap();
        let mut tls_stream = connector
            .connect(server_name, tcp)
            .await
            .expect("TLS handshake with dynamically minted api.colima.localhost cert must succeed");

        tls_stream
            .write_all(
                b"GET /secure HTTP/1.1\r\nHost: api.colima.localhost\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        tls_stream.flush().await.unwrap();

        let mut resp = String::new();
        tls_stream.read_to_string(&mut resp).await.unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "got: {resp}");
        assert!(resp.contains("tls-ok"));
        assert!(resp.contains("X-Forwarded-Proto: https"));

        stop_handle.stop().await;
        upstream_task.await.unwrap();
        let _ = std::fs::remove_dir_all(&ca_dir);
    }
}
