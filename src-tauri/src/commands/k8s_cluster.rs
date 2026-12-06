//! Kubernetes commands scoped to the cluster itself — contexts, nodes, events,
//! port forwards, and the health/benchmark reports.
//!
//! Like [`crate::commands::k8s_resources`], these existed only as HTTP routes,
//! so they worked in browser mode and failed in the desktop app.
//!
//! `cluster_health_report` and `run_benchmark` are `pub` and deliberately not
//! `#[tauri::command]`: `routes/k8s.rs` calls them too. They are long enough
//! that a second copy would drift, which is the same failure that produced the
//! duplicated `.ai-panel` CSS.

use crate::error::ColimaError;
use crate::helpers::{run_blocking, run_cmd, PORT_FORWARDS};
use crate::validation::is_valid_k8s_name;

// ===== Contexts =====
//
// Context names are NOT validated. Unlike a namespace or a pod, a kubeconfig
// context can legitimately contain `/`, `:` and `@` — an EKS context is a full
// ARN. `is_valid_k8s_name` would reject those and lock those users out. The
// value is an argv element, never shell input, so there is nothing to escape.

#[tauri::command]
pub async fn k8s_contexts() -> Result<String, ColimaError> {
    run_blocking(|| run_cmd("kubectl", &["config", "get-contexts", "-o", "name"]))
        .await
        .map_err(ColimaError::from)
}

#[tauri::command]
pub async fn k8s_current_context() -> Result<String, ColimaError> {
    run_blocking(|| run_cmd("kubectl", &["config", "current-context"]))
        .await
        .map_err(ColimaError::from)
}

#[tauri::command]
pub async fn k8s_set_context(context: String) -> Result<String, ColimaError> {
    async move {
        if context.is_empty() || context.starts_with('-') {
            return Err("Invalid context name".to_string());
        }
        run_blocking(move || run_cmd("kubectl", &["config", "use-context", &context])).await
    }
    .await
    .map_err(ColimaError::from)
}

// ===== Nodes and events =====

#[tauri::command]
pub async fn k8s_nodes_json() -> Result<String, ColimaError> {
    run_blocking(|| run_cmd("kubectl", &["get", "nodes", "-o", "json"]))
        .await
        .map_err(ColimaError::from)
}

#[tauri::command]
pub async fn k8s_events_json(namespace: String) -> Result<String, ColimaError> {
    async move {
        if !namespace.is_empty() && namespace != "all" && !is_valid_k8s_name(&namespace) {
            return Err(format!("Invalid namespace: {namespace}"));
        }
        run_blocking(move || {
            if namespace.is_empty() || namespace == "all" {
                run_cmd(
                    "kubectl",
                    &[
                        "get",
                        "events",
                        "-o",
                        "json",
                        "--sort-by=.metadata.creationTimestamp",
                        "--all-namespaces",
                    ],
                )
            } else {
                run_cmd(
                    "kubectl",
                    &["get", "events", "-o", "json", "-n", &namespace],
                )
            }
        })
        .await
    }
    .await
    .map_err(ColimaError::from)
}

/// Cordon, uncordon or drain a node.
///
/// The action is matched against a closed set rather than interpolated, so an
/// unknown value fails here instead of becoming an unintended kubectl verb.
#[tauri::command]
pub async fn k8s_node_action(name: String, action: String) -> Result<String, ColimaError> {
    async move {
        if !is_valid_k8s_name(&name) {
            return Err(format!("Invalid node name: {name}"));
        }
        run_blocking(move || match action.as_str() {
            "cordon" => run_cmd("kubectl", &["cordon", &name]),
            "uncordon" => run_cmd("kubectl", &["uncordon", &name]),
            "drain" => run_cmd(
                "kubectl",
                &[
                    "drain",
                    &name,
                    "--ignore-daemonsets",
                    "--delete-emptydir-data",
                    "--force",
                ],
            ),
            _ => Err(format!("Unknown action: {action}")),
        })
        .await
    }
    .await
    .map_err(ColimaError::from)
}

// ===== Port forwards =====

#[tauri::command]
pub async fn k8s_pf_list() -> Result<String, ColimaError> {
    run_blocking(|| {
        let fwds = PORT_FORWARDS.lock().map_err(|e| format!("{e}"))?;
        Ok(fwds
            .iter()
            .map(|(port, pid)| format!("{port}:{pid}"))
            .collect::<Vec<_>>()
            .join("\n"))
    })
    .await
    .map_err(ColimaError::from)
}

