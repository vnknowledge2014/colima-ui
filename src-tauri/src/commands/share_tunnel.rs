//! Public Share Tunnels (`cloudflared` / `tailscale funnel`) with localhost TCP
//! metering proxy and clean process lifecycle reaping.
//!
//! Architecture:
//! - External tunnel providers (`cloudflared` quick tunnels or `tailscale funnel`)
//!   never connect directly to a container's port unchecked; instead they point at
//!   an ephemeral loopback-only (`127.0.0.1:0`) metering proxy spawned by
//!   [`spawn_metering_proxy`], which forwards bidirectionally to
//!   `127.0.0.1:<target_port>` via `tokio::io::copy_bidirectional`.
//! - Every accepted connection increments `requests_count`, and every byte read
//!   from / written to the external hop atomically increments `bytes_in` and
//!   `bytes_out`.
//! - [`reap_all_tunnels`] synchronously kills spawned child processes and
//!   signals all metering listeners to exit cleanly when the app shuts down.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use regex_lite::Regex;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Notify};
use tokio::task::JoinHandle;

use crate::commands::activity::{self, ActivityEntry, ActivityKind};

const MAX_ACTIVE_TUNNELS: usize = 16;
const MAX_HISTORY_TUNNELS: usize = 32;
const PROVIDER_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const STARTUP_URL_WAIT: Duration = Duration::from_millis(3500);
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(200);

static RE_CLOUDFLARED_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"https://([a-z0-9-]+)\.trycloudflare\.com")
        .expect("RE_CLOUDFLARED_URL regex is valid")
});

static RE_TAILSCALE_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"https://([A-Za-z0-9.-]+\.ts\.net)(?::(\d+))?(/[^\s]*)?")
        .expect("RE_TAILSCALE_URL regex is valid")
});

/// Supported public sharing tunnel providers.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum ShareProviderKind {
    #[serde(alias = "cloudflare")]
    Cloudflared,
    #[serde(
        alias = "tailscale_funnel",
        alias = "tailscale-funnel",
        alias = "tailscale"
    )]
    TailscaleFunnel,
}

impl ShareProviderKind {
    /// Stable wire string matching serde serialization.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cloudflared => "cloudflared",
            Self::TailscaleFunnel => "tailscaleFunnel",
        }
    }

    /// Display name shown in UI/CLI output.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Cloudflared => "Cloudflare Tunnel (cloudflared)",
            Self::TailscaleFunnel => "Tailscale Funnel",
        }
    }

    /// Binary name resolved from PATH.
    pub fn binary_name(self) -> &'static str {
        match self {
            Self::Cloudflared => "cloudflared",
            Self::TailscaleFunnel => "tailscale",
        }
    }
}

/// Detection status and installation guidance for a share provider CLI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShareProviderInfo {
    pub kind: ShareProviderKind,
    pub name: String,
    pub installed: bool,
    pub version: Option<String>,
    pub install_hint: String,
}

/// Runtime state and live traffic counters for a share tunnel.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShareTunnelInfo {
    pub id: String,
    pub provider: ShareProviderKind,
    pub container_id: String,
    pub container_name: String,
    pub target_port: u16,
    pub meter_port: u16,
    pub public_url: Option<String>,
    pub status: String,
    pub error: Option<String>,
    pub started_at: String,
    pub requests_count: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

/// Lock-free atomic counters updated by the localhost metering TCP proxy.
#[derive(Debug, Default)]
pub struct TrafficCounters {
    pub requests_count: AtomicU64,
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
}

impl TrafficCounters {
    /// Snapshot `(requests_count, bytes_in, bytes_out)` using relaxed reads.
    pub fn snapshot(&self) -> (u64, u64, u64) {
        (
            self.requests_count.load(Ordering::Relaxed),
            self.bytes_in.load(Ordering::Relaxed),
            self.bytes_out.load(Ordering::Relaxed),
        )
    }
}

