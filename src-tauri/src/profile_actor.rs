//! Per-profile OTP GenServer actor ensuring strict FIFO serialization of
//! Colima lifecycle operations on the same profile while keeping distinct
//! profiles fully parallel.

use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use futures_util::FutureExt;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

use crate::error::ColimaError;

/// Bounded per-profile mailbox depth providing explicit backpressure.
const MAILBOX_CAPACITY: usize = 32;

/// Strict lifecycle state machine tracked by each profile actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProfileLifecycle {
    Idle,
    Starting,
    Running,
    SwitchingMode,
    Stopping,
    Configuring,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileActorState {
    pub profile: String,
    pub lifecycle: ProfileLifecycle,
    pub active_op: Option<String>,
    pub queued: usize,
    pub completed_ops: u64,
    pub failed_ops: u64,
    pub last_error: Option<String>,
    pub last_transition_ms: u64,
}

type BoxedJob =
    Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> + Send + 'static>;

struct ProfileEnvelope {
    op_name: String,
    target_lifecycle: ProfileLifecycle,
    run: BoxedJob,
}

struct ActorMeta {
    lifecycle: ProfileLifecycle,
    active_op: Option<String>,
    completed_ops: u64,
    failed_ops: u64,
    last_error: Option<String>,
    last_transition_ms: u64,
}

struct ProfileHandle {
    tx: mpsc::Sender<ProfileEnvelope>,
    queued: Arc<AtomicUsize>,
    meta: Arc<Mutex<ActorMeta>>,
}

struct ProfileRegistry {
    actors: Mutex<HashMap<String, ProfileHandle>>,
}

impl ProfileRegistry {
    fn new() -> Self {
        Self {
            actors: Mutex::new(HashMap::new()),
        }
    }

