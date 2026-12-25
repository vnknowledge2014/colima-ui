//! Erlang/OTP-style supervision tree for background daemons in pure safe Rust.
//!
//! Features:
//! - `OneForOne` and `RestForOne` restart strategies.
//! - Panic isolation via `futures_util::FutureExt::catch_unwind(AssertUnwindSafe(...))`.
//! - Jittered exponential backoff bounded by `[base_backoff / 2, max_backoff]`.
//! - Sliding-window max restart intensity that trips flapping children to `Degraded`.
//! - Reverse-order graceful cancellation (`LIFO`) via `tokio_util::sync::CancellationToken`.

use std::any::Any;
use std::collections::VecDeque;
use std::future::Future;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::FutureExt;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

/// Restart scope when a supervised child crashes or exits unexpectedly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RestartStrategy {
    /// Restart only the failing child.
    OneForOne,
    /// Restart the failing child and every active child started after it.
    RestForOne,
}

/// Sliding-window intensity and exponential backoff configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartPolicy {
    pub max_restarts: u32,
    pub window: Duration,
    pub base_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            max_restarts: 5,
            window: Duration::from_secs(60),
            base_backoff: Duration::from_millis(250),
            max_backoff: Duration::from_secs(30),
        }
    }
}

/// Observable lifecycle state of a supervised worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerState {
    Starting,
    Running,
    BackingOff,
    Degraded,
    Stopped,
}

/// Point-in-time health record for one worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerHealth {
    pub name: String,
    pub strategy: RestartStrategy,
    pub state: WorkerState,
    pub restarts: u32,
    pub max_restarts: u32,
    pub last_error: Option<String>,
    pub last_transition_ms: u64,
    pub started_order: u64,
    pub supervised_loop: bool,
}

/// Aggregate snapshot of the entire supervision tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorSnapshot {
    pub shutdown_requested: bool,
    pub total_workers: usize,
    pub running: usize,
    pub backing_off: usize,
    pub degraded: usize,
    pub stopped: usize,
    pub workers: Vec<WorkerHealth>,
}

struct WorkerEntry {
    health: WorkerHealth,
    shutdown_cancel: CancellationToken,
    restart_cancel: CancellationToken,
    restart_gen: u64,
}

struct SupervisorInner {
    next_order: u64,
    shutdown_requested: bool,
    #[cfg(test)]
    shutdown_order: Vec<String>,
    workers: Vec<WorkerEntry>,
}

impl SupervisorInner {
    fn new() -> Self {
        Self {
            next_order: 0,
            shutdown_requested: false,
            #[cfg(test)]
            shutdown_order: Vec::new(),
            workers: Vec::new(),
        }
    }

    fn worker_mut(&mut self, order: u64) -> Option<&mut WorkerEntry> {
        self.workers.iter_mut().find(|w| w.health.started_order == order)
    }

    fn worker(&self, order: u64) -> Option<&WorkerEntry> {
        self.workers.iter().find(|w| w.health.started_order == order)
    }

    fn set_state(&mut self, order: u64, state: WorkerState, last_error: Option<String>) {
        if let Some(entry) = self.worker_mut(order) {
            entry.health.state = state;
            if let Some(err) = last_error {
                entry.health.last_error = Some(err);
            }
            entry.health.last_transition_ms = now_ms();
        }
    }

    fn cascade_downstream(&mut self, failed_order: u64) -> Vec<CancellationToken> {
        let mut to_cancel = Vec::new();
        for entry in &mut self.workers {
            if entry.health.started_order > failed_order
                && matches!(
                    entry.health.state,
                    WorkerState::Starting | WorkerState::Running | WorkerState::BackingOff
                )
            {
                let old = std::mem::replace(&mut entry.restart_cancel, CancellationToken::new());
                entry.restart_gen = entry.restart_gen.saturating_add(1);
                entry.health.state = WorkerState::Starting;
                entry.health.last_transition_ms = now_ms();
                to_cancel.push(old);
            }
        }
        to_cancel
    }

    fn snapshot(&self) -> SupervisorSnapshot {
        let mut running = 0usize;
        let mut backing_off = 0usize;
        let mut degraded = 0usize;
        let mut stopped = 0usize;
        let mut workers = Vec::with_capacity(self.workers.len());
        for entry in &self.workers {
            match entry.health.state {
                WorkerState::Starting | WorkerState::Running => running += 1,
                WorkerState::BackingOff => backing_off += 1,
                WorkerState::Degraded => degraded += 1,
                WorkerState::Stopped => stopped += 1,
            }
            workers.push(entry.health.clone());
        }
        SupervisorSnapshot {
            shutdown_requested: self.shutdown_requested,
            total_workers: workers.len(),
            running,
            backing_off,
            degraded,
            stopped,
            workers,
        }
    }
}