fn is_bidi_char(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn has_forbidden_control_or_bidi(line: &str) -> bool {
    line.chars()
        .any(|c| (c.is_control() && c != '\t') || is_bidi_char(c))
}

fn is_allowed_boundary_before(line: &str, start: usize) -> bool {
    if start == 0 {
        return true;
    }
    match line[..start].chars().next_back() {
        Some(c) => !c.is_ascii_alphanumeric() && !matches!(c, '.' | '@' | '/' | ':'),
        None => true,
    }
}

fn is_url_delimiter(c: char) -> bool {
    c.is_whitespace() || matches!(c, '|' | ')' | ']' | '"' | '\'' | ',' | ';')
}

/// Extract and strictly validate a `https://<slug>.trycloudflare.com` quick-tunnel URL
/// from a provider log line. Rejects non-HTTPS schemes, control/BiDi characters,
/// userinfo spoofing (`@`), and lookalike domain suffixes (`.trycloudflare.com.evil`).
pub fn parse_cloudflared_url(line: &str) -> Option<String> {
    if has_forbidden_control_or_bidi(line) {
        return None;
    }
    for cap in RE_CLOUDFLARED_URL.captures_iter(line) {
        let full = cap.get(0)?;
        let slug = cap.get(1)?.as_str();
        if !is_allowed_boundary_before(line, full.start()) {
            continue;
        }
        if slug.is_empty() || slug.len() > 63 || slug.starts_with('-') || slug.ends_with('-') {
            continue;
        }
        let rest = &line[full.end()..];
        let valid_after = match rest.chars().next() {
            None => true,
            Some(c) if is_url_delimiter(c) => true,
            Some('/') => rest.chars().nth(1).is_none_or(is_url_delimiter),
            _ => false,
        };
        if valid_after {
            return Some(full.as_str().to_string());
        }
    }
    None
}

fn is_valid_ts_net_host(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    let len = labels.len();
    if len < 3 {
        return false;
    }
    if !labels[len - 2].eq_ignore_ascii_case("ts") || !labels[len - 1].eq_ignore_ascii_case("net") {
        return false;
    }
    labels.iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// Extract and strictly validate a `https://<node>.ts.net[:port][/path]` Tailscale
/// Funnel URL from a CLI output line. Rejects non-HTTPS schemes, control/BiDi
/// characters, invalid ports, userinfo spoofing (`@`), and unsafe characters.
pub fn parse_tailscale_funnel_url(line: &str) -> Option<String> {
    if has_forbidden_control_or_bidi(line) {
        return None;
    }
    for cap in RE_TAILSCALE_URL.captures_iter(line) {
        let full = cap.get(0)?;
        let host = cap.get(1)?.as_str();
        if !is_allowed_boundary_before(line, full.start()) {
            continue;
        }
        if !is_valid_ts_net_host(host) {
            continue;
        }
        if let Some(port_match) = cap.get(2) {
            let port_ok = port_match.as_str().parse::<u16>().is_ok_and(|p| p >= 1);
            if !port_ok {
                continue;
            }
        }
        let raw_matched = if cap.get(3).is_some() {
            full.as_str()
                .trim_end_matches(['|', ',', ';', '"', '\'', ')', ']'])
        } else {
            let rest = &line[full.end()..];
            if !rest.chars().next().is_none_or(is_url_delimiter) {
                continue;
            }
            full.as_str()
        };
        if raw_matched.chars().any(|c| {
            c.is_control()
                || is_bidi_char(c)
                || matches!(c, '@' | '<' | '>' | '"' | '\'' | '`' | '\\')
        }) {
            continue;
        }
        return Some(raw_matched.to_string());
    }
    None
}

/// Parse URL from a provider output line according to provider kind.
pub fn parse_provider_url(provider: ShareProviderKind, line: &str) -> Option<String> {
    match provider {
        ShareProviderKind::Cloudflared => parse_cloudflared_url(line),
        ShareProviderKind::TailscaleFunnel => parse_tailscale_funnel_url(line),
    }
}

/// Validate container ID and target port before allocating listeners or spawning processes.
pub fn validate_share_request(container_id: &str, target_port: u16) -> Result<(), String> {
    if !crate::validation::is_valid_container_id(container_id) {
        return Err(format!("Invalid container ID: '{container_id}'"));
    }
    if target_port == 0 {
        return Err("Target port must be between 1 and 65535".to_string());
    }
    Ok(())
}

/// Platform-appropriate installation instructions for a missing share provider CLI.
pub fn provider_install_hint(kind: ShareProviderKind) -> &'static str {
    match kind {
        ShareProviderKind::Cloudflared => {
            if cfg!(target_os = "macos") {
                "brew install cloudflared"
            } else {
                "Install cloudflared from https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/"
            }
        }
        ShareProviderKind::TailscaleFunnel => {
            if cfg!(target_os = "macos") {
                "brew install tailscale && tailscale up"
            } else {
                "curl -fsSL https://tailscale.com/install.sh | sh && sudo tailscale up"
            }
        }
    }
}

/// Extract a clean single-line version string from a provider CLI `--version` / `version` output.
pub fn parse_provider_version(stdout: &str, stderr: &str) -> Option<String> {
    let raw = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !is_bidi_char(*c))
        .take(120)
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Build direct binary name and argument vector for spawning a share tunnel pointed
/// strictly at `http://127.0.0.1:<meter_port>` (never invokes a shell).
pub fn build_provider_command_args(
    provider: ShareProviderKind,
    meter_port: u16,
) -> (&'static str, Vec<String>) {
    let upstream = format!("http://127.0.0.1:{meter_port}");
    match provider {
        ShareProviderKind::Cloudflared => (
            "cloudflared",
            vec![
                "tunnel".to_string(),
                "--no-autoupdate".to_string(),
                "--url".to_string(),
                upstream,
            ],
        ),
        ShareProviderKind::TailscaleFunnel => ("tailscale", vec!["funnel".to_string(), upstream]),
    }
}

fn sanitize_container_name(container_name: &str, fallback_id: &str) -> String {
    let trimmed = container_name.trim().trim_start_matches('/');
    let clean: String = trimmed
        .chars()
        .filter(|c| !c.is_control() && !is_bidi_char(*c))
        .take(128)
        .collect();
    if clean.is_empty() {
        fallback_id.to_string()
    } else {
        clean
    }
}

/// `AsyncRead` + `AsyncWrite` wrapper around `TcpStream` that atomically accounts
/// bytes entering (`bytes_in`) and leaving (`bytes_out`) the localhost hop in real time.
struct MeteredStream {
    inner: TcpStream,
    counters: Arc<TrafficCounters>,
}

impl AsyncRead for MeteredStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let res = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(res, Poll::Ready(Ok(()))) {
            let delta = buf.filled().len().saturating_sub(before);
            if delta > 0 {
                self.counters
                    .bytes_in
                    .fetch_add(delta as u64, Ordering::Relaxed);
            }
        }
        res
    }
}