    fn get_or_spawn(&self, profile: &str) -> ProfileHandle {
        let mut guard = self.actors.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.get(profile).filter(|e| !e.tx.is_closed()) {
            return ProfileHandle {
                tx: existing.tx.clone(),
                queued: Arc::clone(&existing.queued),
                meta: Arc::clone(&existing.meta),
            };
        }

        let (tx, mut rx) = mpsc::channel::<ProfileEnvelope>(MAILBOX_CAPACITY);
        let queued = Arc::new(AtomicUsize::new(0));
        let meta = Arc::new(Mutex::new(ActorMeta {
            lifecycle: ProfileLifecycle::Idle,
            active_op: None,
            completed_ops: 0,
            failed_ops: 0,
            last_error: None,
            last_transition_ms: now_ms(),
        }));

        let queued_bg = Arc::clone(&queued);
        let meta_bg = Arc::clone(&meta);
        let actor_task = async move {
            while let Some(envelope) = rx.recv().await {
                queued_bg.fetch_sub(1, Ordering::AcqRel);
                let prev_lifecycle = {
                    let mut m = meta_bg.lock().unwrap_or_else(|e| e.into_inner());
                    let prev = m.lifecycle;
                    m.lifecycle = envelope.target_lifecycle;
                    m.active_op = Some(envelope.op_name);
                    m.last_transition_ms = now_ms();
                    prev
                };

                let res = AssertUnwindSafe((envelope.run)()).catch_unwind().await;

                let mut m = meta_bg.lock().unwrap_or_else(|e| e.into_inner());
                m.active_op = None;
                m.last_transition_ms = now_ms();
                match res {
                    Ok(Ok(())) => {
                        m.completed_ops = m.completed_ops.saturating_add(1);
                        m.last_error = None;
                        m.lifecycle = match envelope.target_lifecycle {
                            ProfileLifecycle::Stopping => ProfileLifecycle::Idle,
                            ProfileLifecycle::Idle => ProfileLifecycle::Idle,
                            ProfileLifecycle::Starting
                            | ProfileLifecycle::Running
                            | ProfileLifecycle::SwitchingMode
                            | ProfileLifecycle::Configuring => ProfileLifecycle::Running,
                        };
                    }
                    Ok(Err(err)) => {
                        m.failed_ops = m.failed_ops.saturating_add(1);
                        m.last_error = Some(crate::redact::redact(&err));
                        m.lifecycle = prev_lifecycle;
                    }
                    Err(payload) => {
                        let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                            (*s).to_string()
                        } else if let Some(s) = payload.downcast_ref::<String>() {
                            s.clone()
                        } else {
                            "profile actor panic".to_string()
                        };
                        m.failed_ops = m.failed_ops.saturating_add(1);
                        m.last_error = Some(crate::redact::redact(&msg));
                        m.lifecycle = prev_lifecycle;
                    }
                }
            }
        };

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            drop(handle.spawn(actor_task));
        } else {
            drop(tauri::async_runtime::spawn(actor_task));
        }

        let clone_out = ProfileHandle {
            tx: tx.clone(),
            queued: Arc::clone(&queued),
            meta: Arc::clone(&meta),
        };
        guard.insert(profile.to_string(), ProfileHandle { tx, queued, meta });
        clone_out
    }

    async fn run_serialized<F, Fut, T>(
        &self,
        profile: &str,
        op_name: &str,
        f: F,
    ) -> Result<T, ColimaError>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, ColimaError>> + Send + 'static,
        T: Send + 'static,
    {
        let normalized = normalize_profile(profile);
        let handle = self.get_or_spawn(&normalized);
        let (reply_tx, reply_rx) = oneshot::channel::<Result<T, ColimaError>>();

        let job: BoxedJob = Box::new(move || {
            Box::pin(async move {
                let result = f().await;
                let outcome = match &result {
                    Ok(_) => Ok(()),
                    Err(e) => Err(e.detail.clone()),
                };
                let _ = reply_tx.send(result);
                outcome
            })
        });

        let envelope = ProfileEnvelope {
            op_name: op_name.to_string(),
            target_lifecycle: classify_lifecycle(op_name),
            run: job,
        };

        handle.queued.fetch_add(1, Ordering::AcqRel);
        if let Err(err) = handle.tx.try_send(envelope) {
            handle.queued.fetch_sub(1, Ordering::AcqRel);
            return Err(match err {
                mpsc::error::TrySendError::Full(_) => ColimaError::command_failed(format!(
                    "Profile '{normalized}' mailbox is full (limit {MAILBOX_CAPACITY})"
                )),
                mpsc::error::TrySendError::Closed(_) => ColimaError::internal(format!(
                    "Profile '{normalized}' actor mailbox closed unexpectedly"
                )),
            });
        }

        reply_rx.await.unwrap_or_else(|_| {
            Err(ColimaError::internal(format!(
                "Profile '{normalized}' operation '{op_name}' aborted unexpectedly"
            )))
        })
    }

    fn snapshot(&self) -> Vec<ProfileActorState> {
        let guard = self.actors.lock().unwrap_or_else(|e| e.into_inner());
        let mut states: Vec<ProfileActorState> = guard
            .iter()
            .map(|(profile, handle)| {
                let m = handle.meta.lock().unwrap_or_else(|e| e.into_inner());
                ProfileActorState {
                    profile: profile.clone(),
                    lifecycle: m.lifecycle,
                    active_op: m.active_op.clone(),
                    queued: handle.queued.load(Ordering::Acquire),
                    completed_ops: m.completed_ops,
                    failed_ops: m.failed_ops,
                    last_error: m.last_error.clone(),
                    last_transition_ms: m.last_transition_ms,
                }
            })
            .collect();
        states.sort_by(|a, b| a.profile.cmp(&b.profile));
        states
    }
}

static GLOBAL_REGISTRY: LazyLock<ProfileRegistry> = LazyLock::new(ProfileRegistry::new);

/// Run `f` strictly serialized (FIFO) with respect to every other operation on
/// `profile`, while operations targeting different profiles run concurrently.
pub async fn run_serialized<F, Fut, T>(
    profile: &str,
    op_name: &str,
    f: F,
) -> Result<T, ColimaError>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, ColimaError>> + Send + 'static,
    T: Send + 'static,
{
    GLOBAL_REGISTRY.run_serialized(profile, op_name, f).await
}

/// Snapshot all active profile actors and their queue/state-machine metrics.
pub fn active_profile_states() -> serde_json::Value {
    serde_json::json!({
        "mailboxCapacity": MAILBOX_CAPACITY,
        "profiles": GLOBAL_REGISTRY.snapshot(),
    })
}