#[tauri::command]
pub async fn k8s_pf_start(
    namespace: String,
    name: String,
    local_port: u32,
    remote_port: u32,
    resource_type: String,
) -> Result<String, ColimaError> {
    async move {
        if !is_valid_k8s_name(&namespace) {
            return Err(format!("Invalid namespace: {namespace}"));
        }
        if !is_valid_k8s_name(&name) {
            return Err(format!("Invalid resource name: {name}"));
        }
        if !is_valid_k8s_name(&resource_type) {
            return Err(format!("Invalid resource type: {resource_type}"));
        }
        run_blocking(move || {
            use std::process::{Command, Stdio};

            let target = format!("{resource_type}/{name}");
            let ports = format!("{local_port}:{remote_port}");

            // Output is discarded: kubectl port-forward writes a line per
            // connection, and nothing reads it. Left on a pipe it would fill
            // the buffer and block the forward.
            let mut cmd = Command::new(crate::path_util::resolve_binary("kubectl"));
            crate::path_util::apply_path_to_cmd(&mut cmd);
            let child = cmd
                .args(["port-forward", "-n", &namespace, &target, &ports])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("Failed to start port-forward: {e}"))?;

            if let Ok(mut fwds) = PORT_FORWARDS.lock() {
                fwds.insert(local_port.to_string(), child.id());
            }
            Ok(format!(
                "Port forward started: localhost:{local_port} → {ports}"
            ))
        })
        .await
    }
    .await
    .map_err(ColimaError::from)
}

/// Strict `lsof` argv that selects ONLY `kubectl` processes in `TCP:LISTEN`
/// state on `local_port`. `-a` forces logical AND across all filters so host
/// services (including ColimaUI itself on port 11420) are never matched.
pub(crate) fn kubectl_pf_lsof_args(local_port: u32) -> [String; 6] {
    [
        "-a".to_string(),
        "-c".to_string(),
        "kubectl".to_string(),
        format!("-iTCP:{local_port}"),
        "-sTCP:LISTEN".to_string(),
        "-t".to_string(),
    ]
}

/// Stop a tracked `kubectl port-forward` on `local_port`, falling back to a
/// strictly-scoped `lsof` lookup if the app restarted while the forward lived.
pub(crate) fn stop_kubectl_port_forward_on_port(local_port: u32) -> String {
    if let Ok(mut fwds) = PORT_FORWARDS.lock() {
        if let Some(pid) = fwds.remove(&local_port.to_string()) {
            #[cfg(unix)]
            if pid > 0 && pid != std::process::id() {
                unsafe {
                    libc::kill(pid as i32, libc::SIGTERM);
                }
            }
            return format!("Port forward on {local_port} stopped");
        }
    }

    // Not in the registry — the app restarted while the forward survived.
    // Restrict strictly to `kubectl` listening on TCP `local_port`.
    let lsof_args = kubectl_pf_lsof_args(local_port);
    let mut cmd = std::process::Command::new(crate::path_util::resolve_binary("lsof"));
    crate::path_util::apply_path_to_cmd(&mut cmd);
    if let Ok(output) = cmd.args(&lsof_args).output() {
        let self_pid = std::process::id() as i32;
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            match line.trim().parse::<i32>() {
                Ok(pid) if pid > 0 && pid != self_pid => {
                    #[cfg(unix)]
                    unsafe {
                        libc::kill(pid, libc::SIGTERM);
                    }
                }
                _ => {}
            }
        }
    }
    format!("Port forward on {local_port} stopped")
}

#[tauri::command]
pub async fn k8s_pf_stop(local_port: u32) -> Result<String, ColimaError> {
    run_blocking(move || Ok(stop_kubectl_port_forward_on_port(local_port)))
        .await
        .map_err(ColimaError::from)
}

// ===== Reports =====

#[tauri::command]
pub async fn k8s_cluster_health() -> Result<String, ColimaError> {
    run_blocking(cluster_health_report)
        .await
        .map_err(ColimaError::from)
}

#[tauri::command]
pub async fn k8s_benchmark(
    url: String,
    concurrency: u32,
    requests: u32,
    method: String,
) -> Result<String, ColimaError> {
    run_benchmark(url, concurrency, requests, method)
        .await
        .map_err(ColimaError::from)
}