impl AsyncWrite for MeteredStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let res = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = res {
            self.counters
                .bytes_out
                .fetch_add(n as u64, Ordering::Relaxed);
        }
        res
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Spawn a localhost-only (`127.0.0.1:0`) async TCP metering proxy forwarding traffic
/// to `127.0.0.1:<target_port>` via `tokio::io::copy_bidirectional`.
///
/// Atomically increments `counters.requests_count` per accepted connection and
/// `counters.bytes_in` / `counters.bytes_out` as data flows. Exits cleanly when
/// `shutdown_rx` receives `true` (or the sender is dropped).
pub async fn spawn_metering_proxy(
    target_port: u16,
    counters: Arc<TrafficCounters>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(u16, JoinHandle<()>), String> {
    if target_port == 0 {
        return Err("Target port must be between 1 and 65535".to_string());
    }

    let bind_addr: SocketAddr = ([127, 0, 0, 1], 0).into();
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|e| format!("Failed to bind localhost metering proxy: {e}"))?;
    let meter_port = listener
        .local_addr()
        .map_err(|e| format!("Failed to inspect metering proxy addr: {e}"))?
        .port();

    let handle = tokio::spawn(async move {
        let target_addr: SocketAddr = ([127, 0, 0, 1], target_port).into();
        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            tokio::select! {
                biased;
                res = shutdown_rx.changed() => {
                    if res.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                accept_res = listener.accept() => {
                    let (client_stream, _) = match accept_res {
                        Ok(pair) => pair,
                        Err(_) => break,
                    };
                    counters.requests_count.fetch_add(1, Ordering::Relaxed);
                    let c = Arc::clone(&counters);
                    let mut conn_shutdown = shutdown_rx.clone();
                    tokio::spawn(async move {
                        let connect_fut = tokio::time::timeout(
                            UPSTREAM_CONNECT_TIMEOUT,
                            TcpStream::connect(target_addr),
                        );
                        let mut upstream_stream = match connect_fut.await {
                            Ok(Ok(s)) => s,
                            _ => return,
                        };
                        let _ = client_stream.set_nodelay(true);
                        let _ = upstream_stream.set_nodelay(true);
                        let mut metered_client = MeteredStream {
                            inner: client_stream,
                            counters: c,
                        };
                        tokio::select! {
                            biased;
                            _ = conn_shutdown.changed() => {}
                            _ = tokio::io::copy_bidirectional(&mut metered_client, &mut upstream_stream) => {}
                        }
                    });
                }
            }
        }
        drop(listener);
    });

    Ok((meter_port, handle))
}

struct ManagedTunnel {
    info: ShareTunnelInfo,
    counters: Arc<TrafficCounters>,
    shutdown_tx: watch::Sender<bool>,
    child: Arc<Mutex<Option<tokio::process::Child>>>,
    proxy_handle: Option<JoinHandle<()>>,
    reader_handles: Vec<JoinHandle<()>>,
    monitor_handle: Option<JoinHandle<()>>,
    url_notify: Arc<Notify>,
}

impl ManagedTunnel {
    fn snapshot(&self) -> ShareTunnelInfo {
        let mut out = self.info.clone();
        let (reqs, bytes_in, bytes_out) = self.counters.snapshot();
        out.requests_count = reqs;
        out.bytes_in = bytes_in;
        out.bytes_out = bytes_out;
        out
    }

    fn shutdown_resources(&mut self) {
        let _ = self.shutdown_tx.send(true);
        let taken = self.child.lock().ok().and_then(|mut cg| cg.take());
        if let Some(mut c) = taken {
            let _ = c.start_kill();
            let _ = c.try_wait();
        }
        for h in self.reader_handles.drain(..) {
            h.abort();
        }
        if let Some(h) = self.monitor_handle.take() {
            h.abort();
        }
        if let Some(h) = self.proxy_handle.take() {
            h.abort();
        }
    }
}

/// Process and listener registry for active and recent share tunnels.
pub struct TunnelManager {
    tunnels: Mutex<HashMap<String, ManagedTunnel>>,
}

impl Default for TunnelManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TunnelManager {
    pub fn new() -> Self {
        Self {
            tunnels: Mutex::new(HashMap::new()),
        }
    }

    pub fn list_tunnels(&self) -> Vec<ShareTunnelInfo> {
        let guard = match self.tunnels.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut items: Vec<ShareTunnelInfo> = guard.values().map(ManagedTunnel::snapshot).collect();
        items.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        items
    }

    pub fn get_tunnel(&self, tunnel_id: &str) -> Option<ShareTunnelInfo> {
        let guard = match self.tunnels.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.get(tunnel_id).map(ManagedTunnel::snapshot)
    }

    /// Synchronously kill all spawned child processes and signal all metering
    /// listeners to shut down. Safe to call during Tauri `ExitRequested` and tests.
    pub fn reap_all(&self) {
        let mut guard = match self.tunnels.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        for tunnel in guard.values_mut() {
            tunnel.shutdown_resources();
            if tunnel.info.status == "starting" || tunnel.info.status == "active" {
                tunnel.info.status = "stopped".to_string();
            }
        }
    }

    fn prune_old_inactive(guard: &mut HashMap<String, ManagedTunnel>) {
        let inactive_count = guard
            .values()
            .filter(|t| t.info.status != "starting" && t.info.status != "active")
            .count();
        if inactive_count <= MAX_HISTORY_TUNNELS {
            return;
        }
        let mut inactive: Vec<(String, String)> = guard
            .iter()
            .filter(|(_, t)| t.info.status != "starting" && t.info.status != "active")
            .map(|(id, t)| (id.clone(), t.info.started_at.clone()))
            .collect();
        inactive.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let to_remove = inactive.len().saturating_sub(MAX_HISTORY_TUNNELS);
        for (id, _) in inactive.into_iter().take(to_remove) {
            if let Some(mut old) = guard.remove(&id) {
                old.shutdown_resources();
            }
        }
    }