/// Thread-safe Erlang/OTP supervisor managing async workers and external daemons.
#[derive(Clone)]
pub struct Supervisor {
    inner: Arc<Mutex<SupervisorInner>>,
    jitter_counter: Arc<AtomicU64>,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl Supervisor {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SupervisorInner::new())),
            jitter_counter: Arc::new(AtomicU64::new(now_ms())),
        }
    }

    /// Spawn a supervised long-running async worker with panic recovery,
    /// jittered exponential backoff, intensity tripping, and `RestForOne` cascading.
    pub fn spawn_supervised<F, Fut>(
        &self,
        name: impl Into<String>,
        strategy: RestartStrategy,
        policy: RestartPolicy,
        mut factory: F,
    ) where
        F: FnMut() -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let worker_name = name.into();
        let shutdown_cancel = CancellationToken::new();
        let restart_cancel = CancellationToken::new();

        let (order, already_stopped) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let order = guard.next_order;
            guard.next_order = guard.next_order.saturating_add(1);
            let stopped = guard.shutdown_requested;
            guard.workers.push(WorkerEntry {
                health: WorkerHealth {
                    name: worker_name.clone(),
                    strategy,
                    state: if stopped {
                        WorkerState::Stopped
                    } else {
                        WorkerState::Starting
                    },
                    restarts: 0,
                    max_restarts: policy.max_restarts,
                    last_error: None,
                    last_transition_ms: now_ms(),
                    started_order: order,
                    supervised_loop: true,
                },
                shutdown_cancel: shutdown_cancel.clone(),
                restart_cancel,
                restart_gen: 0,
            });
            (order, stopped)
        };

        if already_stopped {
            return;
        }

        let inner = Arc::clone(&self.inner);
        let jitter = Arc::clone(&self.jitter_counter);

        let task = async move {
            let mut restart_times: VecDeque<Instant> = VecDeque::new();

            loop {
                if shutdown_cancel.is_cancelled() {
                    let mut guard = inner.lock().unwrap_or_else(|e| e.into_inner());
                    guard.set_state(order, WorkerState::Stopped, None);
                    break;
                }

                // Synchronize with any cascade restart token issued before we entered the loop.
                let (active_restart_cancel, observed_gen) = {
                    let mut guard = inner.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.shutdown_requested {
                        guard.set_state(order, WorkerState::Stopped, None);
                        break;
                    }
                    let Some(entry) = guard.worker_mut(order) else {
                        break;
                    };
                    entry.health.state = WorkerState::Running;
                    entry.health.last_transition_ms = now_ms();
                    (entry.restart_cancel.clone(), entry.restart_gen)
                };

                let outcome = tokio::select! {
                    biased;
                    _ = shutdown_cancel.cancelled() => {
                        let mut guard = inner.lock().unwrap_or_else(|e| e.into_inner());
                        guard.set_state(order, WorkerState::Stopped, None);
                        break;
                    }
                    _ = active_restart_cancel.cancelled() => {
                        // Upstream RestForOne triggered a clean cascade restart.
                        continue;
                    }
                    res = AssertUnwindSafe(factory()).catch_unwind() => res,
                };

                // Re-check shutdown / cascade before counting this exit as a fault.
                {
                    let mut guard = inner.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.shutdown_requested || shutdown_cancel.is_cancelled() {
                        guard.set_state(order, WorkerState::Stopped, None);
                        break;
                    }
                    if guard.worker(order).is_some_and(|w| w.restart_gen != observed_gen) {
                        continue;
                    }
                }

                let reason = match outcome {
                    Ok(()) => "worker exited unexpectedly".to_string(),
                    Err(payload) => format!("panic: {}", panic_message(payload)),
                };

                let now = Instant::now();
                while let Some(&front) = restart_times.front() {
                    if now.duration_since(front) > policy.window {
                        restart_times.pop_front();
                    } else {
                        break;
                    }
                }
                restart_times.push_back(now);

                let attempt = restart_times.len() as u32;
                if attempt > policy.max_restarts {
                    eprintln!(
                        "[Supervisor] worker '{worker_name}' exceeded max_restarts ({}) in {:?}; marking degraded: {reason}",
                        policy.max_restarts, policy.window
                    );
                    let mut guard = inner.lock().unwrap_or_else(|e| e.into_inner());
                    guard.set_state(order, WorkerState::Degraded, Some(reason));
                    break;
                }

                let seed = jitter.fetch_add(1, Ordering::Relaxed).wrapping_add(order);
                let backoff = compute_backoff(&policy, attempt, seed);
                eprintln!(
                    "[Supervisor] worker '{worker_name}' restarting (attempt {attempt}/{}) in {backoff:?}: {reason}",
                    policy.max_restarts
                );

                let downstream_tokens = {
                    let mut guard = inner.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(entry) = guard.worker_mut(order) {
                        entry.health.restarts = entry.health.restarts.saturating_add(1);
                        entry.health.state = WorkerState::BackingOff;
                        entry.health.last_error = Some(reason);
                        entry.health.last_transition_ms = now_ms();
                    }
                    if strategy == RestartStrategy::RestForOne {
                        guard.cascade_downstream(order)
                    } else {
                        Vec::new()
                    }
                };
                for tok in downstream_tokens {
                    tok.cancel();
                }

                if !backoff.is_zero() {
                    tokio::select! {
                        biased;
                        _ = shutdown_cancel.cancelled() => {
                            let mut guard = inner.lock().unwrap_or_else(|e| e.into_inner());
                            guard.set_state(order, WorkerState::Stopped, None);
                            break;
                        }
                        _ = active_restart_cancel.cancelled() => {
                            continue;
                        }
                        _ = tokio::time::sleep(backoff) => {}
                    }
                }
            }
        };

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            drop(handle.spawn(task));
        } else {
            drop(tauri::async_runtime::spawn(task));
        }
    }

    /// Register and invoke a detached daemon starter under panic protection so it
    /// appears in the supervision tree without re-invoking one-shot spawners in a loop.
    pub fn register_external_daemon<F>(
        &self,
        name: impl Into<String>,
        strategy: RestartStrategy,
        on_start: F,
    ) where
        F: FnOnce() + Send + 'static,
    {
        let worker_name = name.into();
        let shutdown_cancel = CancellationToken::new();

        let (order, already_stopped) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let order = guard.next_order;
            guard.next_order = guard.next_order.saturating_add(1);
            let stopped = guard.shutdown_requested;
            guard.workers.push(WorkerEntry {
                health: WorkerHealth {
                    name: worker_name.clone(),
                    strategy,
                    state: if stopped {
                        WorkerState::Stopped
                    } else {
                        WorkerState::Starting
                    },
                    restarts: 0,
                    max_restarts: 0,
                    last_error: None,
                    last_transition_ms: now_ms(),
                    started_order: order,
                    supervised_loop: false,
                },
                shutdown_cancel,
                restart_cancel: CancellationToken::new(),
                restart_gen: 0,
            });
            (order, stopped)
        };

        if already_stopped {
            return;
        }

        match panic::catch_unwind(AssertUnwindSafe(on_start)) {
            Ok(()) => {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                guard.set_state(order, WorkerState::Running, None);
            }
            Err(payload) => {
                let msg = format!("startup panic: {}", panic_message(payload));
                eprintln!("[Supervisor] external daemon '{worker_name}' {msg}");
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                guard.set_state(order, WorkerState::Degraded, Some(msg));
            }
        }
    }

    /// Perform OTP reverse-order (LIFO) cancellation across every registered worker.
    pub fn shutdown_all(&self) {
        let to_cancel: Vec<CancellationToken> = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.shutdown_requested = true;
            let mut entries: Vec<(u64, String, CancellationToken)> = guard
                .workers
                .iter_mut()
                .map(|w| {
                    w.health.state = WorkerState::Stopped;
                    w.health.last_transition_ms = now_ms();
                    (
                        w.health.started_order,
                        w.health.name.clone(),
                        w.shutdown_cancel.clone(),
                    )
                })
                .collect();
            entries.sort_by_key(|a| std::cmp::Reverse(a.0));
            #[cfg(test)]
            {
                guard.shutdown_order = entries.iter().map(|(_, n, _)| n.clone()).collect();
            }
            entries.into_iter().map(|(_, _, t)| t).collect()
        };

        for token in to_cancel {
            token.cancel();
        }
    }

    pub fn health_snapshot(&self) -> SupervisorSnapshot {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).snapshot()
    }

    #[cfg(test)]
    fn shutdown_order(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .shutdown_order
            .clone()
    }
}