fn normalize_profile(profile: &str) -> String {
    let trimmed = profile.trim();
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed.to_string()
    }
}

fn classify_lifecycle(op_name: &str) -> ProfileLifecycle {
    let lower = op_name.to_ascii_lowercase();
    if lower.contains("stop") || lower.contains("delete") {
        ProfileLifecycle::Stopping
    } else if lower.contains("switch") || lower.contains("mode") {
        ProfileLifecycle::SwitchingMode
    } else if lower.contains("start") {
        ProfileLifecycle::Starting
    } else {
        ProfileLifecycle::Configuring
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::Barrier;

    #[tokio::test]
    async fn same_profile_ops_never_overlap_and_run_fifo() {
        let reg = Arc::new(ProfileRegistry::new());
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let order = Arc::new(Mutex::new(Vec::<u32>::new()));
        let first_started = Arc::new(tokio::sync::Notify::new());

        let reg1 = Arc::clone(&reg);
        let a1 = Arc::clone(&active);
        let m1 = Arc::clone(&max_active);
        let o1 = Arc::clone(&order);
        let started_tx = Arc::clone(&first_started);
        let t1 = tokio::spawn(async move {
            reg1.run_serialized("default", "start", move || async move {
                let cur = a1.fetch_add(1, Ordering::SeqCst) + 1;
                m1.fetch_max(cur, Ordering::SeqCst);
                o1.lock().unwrap().push(1);
                started_tx.notify_one();
                tokio::time::sleep(Duration::from_millis(40)).await;
                a1.fetch_sub(1, Ordering::SeqCst);
                Ok(1u32)
            })
            .await
        });

        first_started.notified().await;

        let reg2 = Arc::clone(&reg);
        let a2 = Arc::clone(&active);
        let m2 = Arc::clone(&max_active);
        let o2 = Arc::clone(&order);
        let t2 = tokio::spawn(async move {
            reg2.run_serialized("default", "switch_mode", move || async move {
                let cur = a2.fetch_add(1, Ordering::SeqCst) + 1;
                m2.fetch_max(cur, Ordering::SeqCst);
                o2.lock().unwrap().push(2);
                tokio::time::sleep(Duration::from_millis(10)).await;
                a2.fetch_sub(1, Ordering::SeqCst);
                Ok(2u32)
            })
            .await
        });

        assert_eq!(t1.await.unwrap().unwrap(), 1);
        assert_eq!(t2.await.unwrap().unwrap(), 2);
        assert_eq!(max_active.load(Ordering::SeqCst), 1, "same profile must serialize strictly");
        assert_eq!(*order.lock().unwrap(), vec![1, 2]);

        let states = reg.snapshot();
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].profile, "default");
        assert_eq!(states[0].lifecycle, ProfileLifecycle::Running);
        assert_eq!(states[0].completed_ops, 2);
        assert_eq!(states[0].failed_ops, 0);
        assert_eq!(states[0].queued, 0);
    }

    #[tokio::test]
    async fn distinct_profiles_execute_concurrently() {
        let reg = Arc::new(ProfileRegistry::new());
        let barrier = Arc::new(Barrier::new(2));

        let r1 = Arc::clone(&reg);
        let b1 = Arc::clone(&barrier);
        let t1 = tokio::spawn(async move {
            r1.run_serialized("default", "start", move || async move {
                b1.wait().await;
                Ok("default")
            })
            .await
        });

        let r2 = Arc::clone(&reg);
        let b2 = Arc::clone(&barrier);
        let t2 = tokio::spawn(async move {
            r2.run_serialized("dev", "start", move || async move {
                b2.wait().await;
                Ok("dev")
            })
            .await
        });

        let (res1, res2) = tokio::time::timeout(Duration::from_secs(2), async {
            (t1.await.unwrap().unwrap(), t2.await.unwrap().unwrap())
        })
        .await
        .expect("distinct profiles must reach barrier concurrently without deadlocking");

        assert_eq!(res1, "default");
        assert_eq!(res2, "dev");
        assert_eq!(reg.snapshot().len(), 2);
    }
}