    fn record_url_found(&self, tunnel_id: &str, url: String) {
        let notify = {
            let mut guard = match self.tunnels.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let Some(tunnel) = guard.get_mut(tunnel_id) else {
                return;
            };
            if tunnel.info.status == "stopped" {
                return;
            }
            if tunnel.info.public_url.is_none() {
                tunnel.info.public_url = Some(url);
                tunnel.info.status = "active".to_string();
                tunnel.info.error = None;
            }
            Arc::clone(&tunnel.url_notify)
        };
        notify.notify_waiters();
    }

    fn record_process_exit(&self, tunnel_id: &str, exit_ok: bool, exit_desc: String) {
        let notify = {
            let mut guard = match self.tunnels.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let Some(tunnel) = guard.get_mut(tunnel_id) else {
                return;
            };
            if tunnel.info.status == "stopped" {
                return;
            }
            let _ = tunnel.shutdown_tx.send(true);
            if exit_ok && tunnel.info.public_url.is_some() {
                tunnel.info.status = "stopped".to_string();
            } else {
                tunnel.info.status = "error".to_string();
                tunnel.info.error = Some(crate::redact::redact(&exit_desc));
            }
            Arc::clone(&tunnel.url_notify)
        };
        notify.notify_waiters();
    }

    fn remove_failed_startup(&self, tunnel_id: &str) {
        let mut guard = match self.tunnels.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(mut t) = guard.remove(tunnel_id) {
            t.shutdown_resources();
        }
    }

    pub async fn start_with_builder<F>(
        self: &Arc<Self>,
        provider: ShareProviderKind,
        container_id: String,
        container_name: String,
        target_port: u16,
        wait_for_url: Duration,
        command_builder: F,
    ) -> Result<ShareTunnelInfo, String>
    where
        F: FnOnce(u16) -> (&'static str, Vec<String>),
    {
        validate_share_request(&container_id, target_port)?;
        let clean_name = sanitize_container_name(&container_name, &container_id);

        {
            let mut guard = match self.tunnels.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            Self::prune_old_inactive(&mut guard);
            let live_count = guard
                .values()
                .filter(|t| t.info.status == "starting" || t.info.status == "active")
                .count();
            if live_count >= MAX_ACTIVE_TUNNELS {
                return Err(format!(
                    "Too many active share tunnels ({MAX_ACTIVE_TUNNELS}). Stop one first."
                ));
            }
            let duplicate = guard.values().any(|t| {
                (t.info.status == "starting" || t.info.status == "active")
                    && t.info.provider == provider
                    && t.info.container_id == container_id
                    && t.info.target_port == target_port
            });
            if duplicate {
                return Err(format!(
                    "A {} tunnel for {clean_name}:{target_port} is already active",
                    provider.display_name()
                ));
            }
        }

        let counters = Arc::new(TrafficCounters::default());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (meter_port, proxy_handle) =
            spawn_metering_proxy(target_port, Arc::clone(&counters), shutdown_rx.clone()).await?;

        let (program, args) = command_builder(meter_port);
        let resolved_bin = crate::path_util::resolve_binary(program);
        let mut std_cmd = std::process::Command::new(&resolved_bin);
        crate::path_util::apply_path_to_cmd(&mut std_cmd);
        let mut cmd = tokio::process::Command::from(std_cmd);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = shutdown_tx.send(true);
                proxy_handle.abort();
                return Err(format!(
                    "Failed to launch {} ({resolved_bin}): {e}. Install hint: {}",
                    provider.display_name(),
                    provider_install_hint(provider)
                ));
            }
        };

        let tunnel_id = format!("tun-{}", crate::path_util::random_hex_u64());
        let started_at = chrono::Utc::now().to_rfc3339();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let child_arc = Arc::new(Mutex::new(Some(child)));
        let url_notify = Arc::new(Notify::new());
        let last_stderr = Arc::new(Mutex::new(String::new()));