/// Score a cluster out of 100 and list what dragged it down.
///
/// Each `kubectl` call is `unwrap_or_default()`ed on purpose: a cluster missing
/// PVCs, or an RBAC that forbids listing events, should still produce a report
/// from whatever else is readable rather than failing outright.
pub fn cluster_health_report() -> Result<String, String> {
    let pods_raw = run_cmd(
        "kubectl",
        &["get", "pods", "--all-namespaces", "-o", "json"],
    )
    .unwrap_or_default();
    let deploys_raw = run_cmd(
        "kubectl",
        &["get", "deployments", "--all-namespaces", "-o", "json"],
    )
    .unwrap_or_default();
    let pvcs_raw = run_cmd("kubectl", &["get", "pvc", "--all-namespaces", "-o", "json"])
        .unwrap_or_default();
    let events_raw = run_cmd(
        "kubectl",
        &[
            "get",
            "events",
            "--all-namespaces",
            "--field-selector=type=Warning",
            "-o",
            "json",
        ],
    )
    .unwrap_or_default();
    let nodes_raw = run_cmd("kubectl", &["get", "nodes", "-o", "json"]).unwrap_or_default();

    let mut issues: Vec<serde_json::Value> = Vec::new();
    let mut score: u32 = 100;

    if let Ok(pods) = serde_json::from_str::<serde_json::Value>(&pods_raw) {
        if let Some(items) = pods["items"].as_array() {
            let total_pods = items.len();
            let mut unhealthy = 0u32;
            for pod in items {
                let phase = pod["status"]["phase"].as_str().unwrap_or("");
                let name = pod["metadata"]["name"].as_str().unwrap_or("");
                let ns = pod["metadata"]["namespace"].as_str().unwrap_or("");

                if phase == "Failed" || phase == "Unknown" {
                    unhealthy += 1;
                    issues.push(serde_json::json!({
                        "severity": "error",
                        "category": "Pod",
                        "resource": format!("{ns}/{name}"),
                        "message": format!("Pod is in {phase} phase")
                    }));
                } else if phase == "Pending" {
                    unhealthy += 1;
                    issues.push(serde_json::json!({
                        "severity": "warning",
                        "category": "Pod",
                        "resource": format!("{ns}/{name}"),
                        "message": "Pod is pending"
                    }));
                }

                if let Some(statuses) = pod["status"]["containerStatuses"].as_array() {
                    for cs in statuses {
                        let restarts = cs["restartCount"].as_u64().unwrap_or(0);
                        let ready = cs["ready"].as_bool().unwrap_or(false);
                        let cname = cs["name"].as_str().unwrap_or("");
                        if restarts > 5 {
                            issues.push(serde_json::json!({
                                "severity": "warning",
                                "category": "Pod",
                                "resource": format!("{ns}/{name}"),
                                "message": format!("Container {cname} has {restarts} restarts")
                            }));
                        }
                        if !ready {
                            issues.push(serde_json::json!({
                                "severity": "warning",
                                "category": "Pod",
                                "resource": format!("{ns}/{name}"),
                                "message": format!("Container {cname} is not ready")
                            }));
                        }
                        if let Some(waiting) = cs["state"]["waiting"]["reason"].as_str() {
                            if waiting == "CrashLoopBackOff"
                                || waiting == "ImagePullBackOff"
                                || waiting == "ErrImagePull"
                            {
                                issues.push(serde_json::json!({
                                    "severity": "error",
                                    "category": "Pod",
                                    "resource": format!("{ns}/{name}"),
                                    "message": format!("Container {cname} in {waiting}")
                                }));
                            }
                        }
                    }
                }
            }
            if unhealthy > 0 {
                score = score.saturating_sub(unhealthy * 5);
            }
            issues.push(serde_json::json!({
                "severity": "info",
                "category": "Summary",
                "resource": "Pods",
                "message": format!("{total_pods} total, {unhealthy} unhealthy")
            }));
        }
    }

    if let Ok(deploys) = serde_json::from_str::<serde_json::Value>(&deploys_raw) {
        if let Some(items) = deploys["items"].as_array() {
            for dep in items {
                let name = dep["metadata"]["name"].as_str().unwrap_or("");
                let ns = dep["metadata"]["namespace"].as_str().unwrap_or("");
                let desired = dep["spec"]["replicas"].as_u64().unwrap_or(0);
                let ready = dep["status"]["readyReplicas"].as_u64().unwrap_or(0);
                let available = dep["status"]["availableReplicas"].as_u64().unwrap_or(0);
                if ready < desired {
                    score = score.saturating_sub(3);
                    issues.push(serde_json::json!({
                        "severity": "warning",
                        "category": "Deployment",
                        "resource": format!("{ns}/{name}"),
                        "message": format!("Only {ready}/{desired} replicas ready")
                    }));
                }
                if available < desired {
                    issues.push(serde_json::json!({
                        "severity": "warning",
                        "category": "Deployment",
                        "resource": format!("{ns}/{name}"),
                        "message": format!("Only {available}/{desired} replicas available")
                    }));
                }
            }
        }
    }

    if let Ok(pvcs) = serde_json::from_str::<serde_json::Value>(&pvcs_raw) {
        if let Some(items) = pvcs["items"].as_array() {
            for pvc in items {
                let name = pvc["metadata"]["name"].as_str().unwrap_or("");
                let ns = pvc["metadata"]["namespace"].as_str().unwrap_or("");
                let phase = pvc["status"]["phase"].as_str().unwrap_or("");
                if phase != "Bound" {
                    score = score.saturating_sub(5);
                    issues.push(serde_json::json!({
                        "severity": "error",
                        "category": "PVC",
                        "resource": format!("{ns}/{name}"),
                        "message": format!("PVC is {phase}")
                    }));
                }
            }
        }
    }

    if let Ok(nodes) = serde_json::from_str::<serde_json::Value>(&nodes_raw) {
        if let Some(items) = nodes["items"].as_array() {
            for node in items {
                let name = node["metadata"]["name"].as_str().unwrap_or("");
                if let Some(conds) = node["status"]["conditions"].as_array() {
                    for cond in conds {
                        let ctype = cond["type"].as_str().unwrap_or("");
                        let status = cond["status"].as_str().unwrap_or("");
                        if ctype == "Ready" && status != "True" {
                            score = score.saturating_sub(15);
                            issues.push(serde_json::json!({
                                "severity": "error",
                                "category": "Node",
                                "resource": name,
                                "message": "Node is NotReady"
                            }));
                        }
                        if (ctype == "MemoryPressure"
                            || ctype == "DiskPressure"
                            || ctype == "PIDPressure")
                            && status == "True"
                        {
                            score = score.saturating_sub(10);
                            issues.push(serde_json::json!({
                                "severity": "error",
                                "category": "Node",
                                "resource": name,
                                "message": format!("{ctype} detected")
                            }));
                        }
                    }
                }
                if node["spec"]["unschedulable"].as_bool().unwrap_or(false) {
                    issues.push(serde_json::json!({
                        "severity": "warning",
                        "category": "Node",
                        "resource": name,
                        "message": "Node is cordoned (unschedulable)"
                    }));
                }
            }
        }
    }

    if let Ok(events) = serde_json::from_str::<serde_json::Value>(&events_raw) {
        if let Some(items) = events["items"].as_array() {
            let warning_count = items.len();
            if warning_count > 0 {
                score = score.saturating_sub(std::cmp::min(warning_count as u32, 10));
                for evt in items.iter().rev().take(5) {
                    let reason = evt["reason"].as_str().unwrap_or("");
                    let msg = evt["message"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(120)
                        .collect::<String>();
                    let obj = format!(
                        "{}/{}",
                        evt["involvedObject"]["kind"].as_str().unwrap_or(""),
                        evt["involvedObject"]["name"].as_str().unwrap_or("")
                    );
                    issues.push(serde_json::json!({
                        "severity": "warning",
                        "category": "Event",
                        "resource": obj,
                        "message": format!("{reason}: {msg}")
                    }));
                }
                issues.push(serde_json::json!({
                    "severity": "info",
                    "category": "Summary",
                    "resource": "Events",
                    "message": format!("{warning_count} warning events")
                }));
            }
        }
    }

    Ok(serde_json::json!({
        "score": score,
        "grade": grade_for(score),
        "issues": issues
    })
    .to_string())
}

fn grade_for(score: u32) -> &'static str {
    match score {
        90..=u32::MAX => "A",
        75..=89 => "B",
        60..=74 => "C",
        40..=59 => "D",
        _ => "F",
    }
}

