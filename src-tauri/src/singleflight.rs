//! Lock-free 3-state single-flight coalescing guard.
//!
//! Ensures concurrent callers share at most one in-flight execution plus a
//! single trailing rerun when new requests arrive mid-flight — without holding
//! any mutex across `.await` points and without dropping the latest state
//! transition.

use std::future::Future;
use std::sync::atomic::{AtomicU8, Ordering};

const IDLE: u8 = 0;
const RUNNING: u8 = 1;
const RERUN: u8 = 2;

/// Lock-free 3-state execution coalescer (`IDLE`, `RUNNING`, `RERUN`).
#[derive(Debug)]
pub struct SingleFlight {
    state: AtomicU8,
}

impl Default for SingleFlight {
    fn default() -> Self {
        Self::new()
    }
}

impl SingleFlight {
    /// Create a new idle `SingleFlight`.
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(IDLE),
        }
    }

    /// Returns `true` when no execution is active or queued.
    pub fn is_idle(&self) -> bool {
        self.state.load(Ordering::Acquire) == IDLE
    }

    /// Try to acquire exclusive runner ownership (`IDLE -> RUNNING`).
    ///
    /// Returns `None` if a run is already in progress (`RUNNING` or `RERUN`).
    pub fn try_enter(&self) -> Option<SingleFlightGuard<'_>> {
        self.state
            .compare_exchange(IDLE, RUNNING, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| SingleFlightGuard {
                flight: self,
                armed: true,
            })
    }

    /// Request another pass: if `RUNNING`, transitions to `RERUN` so the active
    /// runner automatically performs one coalesced trailing pass when done.
    pub fn request_run(&self) {
        let _ = self.try_schedule_rerun();
    }

    /// Internal helper returning `true` when an active runner is guaranteed to
    /// pick up a trailing rerun (`RUNNING -> RERUN` or already `RERUN`).
    fn try_schedule_rerun(&self) -> bool {
        matches!(
            self.state
                .compare_exchange(RUNNING, RERUN, Ordering::AcqRel, Ordering::Acquire),
            Ok(_) | Err(RERUN)
        )
    }

    /// Called by the active runner after completing a pass.
    ///
    /// Returns `true` (and transitions `RERUN -> RUNNING`) if a trailing rerun
    /// was requested while the pass ran; otherwise transitions `RUNNING -> IDLE`
    /// and returns `false`.
    pub fn finish_or_rerun(&self) -> bool {
        loop {
            match self.state.compare_exchange(
                RERUN,
                RUNNING,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(RUNNING) => {
                    if self
                        .state
                        .compare_exchange(RUNNING, IDLE, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        return false;
                    }
                    // A caller concurrently transitioned RUNNING -> RERUN; loop
                    // so that trailing request is observed rather than lost.
                }
                Err(_) => return false,
            }
        }
    }

    /// Execute `work`, coalescing concurrent callers into at most one in-flight
    /// execution plus one trailing rerun when requested mid-flight.
    pub async fn run<F, Fut>(&self, mut work: F)
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = ()>,
    {
        loop {
            if let Some(mut guard) = self.try_enter() {
                loop {
                    work().await;
                    if !guard.finish_or_rerun() {
                        return;
                    }
                }
            }

            if self.try_schedule_rerun() {
                return;
            }
        }
    }
}

/// RAII guard for an active [`SingleFlight`] execution.
///
/// Resets state to `IDLE` if dropped before completing cleanly (for example on
/// task cancellation or panic).
pub struct SingleFlightGuard<'a> {
    flight: &'a SingleFlight,
    armed: bool,
}