        let mut reader_handles = Vec::new();
        if let Some(out) = stdout {
            let mgr = Arc::clone(self);
            let tid = tunnel_id.clone();
            reader_handles.push(tokio::spawn(async move {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(url) = parse_provider_url(provider, &line) {
                        mgr.record_url_found(&tid, url);
                    }
                }
            }));
        }
        if let Some(err_stream) = stderr {
            let mgr = Arc::clone(self);
            let tid = tunnel_id.clone();
            let err_buf = Arc::clone(&last_stderr);
            reader_handles.push(tokio::spawn(async move {
                let mut lines = BufReader::new(err_stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(mut buf) = err_buf.lock() {
                        *buf = trimmed.chars().take(300).collect();
                    }
                    if let Some(url) = parse_provider_url(provider, &line) {
                        mgr.record_url_found(&tid, url);
                    }
                }
            }));
        }

        let monitor_handle = {
            let mgr = Arc::clone(self);
            let tid = tunnel_id.clone();
            let c_arc = Arc::clone(&child_arc);
            let err_buf = Arc::clone(&last_stderr);
            let mut rx = shutdown_rx;
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        res = rx.changed() => {
                            if res.is_err() || *rx.borrow() {
                                break;
                            }
                        }
                        _ = tokio::time::sleep(PROCESS_POLL_INTERVAL) => {
                            let exited = Self::poll_child_exit(&c_arc);
                            let Some(status_res) = exited else {
                                if c_arc.lock().map_or(true, |g| g.is_none()) {
                                    break;
                                }
                                continue;
                            };
                            let tail = err_buf
                                .lock()
                                .map_or_else(|_| String::new(), |b| b.clone());
                            match status_res {
                                Ok(status) => {
                                    let msg = if tail.is_empty() {
                                        format!(
                                            "{} exited with status {}",
                                            provider.display_name(),
                                            status
                                        )
                                    } else {
                                        format!(
                                            "{} exited ({status}): {tail}",
                                            provider.display_name()
                                        )
                                    };
                                    mgr.record_process_exit(&tid, status.success(), msg);
                                }
                                Err(e) => {
                                    mgr.record_process_exit(&tid, false, e);
                                }
                            }
                            break;
                        }
                    }
                }
            })
        };

        let info = ShareTunnelInfo {
            id: tunnel_id.clone(),
            provider,
            container_id,
            container_name: clean_name,
            target_port,
            meter_port,
            public_url: None,
            status: "starting".to_string(),
            error: None,
            started_at,
            requests_count: 0,
            bytes_in: 0,
            bytes_out: 0,
        };

        {
            let mut guard = match self.tunnels.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.insert(
                tunnel_id.clone(),
                ManagedTunnel {
                    info,
                    counters,
                    shutdown_tx,
                    child: child_arc,
                    proxy_handle: Some(proxy_handle),
                    reader_handles,
                    monitor_handle: Some(monitor_handle),
                    url_notify: Arc::clone(&url_notify),
                },
            );
        }

        if !wait_for_url.is_zero() {
            let deadline = tokio::time::Instant::now() + wait_for_url;
            loop {
                if let Some(snap) = self.get_tunnel(&tunnel_id) {
                    if snap.public_url.is_some() || snap.status == "stopped" {
                        return Ok(snap);
                    }
                    if snap.status == "error" {
                        let err_msg = snap
                            .error
                            .unwrap_or_else(|| "Tunnel process exited unexpectedly".to_string());
                        self.remove_failed_startup(&tunnel_id);
                        return Err(err_msg);
                    }
                }
                let notified = url_notify.notified();
                if tokio::time::timeout_at(deadline, notified).await.is_err() {
                    break;
                }
            }
        }

        self.get_tunnel(&tunnel_id)
            .ok_or_else(|| "Share tunnel state disappeared during startup".to_string())
    }

    fn poll_child_exit(
        c_arc: &Arc<Mutex<Option<tokio::process::Child>>>,
    ) -> Option<Result<std::process::ExitStatus, String>> {
        let mut cg = c_arc.lock().ok()?;
        let child = cg.as_mut()?;
        match child.try_wait() {
            Ok(Some(st)) => {
                cg.take();
                Some(Ok(st))
            }
            Ok(None) => None,
            Err(e) => {
                cg.take();
                Some(Err(e.to_string()))
            }
        }
    }

    pub async fn stop_tunnel(&self, tunnel_id: &str) -> Result<ShareTunnelInfo, String> {
        let (shutdown_tx, child_arc, proxy_handle, monitor_handle, reader_handles) = {
            let mut guard = match self.tunnels.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let tunnel = guard
                .get_mut(tunnel_id)
                .ok_or_else(|| format!("Share tunnel '{tunnel_id}' not found"))?;
            tunnel.info.status = "stopped".to_string();
            let tx = tunnel.shutdown_tx.clone();
            let c_arc = Arc::clone(&tunnel.child);
            let ph = tunnel.proxy_handle.take();
            let mh = tunnel.monitor_handle.take();
            let rhs = std::mem::take(&mut tunnel.reader_handles);
            (tx, c_arc, ph, mh, rhs)
        };

        let _ = shutdown_tx.send(true);

        let taken_child = child_arc.lock().ok().and_then(|mut cg| cg.take());
        if let Some(mut c) = taken_child {
            let _ = c.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), c.wait()).await;
        }

        for rh in reader_handles {
            rh.abort();
        }
        if let Some(mh) = monitor_handle {
            let _ = tokio::time::timeout(Duration::from_millis(500), mh).await;
        }
        if let Some(ph) = proxy_handle {
            let _ = tokio::time::timeout(Duration::from_millis(500), ph).await;
        }

        self.get_tunnel(tunnel_id)
            .ok_or_else(|| format!("Share tunnel '{tunnel_id}' not found"))
    }
}

static TUNNEL_MANAGER: LazyLock<Arc<TunnelManager>> =
    LazyLock::new(|| Arc::new(TunnelManager::new()));

/// Kill all spawned share tunnel processes and signal all localhost metering listeners
/// to close. Called on app exit alongside terminal and stream reaping.
pub fn reap_all_tunnels() {
    TUNNEL_MANAGER.reap_all();
}

async fn probe_provider(kind: ShareProviderKind) -> ShareProviderInfo {
    let bin = kind.binary_name();
    let version_arg = match kind {
        ShareProviderKind::Cloudflared => "--version",
        ShareProviderKind::TailscaleFunnel => "version",
    };

    let resolved = crate::path_util::resolve_binary(bin);
    let mut std_cmd = std::process::Command::new(&resolved);
    crate::path_util::apply_path_to_cmd(&mut std_cmd);
    let mut cmd = tokio::process::Command::from(std_cmd);
    cmd.arg(version_arg)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let (installed, version) =
        match tokio::time::timeout(PROVIDER_PROBE_TIMEOUT, cmd.output()).await {
            Ok(Ok(output)) if output.status.success() => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                (true, parse_provider_version(&stdout, &stderr))
            }
            Ok(Ok(_)) => (true, None),
            _ => (false, None),
        };

    ShareProviderInfo {
        kind,
        name: kind.display_name().to_string(),
        installed,
        version,
        install_hint: provider_install_hint(kind).to_string(),
    }
}