static BENCHMARK_ACTIVE_GUARD: std::sync::LazyLock<tokio::sync::Semaphore> =
    std::sync::LazyLock::new(|| tokio::sync::Semaphore::new(1));

/// Restrict HTTP benchmarks to local/cluster targets (loopback, `.local`, `.localhost`,
/// `.svc`, `.cluster.local`, or RFC1918 cluster IPs) while blocking cloud metadata
/// (`169.254.0.0/16`), ColimaUI's own API ports (`11420..=11429`), and external internet hosts.
pub(crate) fn validate_benchmark_url(raw: &str) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(raw.trim())
        .map_err(|e| format!("Invalid benchmark URL: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => return Err(format!("Unsupported URL scheme '{other}'; use http:// or https://")),
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "Benchmark URL is missing a host".to_string())?
        .trim_matches(|c| c == '[' || c == ']')
        .to_lowercase();
    let port = parsed.port_or_known_default().unwrap_or(80);

    let is_loopback_name = host == "localhost" || host.ends_with(".localhost");
    let is_cluster_name =
        host.ends_with(".local") || host.ends_with(".svc") || host.ends_with(".cluster.local");

    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(v4) => {
                if v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast() || v4.is_multicast() {
                    return Err("Benchmarking link-local or metadata IPs is not permitted".to_string());
                }
                if v4.is_loopback() && (11420..=11429).contains(&port) {
                    return Err("Benchmarking ColimaUI's internal API port is not permitted".to_string());
                }
                if !(v4.is_loopback() || v4.is_private()) {
                    return Err("Benchmarking external public IP addresses is not permitted; target a local or cluster service".to_string());
                }
            }
            std::net::IpAddr::V6(v6) => {
                if let Some(v4) = v6.to_ipv4_mapped() {
                    if v4.is_link_local() || !(v4.is_loopback() || v4.is_private()) {
                        return Err("Benchmarking non-local IPv4-mapped IPv6 addresses is not permitted".to_string());
                    }
                    if v4.is_loopback() && (11420..=11429).contains(&port) {
                        return Err("Benchmarking ColimaUI's internal API port is not permitted".to_string());
                    }
                } else {
                    let is_ula = (v6.segments()[0] & 0xfe00) == 0xfc00;
                    if v6.is_loopback() && (11420..=11429).contains(&port) {
                        return Err("Benchmarking ColimaUI's internal API port is not permitted".to_string());
                    }
                    if !(v6.is_loopback() || is_ula) {
                        return Err("Benchmarking external public IPv6 addresses is not permitted".to_string());
                    }
                }
            }
        }
    } else if is_loopback_name {
        if (11420..=11429).contains(&port) {
            return Err("Benchmarking ColimaUI's internal API port is not permitted".to_string());
        }
    } else if !is_cluster_name {
        return Err(
            "Benchmarking external domains is not permitted; target localhost, a private cluster IP, or a .local/.svc/.cluster.local service"
                .to_string(),
        );
    }

    Ok(parsed)
}