impl SingleFlightGuard<'_> {
    /// Complete or transition to a trailing rerun, disarming the drop fallback
    /// when transitioning to `IDLE`.
    pub fn finish_or_rerun(&mut self) -> bool {
        if self.flight.finish_or_rerun() {
            true
        } else {
            self.armed = false;
            false
        }
    }

    /// Disarm the drop reset once the caller has already transitioned to `IDLE`.
    pub fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for SingleFlightGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.flight.state.store(IDLE, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::Notify;

    #[tokio::test]
    async fn basic_run_executes_once_and_returns_to_idle() {
        let sf = SingleFlight::new();
        assert!(sf.is_idle());

        let runs = Arc::new(AtomicUsize::new(0));
        let runs_c = Arc::clone(&runs);
        sf.run(move || {
            let r = Arc::clone(&runs_c);
            async move {
                r.fetch_add(1, Ordering::SeqCst);
            }
        })
        .await;

        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert!(sf.is_idle());
    }

    #[test]
    fn manual_state_machine_transitions_work() {
        let sf = SingleFlight::default();
        assert!(sf.is_idle());

        let mut guard = sf.try_enter().expect("initial entry succeeds");
        assert!(!sf.is_idle());
        assert!(sf.try_enter().is_none(), "second concurrent entry must fail");

        sf.request_run();
        assert!(guard.finish_or_rerun(), "RERUN transitions back to RUNNING");
        assert!(!sf.is_idle());

        assert!(!guard.finish_or_rerun(), "RUNNING without rerun finishes to IDLE");
        assert!(sf.is_idle());
        drop(guard);
        assert!(sf.is_idle());
    }

    #[tokio::test]
    async fn concurrent_16_tasks_coalesce_and_preserve_final_state() {
        let sf = Arc::new(SingleFlight::new());
        let desired = Arc::new(AtomicUsize::new(0));
        let applied = Arc::new(AtomicUsize::new(0));
        let executions = Arc::new(AtomicUsize::new(0));

        let in_flight = Arc::new(Notify::new());
        let release_first = Arc::new(Notify::new());

        let sf0 = Arc::clone(&sf);
        let desired0 = Arc::clone(&desired);
        let applied0 = Arc::clone(&applied);
        let exec0 = Arc::clone(&executions);
        let in_flight0 = Arc::clone(&in_flight);
        let release0 = Arc::clone(&release_first);

        desired0.fetch_add(1, Ordering::SeqCst);
        let leader = tokio::spawn(async move {
            sf0.run(move || {
                let d = Arc::clone(&desired0);
                let a = Arc::clone(&applied0);
                let e = Arc::clone(&exec0);
                let inf = Arc::clone(&in_flight0);
                let rel = Arc::clone(&release0);
                async move {
                    let pass = e.fetch_add(1, Ordering::SeqCst) + 1;
                    if pass == 1 {
                        inf.notify_one();
                        rel.notified().await;
                    }
                    a.store(d.load(Ordering::SeqCst), Ordering::SeqCst);
                }
            })
            .await;
        });

        in_flight.notified().await;

        let mut waiters = Vec::with_capacity(15);
        for _ in 0..15 {
            let sf_c = Arc::clone(&sf);
            let d_c = Arc::clone(&desired);
            let a_c = Arc::clone(&applied);
            let e_c = Arc::clone(&executions);
            waiters.push(tokio::spawn(async move {
                d_c.fetch_add(1, Ordering::SeqCst);
                sf_c.run(move || {
                    let d = Arc::clone(&d_c);
                    let a = Arc::clone(&a_c);
                    let e = Arc::clone(&e_c);
                    async move {
                        e.fetch_add(1, Ordering::SeqCst);
                        a.store(d.load(Ordering::SeqCst), Ordering::SeqCst);
                    }
                })
                .await;
            }));
        }

        for h in waiters {
            h.await.expect("coalesced task completes");
        }

        release_first.notify_one();
        leader.await.expect("leader task completes");

        assert!(
            executions.load(Ordering::SeqCst) <= 2,
            "expected <= 2 executions, got {}",
            executions.load(Ordering::SeqCst)
        );
        assert_eq!(executions.load(Ordering::SeqCst), 2);
        assert_eq!(applied.load(Ordering::SeqCst), 16);
        assert!(sf.is_idle());
    }

    #[tokio::test]
    async fn drop_safety_on_panic_resets_state_to_idle() {
        let sf = Arc::new(SingleFlight::new());
        let sf_panic = Arc::clone(&sf);

        let panicked = tokio::spawn(async move {
            sf_panic
                .run(|| async {
                    sf_panic.request_run();
                    panic!("simulated failure inside singleflight work");
                })
                .await;
        })
        .await;

        assert!(panicked.is_err(), "task must report panic");
        assert!(sf.is_idle(), "guard drop must reset state to IDLE even from RERUN");

        let recovered = Arc::new(AtomicUsize::new(0));
        let rec_c = Arc::clone(&recovered);
        sf.run(move || {
            let r = Arc::clone(&rec_c);
            async move {
                r.fetch_add(1, Ordering::SeqCst);
            }
        })
        .await;
        assert_eq!(recovered.load(Ordering::SeqCst), 1);
        assert!(sf.is_idle());
    }

    #[tokio::test]
    async fn zero_deadlock_under_uncoordinated_contention() {
        let sf = Arc::new(SingleFlight::new());
        let desired = Arc::new(AtomicUsize::new(0));
        let applied = Arc::new(AtomicUsize::new(0));

        let test_fut = async {
            for round in 0..25 {
                let mut handles = Vec::with_capacity(16);
                for _ in 0..16 {
                    let sf_c = Arc::clone(&sf);
                    let d_c = Arc::clone(&desired);
                    let a_c = Arc::clone(&applied);
                    handles.push(tokio::spawn(async move {
                        d_c.fetch_add(1, Ordering::SeqCst);
                        sf_c.run(move || {
                            let d = Arc::clone(&d_c);
                            let a = Arc::clone(&a_c);
                            async move {
                                tokio::task::yield_now().await;
                                a.store(d.load(Ordering::SeqCst), Ordering::SeqCst);
                            }
                        })
                        .await;
                    }));
                }
                for h in handles {
                    h.await.expect("contended task completes");
                }
                assert!(sf.is_idle(), "round {round} left flight non-idle");
                assert_eq!(
                    applied.load(Ordering::SeqCst),
                    desired.load(Ordering::SeqCst),
                    "round {round} dropped latest state"
                );
            }
        };

        tokio::time::timeout(Duration::from_secs(10), test_fut)
            .await
            .expect("stress test completed without deadlock");
    }
}