/// Detect installed public share tunnel CLI providers (`cloudflared` and `tailscale`).
#[tauri::command]
pub async fn detect_share_providers() -> Result<Vec<ShareProviderInfo>, String> {
    let (cf, ts) = tokio::join!(
        probe_provider(ShareProviderKind::Cloudflared),
        probe_provider(ShareProviderKind::TailscaleFunnel)
    );
    Ok(vec![cf, ts])
}

/// List active and recent share tunnels with refreshed live traffic counters.
#[tauri::command]
pub async fn list_share_tunnels() -> Result<Vec<ShareTunnelInfo>, String> {
    crate::helpers::run_blocking(|| Ok(TUNNEL_MANAGER.list_tunnels())).await
}

/// Start a public share tunnel (`cloudflared` or `tailscale funnel`) routed through a
/// localhost TCP metering proxy forwarding to `127.0.0.1:<target_port>`.
#[tauri::command]
pub async fn start_share_tunnel(
    provider: ShareProviderKind,
    container_id: String,
    container_name: String,
    target_port: u16,
) -> Result<ShareTunnelInfo, String> {
    let clean_name = sanitize_container_name(&container_name, &container_id);
    let res = TUNNEL_MANAGER
        .start_with_builder(
            provider,
            container_id.clone(),
            clean_name.clone(),
            target_port,
            STARTUP_URL_WAIT,
            |meter_port| build_provider_command_args(provider, meter_port),
        )
        .await;

    let target_ref = res
        .as_ref()
        .map_or(container_id.as_str(), |t| t.id.as_str());
    let detail = match &res {
        Ok(t) => format!(
            "Started {} tunnel for {clean_name}:{target_port} via 127.0.0.1:{}",
            provider.as_str(),
            t.meter_port
        ),
        Err(e) => format!(
            "Failed to start {} tunnel for {clean_name}:{target_port}: {e}",
            provider.as_str()
        ),
    };
    activity::record(
        ActivityEntry::new(ActivityKind::Lifecycle, "start", "share_tunnel", target_ref)
            .named(&clean_name)
            .detail(detail)
            .outcome_of(&res),
    );
    res
}