/// Fire `requests` HTTP requests at `url`, `concurrency` at a time, and report
/// latency percentiles.
pub async fn run_benchmark(
    url: String,
    concurrency: u32,
    requests: u32,
    method: String,
) -> Result<String, String> {
    let _active_permit = BENCHMARK_ACTIVE_GUARD
        .try_acquire()
        .map_err(|_| "Another benchmark is already running".to_string())?;
    let validated = validate_benchmark_url(&url)?;
    let url = validated.to_string();

    // Clamped so a mistyped field cannot turn into a self-inflicted DoS.
    let concurrency = concurrency.clamp(1, 50);
    let total = requests.clamp(1, 2_000);
    let method = if method.is_empty() {
        "GET".to_string()
    } else {
        method.to_uppercase()
    };
    if method != "GET" && method != "HEAD" {
        return Err("Only GET and HEAD methods are permitted for benchmarking".to_string());
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default();

    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(concurrency as usize));
    let latencies = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::<u128>::with_capacity(
        total as usize,
    )));
    let successes = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let failures = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));

    let start = std::time::Instant::now();
    let mut handles = Vec::new();

    for _ in 0..total {
        let permit = semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| format!("Benchmark semaphore closed: {e}"))?;
        let c = client.clone();
        let u = url.clone();
        let m = method.clone();
        let lats = latencies.clone();
        let succ = successes.clone();
        let fail = failures.clone();

        handles.push(tokio::spawn(async move {
            let req_start = std::time::Instant::now();
            let result = match m.as_str() {
                "HEAD" => c.head(&u).send().await,
                _ => c.get(&u).send().await,
            };
            let elapsed = req_start.elapsed().as_millis();
            match result {
                Ok(resp) if resp.status().is_success() || resp.status().is_redirection() => {
                    succ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                _ => {
                    fail.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
            lats.lock().await.push(elapsed);
            drop(permit);
        }));
    }

    for h in handles {
        let _ = h.await;
    }

    let total_time = start.elapsed().as_millis();
    let mut lats = latencies.lock().await;
    lats.sort_unstable();

    let count = lats.len();
    let pct = |p: usize| -> u128 {
        if count == 0 {
            0
        } else {
            // Index from the last element so p100 cannot run off the end.
            lats[((count - 1) * p) / 100]
        }
    };
    let avg = if count > 0 {
        lats.iter().sum::<u128>() / count as u128
    } else {
        0
    };
    let rps = if total_time > 0 {
        count as f64 / total_time as f64 * 1000.0
    } else {
        0.0
    };

    Ok(serde_json::json!({
        "total_requests": total,
        "success": successes.load(std::sync::atomic::Ordering::Relaxed),
        "failed": failures.load(std::sync::atomic::Ordering::Relaxed),
        "total_time_ms": total_time,
        "avg_latency_ms": avg,
        "min_latency_ms": lats.first().copied().unwrap_or(0),
        "max_latency_ms": lats.last().copied().unwrap_or(0),
        "p50_ms": pct(50),
        "p95_ms": pct(95),
        "p99_ms": pct(99),
        "requests_per_sec": format!("{rps:.1}"),
        "concurrency": concurrency,
        "method": method,
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grades_span_the_whole_range() {
        assert_eq!(grade_for(100), "A");
        assert_eq!(grade_for(90), "A");
        assert_eq!(grade_for(89), "B");
        assert_eq!(grade_for(60), "C");
        assert_eq!(grade_for(40), "D");
        assert_eq!(grade_for(0), "F");
    }

    #[test]
    fn benchmark_url_allows_local_and_cluster_but_blocks_metadata_api_and_public() {
        assert!(validate_benchmark_url("http://localhost:8080/health").is_ok());
        assert!(validate_benchmark_url("http://127.0.0.1:3000/api").is_ok());
        assert!(validate_benchmark_url("http://10.43.0.10:80/").is_ok());
        assert!(validate_benchmark_url("http://web.default.svc/").is_ok());

        for bad in [
            "http://169.254.169.254/latest/meta-data/",
            "http://[::ffff:169.254.169.254]/",
            "http://127.0.0.1:11420/api/settings",
            "http://localhost:11425/api/health",
            "https://example.com/",
            "https://8.8.8.8/",
            "file:///etc/passwd",
        ] {
            assert!(
                validate_benchmark_url(bad).is_err(),
                "must reject benchmark target: {bad}"
            );
        }
    }

    #[tokio::test]
    async fn benchmark_rejects_non_http_urls() {
        let e = run_benchmark("file:///etc/passwd".into(), 1, 1, "GET".into())
            .await
            .unwrap_err();
        assert!(e.contains("http://"), "unexpected error: {e}");
    }

    #[test]
    fn pf_lsof_args_strictly_scope_to_kubectl_listen() {
        let args = kubectl_pf_lsof_args(11420);
        assert_eq!(
            args,
            [
                "-a",
                "-c",
                "kubectl",
                "-iTCP:11420",
                "-sTCP:LISTEN",
                "-t",
            ]
        );
    }

    #[test]
    fn stop_pf_fallback_never_kills_non_kubectl_listener() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let port = listener.local_addr().unwrap().port() as u32;
        let msg = stop_kubectl_port_forward_on_port(port);
        assert!(msg.contains(&port.to_string()));
        // If lsof lacked `-a -c kubectl`, this test process itself would have received SIGTERM.
        drop(listener);
    }
}