static GLOBAL_SUPERVISOR: LazyLock<Supervisor> = LazyLock::new(Supervisor::new);

pub fn spawn_supervised<F, Fut>(
    name: impl Into<String>,
    strategy: RestartStrategy,
    policy: RestartPolicy,
    factory: F,
) where
    F: FnMut() -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    GLOBAL_SUPERVISOR.spawn_supervised(name, strategy, policy, factory);
}

pub fn register_external_daemon<F>(
    name: impl Into<String>,
    strategy: RestartStrategy,
    on_start: F,
) where
    F: FnOnce() + Send + 'static,
{
    GLOBAL_SUPERVISOR.register_external_daemon(name, strategy, on_start);
}

pub fn shutdown_all() {
    GLOBAL_SUPERVISOR.shutdown_all();
}

pub fn health_snapshot() -> SupervisorSnapshot {
    GLOBAL_SUPERVISOR.health_snapshot()
}

pub fn snapshot_json() -> serde_json::Value {
    serde_json::to_value(health_snapshot()).unwrap_or_else(|_| serde_json::json!({}))
}

fn compute_backoff(policy: &RestartPolicy, attempt: u32, jitter_seed: u64) -> Duration {
    let exp = attempt.saturating_sub(1).min(20);
    let factor = 1u64.checked_shl(exp).unwrap_or(u64::MAX);
    let base_ms = u64::try_from(policy.base_backoff.as_millis()).unwrap_or(u64::MAX);
    let max_ms = u64::try_from(policy.max_backoff.as_millis()).unwrap_or(u64::MAX);
    let raw_ms = base_ms.saturating_mul(factor).min(max_ms);
    if raw_ms == 0 {
        return Duration::ZERO;
    }
    let mut x = jitter_seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    let half = raw_ms / 2;
    let spread = raw_ms - half;
    let jittered = if spread == 0 {
        half
    } else {
        half + (x % (spread + 1))
    };
    Duration::from_millis(jittered.min(max_ms))
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    let raw = if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic (non-string payload)".to_string()
    };
    crate::redact::redact(&raw)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    async fn wait_until<F>(timeout: Duration, mut pred: F)
    where
        F: FnMut() -> bool,
    {
        let deadline = Instant::now() + timeout;
        while !pred() {
            assert!(Instant::now() < deadline, "timed out waiting for condition");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn panic_auto_restarts_and_recovers() {
        let sup = Supervisor::new();
        let runs = Arc::new(AtomicUsize::new(0));
        let recovered = Arc::new(AtomicBool::new(false));

        let runs_c = Arc::clone(&runs);
        let recovered_c = Arc::clone(&recovered);
        sup.spawn_supervised(
            "flaky-worker",
            RestartStrategy::OneForOne,
            RestartPolicy {
                max_restarts: 3,
                window: Duration::from_secs(5),
                base_backoff: Duration::from_millis(10),
                max_backoff: Duration::from_millis(50),
            },
            move || {
                let runs_i = Arc::clone(&runs_c);
                let rec_i = Arc::clone(&recovered_c);
                async move {
                    let n = runs_i.fetch_add(1, Ordering::SeqCst) + 1;
                    if n == 1 {
                        panic!("simulated transient crash");
                    }
                    rec_i.store(true, Ordering::SeqCst);
                    std::future::pending::<()>().await;
                }
            },
        );

        wait_until(Duration::from_secs(2), || recovered.load(Ordering::SeqCst)).await;
        let snap = sup.health_snapshot();
        assert_eq!(snap.total_workers, 1);
        assert_eq!(snap.workers[0].state, WorkerState::Running);
        assert_eq!(snap.workers[0].restarts, 1);
        assert!(
            snap.workers[0]
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("simulated transient crash"))
        );

        sup.shutdown_all();
    }

    #[tokio::test]
    async fn max_restart_intensity_trips_worker_to_degraded() {
        let sup = Supervisor::new();
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_c = Arc::clone(&attempts);

        sup.spawn_supervised(
            "crash-loop",
            RestartStrategy::OneForOne,
            RestartPolicy {
                max_restarts: 2,
                window: Duration::from_secs(5),
                base_backoff: Duration::from_millis(5),
                max_backoff: Duration::from_millis(10),
            },
            move || {
                let a = Arc::clone(&attempts_c);
                async move {
                    a.fetch_add(1, Ordering::SeqCst);
                    panic!("always fails");
                }
            },
        );

        wait_until(Duration::from_secs(2), || {
            sup.health_snapshot()
                .workers
                .first()
                .is_some_and(|w| w.state == WorkerState::Degraded)
        })
        .await;

        let snap = sup.health_snapshot();
        assert_eq!(snap.degraded, 1);
        assert_eq!(snap.workers[0].restarts, 2);
        // Initial launch + 2 restarts = 3 executions before tripping to Degraded.
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn rest_for_one_cascades_downstream_children_only() {
        let sup = Supervisor::new();
        let a_starts = Arc::new(AtomicUsize::new(0));
        let b_starts = Arc::new(AtomicUsize::new(0));
        let c_starts = Arc::new(AtomicUsize::new(0));
        let b_fail = Arc::new(tokio::sync::Notify::new());

        let a_c = Arc::clone(&a_starts);
        sup.spawn_supervised(
            "upstream-a",
            RestartStrategy::OneForOne,
            RestartPolicy::default(),
            move || {
                let a = Arc::clone(&a_c);
                async move {
                    a.fetch_add(1, Ordering::SeqCst);
                    std::future::pending::<()>().await;
                }
            },
        );

        let b_c = Arc::clone(&b_starts);
        let b_fail_c = Arc::clone(&b_fail);
        sup.spawn_supervised(
            "middle-b",
            RestartStrategy::RestForOne,
            RestartPolicy {
                max_restarts: 3,
                window: Duration::from_secs(5),
                base_backoff: Duration::from_millis(10),
                max_backoff: Duration::from_millis(20),
            },
            move || {
                let b = Arc::clone(&b_c);
                let notify = Arc::clone(&b_fail_c);
                async move {
                    let n = b.fetch_add(1, Ordering::SeqCst) + 1;
                    if n == 1 {
                        notify.notified().await;
                        panic!("middle-b crashed");
                    }
                    std::future::pending::<()>().await;
                }
            },
        );

        let c_c = Arc::clone(&c_starts);
        sup.spawn_supervised(
            "downstream-c",
            RestartStrategy::OneForOne,
            RestartPolicy::default(),
            move || {
                let c = Arc::clone(&c_c);
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    std::future::pending::<()>().await;
                }
            },
        );

        wait_until(Duration::from_secs(2), || {
            a_starts.load(Ordering::SeqCst) == 1
                && b_starts.load(Ordering::SeqCst) == 1
                && c_starts.load(Ordering::SeqCst) == 1
        })
        .await;

        b_fail.notify_one();

        wait_until(Duration::from_secs(2), || {
            b_starts.load(Ordering::SeqCst) == 2 && c_starts.load(Ordering::SeqCst) == 2
        })
        .await;

        assert_eq!(a_starts.load(Ordering::SeqCst), 1, "upstream must not restart");
        let snap = sup.health_snapshot();
        assert_eq!(snap.workers[0].restarts, 0);
        assert_eq!(snap.workers[1].restarts, 1);
        assert_eq!(snap.workers[2].restarts, 0, "cascade restart must not penalize downstream");

        sup.shutdown_all();
    }

    #[tokio::test]
    async fn shutdown_all_cancels_in_reverse_startup_order() {
        let sup = Supervisor::new();
        let active = Arc::new(AtomicUsize::new(0));

        for name in ["alpha", "beta", "gamma"] {
            let act = Arc::clone(&active);
            sup.spawn_supervised(
                name,
                RestartStrategy::OneForOne,
                RestartPolicy::default(),
                move || {
                    let act = Arc::clone(&act);
                    async move {
                        act.fetch_add(1, Ordering::SeqCst);
                        struct Dec(Arc<AtomicUsize>);
                        impl Drop for Dec {
                            fn drop(&mut self) {
                                self.0.fetch_sub(1, Ordering::SeqCst);
                            }
                        }
                        let _guard = Dec(act);
                        std::future::pending::<()>().await;
                    }
                },
            );
        }

        wait_until(Duration::from_secs(2), || active.load(Ordering::SeqCst) == 3).await;

        sup.shutdown_all();
        assert_eq!(sup.shutdown_order(), vec!["gamma", "beta", "alpha"]);

        wait_until(Duration::from_secs(2), || active.load(Ordering::SeqCst) == 0).await;
        let snap = sup.health_snapshot();
        assert!(snap.shutdown_requested);
        assert_eq!(snap.stopped, 3);
        assert_eq!(snap.running, 0);
    }

    #[test]
    fn external_daemon_catches_startup_panic() {
        let sup = Supervisor::new();
        sup.register_external_daemon("ok-daemon", RestartStrategy::OneForOne, || {});
        sup.register_external_daemon("bad-daemon", RestartStrategy::OneForOne, || {
            panic!("boom on init");
        });

        let snap = sup.health_snapshot();
        assert_eq!(snap.total_workers, 2);
        assert_eq!(snap.workers[0].state, WorkerState::Running);
        assert!(!snap.workers[0].supervised_loop);
        assert_eq!(snap.workers[1].state, WorkerState::Degraded);
        assert!(
            snap.workers[1]
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("boom on init"))
        );
    }
}