/// Stop an active or starting share tunnel, terminating its child process and closing
/// its localhost metering listener.
#[tauri::command]
pub async fn stop_share_tunnel(tunnel_id: String) -> Result<ShareTunnelInfo, String> {
    if tunnel_id.trim().is_empty() || tunnel_id.chars().any(char::is_control) {
        return Err("Invalid tunnel ID".to_string());
    }
    let res = TUNNEL_MANAGER.stop_tunnel(&tunnel_id).await;
    let detail = match &res {
        Ok(t) => format!(
            "Stopped {} tunnel for {}:{} ({} reqs, {} in / {} out)",
            t.provider.as_str(),
            t.container_name,
            t.target_port,
            t.requests_count,
            t.bytes_in,
            t.bytes_out
        ),
        Err(e) => format!("Failed to stop share tunnel {tunnel_id}: {e}"),
    };
    let name = res
        .as_ref()
        .map_or_else(|_| tunnel_id.clone(), |t| t.container_name.clone());
    activity::record(
        ActivityEntry::new(ActivityKind::Lifecycle, "stop", "share_tunnel", &tunnel_id)
            .named(&name)
            .detail(detail)
            .outcome_of(&res),
    );
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    static TEST_ASYNC_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    async fn assert_port_closed(port: u16, msg: &str) {
        for _ in 0..100 {
            if TcpStream::connect(("127.0.0.1", port)).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{msg}");
    }

    #[test]
    fn parse_cloudflared_url_extracts_valid_quick_tunnel() {
        let log_line =
            "2026-12-07T00:00:00Z INF |  https://bright-forest-ocean-42.trycloudflare.com  |";
        assert_eq!(
            parse_cloudflared_url(log_line).as_deref(),
            Some("https://bright-forest-ocean-42.trycloudflare.com")
        );
        assert_eq!(
            parse_cloudflared_url("https://demo.trycloudflare.com/").as_deref(),
            Some("https://demo.trycloudflare.com")
        );
    }

    #[test]
    fn parse_cloudflared_url_rejects_http_malicious_and_control_chars() {
        assert_eq!(
            parse_cloudflared_url("http://bright-forest-42.trycloudflare.com"),
            None
        );
        assert_eq!(
            parse_cloudflared_url("https://bright-forest.trycloudflare.com.attacker.com"),
            None
        );
        assert_eq!(
            parse_cloudflared_url("https://good.trycloudflare.com@attacker.com"),
            None
        );
        assert_eq!(parse_cloudflared_url("https://trycloudflare.com"), None);
        assert_eq!(
            parse_cloudflared_url("https://-bad.trycloudflare.com"),
            None
        );
        assert_eq!(
            parse_cloudflared_url("https://bad-.trycloudflare.com"),
            None
        );
        assert_eq!(
            parse_cloudflared_url("https://good-tunnel.trycloudflare.com\x00"),
            None
        );
        assert_eq!(
            parse_cloudflared_url("https://good-tunnel.trycloudflare.com\x1b[31m"),
            None
        );
        assert_eq!(
            parse_cloudflared_url("https://good-tunnel.trycloudflare.com\r\nSet-Cookie: evil"),
            None
        );
        assert_eq!(
            parse_cloudflared_url("https://good-tunnel.trycloudflare.com\u{202E}"),
            None
        );
    }

    #[test]
    fn parse_tailscale_funnel_url_extracts_valid_urls() {
        assert_eq!(
            parse_tailscale_funnel_url(
                "Available on the internet: https://macbook.tail1234.ts.net"
            )
            .as_deref(),
            Some("https://macbook.tail1234.ts.net")
        );
        assert_eq!(
            parse_tailscale_funnel_url("https://dev-box.tail99.ts.net:8443/api/v1").as_deref(),
            Some("https://dev-box.tail99.ts.net:8443/api/v1")
        );
        assert_eq!(
            parse_tailscale_funnel_url(
                "https://web.tail1.ts.net/app\t|-- / proxy http://127.0.0.1:41234"
            )
            .as_deref(),
            Some("https://web.tail1.ts.net/app")
        );
    }

    #[test]
    fn parse_tailscale_funnel_url_rejects_http_invalid_port_and_control_chars() {
        assert_eq!(
            parse_tailscale_funnel_url("http://macbook.tail1234.ts.net"),
            None
        );
        assert_eq!(
            parse_tailscale_funnel_url("https://macbook.ts.net.attacker.com"),
            None
        );
        assert_eq!(
            parse_tailscale_funnel_url("https://macbook.ts.net@attacker.com"),
            None
        );
        assert_eq!(parse_tailscale_funnel_url("https://.ts.net"), None);
        assert_eq!(parse_tailscale_funnel_url("https://a..b.ts.net"), None);
        assert_eq!(parse_tailscale_funnel_url("https://macbook.ts.net:0"), None);
        assert_eq!(
            parse_tailscale_funnel_url("https://macbook.ts.net:99999"),
            None
        );
        assert_eq!(
            parse_tailscale_funnel_url("https://macbook.ts.net/app\x00"),
            None
        );
        assert_eq!(
            parse_tailscale_funnel_url("https://macbook.ts.net/app\x1b[2J"),
            None
        );
        assert_eq!(
            parse_tailscale_funnel_url("https://macbook.ts.net/<script>"),
            None
        );
        assert_eq!(
            parse_tailscale_funnel_url("https://macbook.ts.net/\u{2066}spoof"),
            None
        );
    }

    #[test]
    fn validate_share_request_enforces_container_id_and_nonzero_port() {
        assert!(validate_share_request("web-frontend-1", 8080).is_ok());
        assert!(validate_share_request("a1b2c3d4e5f6", 3000).is_ok());

        let port_err = validate_share_request("web-frontend-1", 0).unwrap_err();
        assert!(port_err.contains("1 and 65535"));

        assert!(validate_share_request("", 8080).is_err());
        assert!(validate_share_request("-flag", 8080).is_err());
        assert!(validate_share_request("--url=evil", 8080).is_err());
        assert!(validate_share_request("../etc", 8080).is_err());
        assert!(validate_share_request("web;rm -rf /", 8080).is_err());
        assert!(validate_share_request("web$(id)", 8080).is_err());
    }

    #[test]
    fn provider_metadata_and_command_builder_are_safe_and_loopback_only() {
        assert!(!provider_install_hint(ShareProviderKind::Cloudflared).is_empty());
        assert!(!provider_install_hint(ShareProviderKind::TailscaleFunnel).is_empty());

        let (cf_bin, cf_args) = build_provider_command_args(ShareProviderKind::Cloudflared, 45123);
        assert_eq!(cf_bin, "cloudflared");
        assert_eq!(
            cf_args,
            vec![
                "tunnel",
                "--no-autoupdate",
                "--url",
                "http://127.0.0.1:45123"
            ]
        );

        let (ts_bin, ts_args) =
            build_provider_command_args(ShareProviderKind::TailscaleFunnel, 45124);
        assert_eq!(ts_bin, "tailscale");
        assert_eq!(ts_args, vec!["funnel", "http://127.0.0.1:45124"]);

        assert_eq!(
            parse_provider_version("1.78.1\n  tailscale commit: abc", "").as_deref(),
            Some("1.78.1")
        );
        assert_eq!(
            parse_provider_version("", "cloudflared version 2025.11.1\n").as_deref(),
            Some("cloudflared version 2025.11.1")
        );
        assert_eq!(parse_provider_version("   \n", ""), None);
    }

    #[tokio::test]
    async fn detect_share_providers_returns_both_providers_cleanly() {
        let providers = detect_share_providers()
            .await
            .expect("provider detection must never error");
        assert_eq!(providers.len(), 2);
        assert_eq!(providers[0].kind, ShareProviderKind::Cloudflared);
        assert_eq!(providers[1].kind, ShareProviderKind::TailscaleFunnel);
        for p in providers {
            assert!(!p.name.is_empty());
            assert!(!p.install_hint.is_empty());
        }
    }

    #[tokio::test]
    async fn metering_proxy_counts_requests_and_bytes_bidirectionally_and_shuts_down() {
        let _gate = TEST_ASYNC_GATE.lock().await;
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = upstream_listener.local_addr().unwrap().port();
        let upstream_task = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = upstream_listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    loop {
                        let n = match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        if sock.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });

        let counters = Arc::new(TrafficCounters::default());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (meter_port, proxy_handle) =
            spawn_metering_proxy(target_port, Arc::clone(&counters), shutdown_rx)
                .await
                .expect("metering proxy should bind 127.0.0.1:0");
        assert_ne!(meter_port, 0);

        {
            let mut client = TcpStream::connect(("127.0.0.1", meter_port)).await.unwrap();
            let payload1 = b"hello proxy";
            client.write_all(payload1).await.unwrap();
            let mut reply = [0u8; 11];
            client.read_exact(&mut reply).await.unwrap();
            assert_eq!(&reply, payload1);
            let _ = client.shutdown().await;
        }

        {
            let mut client = TcpStream::connect(("127.0.0.1", meter_port)).await.unwrap();
            let payload2 = b"second-request-bytes";
            client.write_all(payload2).await.unwrap();
            let mut reply = [0u8; 20];
            client.read_exact(&mut reply).await.unwrap();
            assert_eq!(&reply, payload2);
            let _ = client.shutdown().await;
        }

        let mut snapshot = (0, 0, 0);
        for _ in 0..50 {
            snapshot = counters.snapshot();
            if snapshot == (2, 31, 31) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(snapshot, (2, 31, 31));

        shutdown_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(2), proxy_handle)
            .await
            .expect("proxy handle should shut down quickly")
            .unwrap();
        assert_port_closed(
            meter_port,
            "metering port should no longer accept connections after shutdown",
        )
        .await;

        upstream_task.abort();
    }

    #[tokio::test]
    async fn metering_proxy_rejects_port_zero() {
        let counters = Arc::new(TrafficCounters::default());
        let (_tx, rx) = watch::channel(false);
        let err = spawn_metering_proxy(0, counters, rx).await.unwrap_err();
        assert!(err.contains("1 and 65535"));
    }

    #[tokio::test]
    async fn tunnel_manager_stop_and_reap_kill_child_and_close_metering_listener() {
        let _gate = TEST_ASYNC_GATE.lock().await;
        let mgr = Arc::new(TunnelManager::new());

        let t1 = mgr
            .start_with_builder(
                ShareProviderKind::Cloudflared,
                "cid-alpha".to_string(),
                "alpha".to_string(),
                18080,
                Duration::ZERO,
                |_| ("sleep", vec!["30".to_string()]),
            )
            .await
            .expect("start_with_builder with sleep should succeed");
        assert_eq!(t1.status, "starting");
        assert_ne!(t1.meter_port, 0);

        // Transition starting -> active upon URL discovery.
        mgr.record_url_found(&t1.id, "https://alpha-demo.trycloudflare.com".to_string());
        let active = mgr.get_tunnel(&t1.id).unwrap();
        assert_eq!(active.status, "active");
        assert_eq!(
            active.public_url.as_deref(),
            Some("https://alpha-demo.trycloudflare.com")
        );

        let _probe_conn = TcpStream::connect(("127.0.0.1", t1.meter_port))
            .await
            .expect("metering proxy listener should be open while tunnel is active");
        for _ in 0..50 {
            if mgr
                .get_tunnel(&t1.id)
                .is_some_and(|t| t.requests_count >= 1)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        drop(_probe_conn);

        let stopped = mgr.stop_tunnel(&t1.id).await.expect("stop_tunnel succeeds");
        assert_eq!(stopped.status, "stopped");
        assert!(stopped.requests_count >= 1);
        assert_port_closed(t1.meter_port, "metering listener must close on stop_tunnel").await;

        let t2 = mgr
            .start_with_builder(
                ShareProviderKind::TailscaleFunnel,
                "cid-beta".to_string(),
                "beta".to_string(),
                18081,
                Duration::ZERO,
                |_| ("sleep", vec!["30".to_string()]),
            )
            .await
            .expect("second start_with_builder succeeds");
        assert!(TcpStream::connect(("127.0.0.1", t2.meter_port))
            .await
            .is_ok());

        mgr.reap_all();

        let after_reap = mgr.get_tunnel(&t2.id).unwrap();
        assert_eq!(after_reap.status, "stopped");
        assert_port_closed(t2.meter_port, "metering listener must close on reap_all").await;
    }

    #[tokio::test]
    async fn tunnel_manager_rejects_duplicate_active_tunnel_and_missing_stop_id() {
        let _gate = TEST_ASYNC_GATE.lock().await;
        let mgr = Arc::new(TunnelManager::new());
        let t1 = mgr
            .start_with_builder(
                ShareProviderKind::Cloudflared,
                "cid-dup".to_string(),
                "dup-web".to_string(),
                3000,
                Duration::ZERO,
                |_| ("sleep", vec!["30".to_string()]),
            )
            .await
            .unwrap();

        let dup_err = mgr
            .start_with_builder(
                ShareProviderKind::Cloudflared,
                "cid-dup".to_string(),
                "dup-web".to_string(),
                3000,
                Duration::ZERO,
                |_| ("sleep", vec!["30".to_string()]),
            )
            .await
            .unwrap_err();
        assert!(dup_err.contains("already active"));

        let missing_stop = mgr.stop_tunnel("tun-does-not-exist").await.unwrap_err();
        assert!(missing_stop.contains("not found"));

        let _ = mgr.stop_tunnel(&t1.id).await;
    }

    #[test]
    fn share_types_serialize_camel_case_and_reap_when_empty_is_safe() {
        let info = ShareTunnelInfo {
            id: "tun-123".to_string(),
            provider: ShareProviderKind::TailscaleFunnel,
            container_id: "c1".to_string(),
            container_name: "api".to_string(),
            target_port: 8080,
            meter_port: 54321,
            public_url: Some("https://api.tail1.ts.net".to_string()),
            status: "active".to_string(),
            error: None,
            started_at: "2026-12-07T00:00:00Z".to_string(),
            requests_count: 7,
            bytes_in: 1024,
            bytes_out: 2048,
        };
        let json = serde_json::to_string(&info).unwrap();
        assert!(json.contains("\"provider\":\"tailscaleFunnel\""));
        assert!(json.contains("\"containerId\":\"c1\""));
        assert!(json.contains("\"targetPort\":8080"));
        assert!(json.contains("\"meterPort\":54321"));
        assert!(json.contains("\"publicUrl\":\"https://api.tail1.ts.net\""));
        assert!(json.contains("\"requestsCount\":7"));
        assert!(json.contains("\"bytesIn\":1024"));
        assert!(json.contains("\"bytesOut\":2048"));

        reap_all_tunnels();
    }
}
