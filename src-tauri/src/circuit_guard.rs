//! Named circuit breakers backed directly by `gap_balance::Breaker` (via `TelemetrySlot`).
//!
//! Pre-registers `docker`, `colima`, `kubectl`, `trivy`, `ollama`, and `kind`.
//! Unknown services fail open without allocating unbounded map entries.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use gap_balance::{Admission, BreakerState, Now, Outcome, ProbePermit, SlotParams, TelemetrySlot};
use gap_core::clock::{Clock, SystemClock};
use serde_json::{Value, json};

const PRE_REGISTERED_SERVICES: &[&str] = &["docker", "colima", "kubectl", "trivy", "ollama", "kind"];
const DEFAULT_MAX_IN_FLIGHT: u32 = 64;
const DEFAULT_TIMEOUT_MS: u32 = 10_000;
const NOMINAL_LATENCY: Duration = Duration::from_millis(1);
const STALE_PROBE_MS: u64 = 30_000;

struct PendingProbe {
    issued_ms: u64,
    permit: ProbePermit,
}

struct ServiceGuard {
    name: &'static str,
    slot: TelemetrySlot,
    pending_probes: Mutex<VecDeque<PendingProbe>>,
    allowed_count: AtomicU64,
    rejected_count: AtomicU64,
    success_count: AtomicU64,
    failure_count: AtomicU64,
}

impl ServiceGuard {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            slot: TelemetrySlot::new(SlotParams {
                max_in_flight: DEFAULT_MAX_IN_FLIGHT,
                default_timeout_ms: DEFAULT_TIMEOUT_MS,
                label: Arc::from(name),
            }),
            pending_probes: Mutex::new(VecDeque::new()),
            allowed_count: AtomicU64::new(0),
            rejected_count: AtomicU64::new(0),
            success_count: AtomicU64::new(0),
            failure_count: AtomicU64::new(0),
        }
    }

    fn evict_stale_probes(&self, now: Now) {
        let mut probes = self.pending_probes.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(front) = probes.front() {
            if now.ms.saturating_sub(front.issued_ms) >= STALE_PROBE_MS {
                let _ = probes.pop_front();
            } else {
                break;
            }
        }
    }

    fn allow(&self, now: Now) -> bool {
        self.evict_stale_probes(now);
        match self.slot.breaker().admit(now) {
            Admission::Allowed => {
                self.allowed_count.fetch_add(1, Ordering::Relaxed);
                true
            }
            Admission::Probe(permit) => {
                let mut probes = self.pending_probes.lock().unwrap_or_else(|e| e.into_inner());
                probes.push_back(PendingProbe {
                    issued_ms: now.ms,
                    permit,
                });
                self.allowed_count.fetch_add(1, Ordering::Relaxed);
                true
            }
            Admission::Rejected { .. } => {
                self.rejected_count.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    fn record(&self, outcome: Outcome, now: Now) {
        match outcome {
            Outcome::Failure => {
                self.failure_count.fetch_add(1, Ordering::Relaxed);
            }
            Outcome::Ok | Outcome::ClientError => {
                self.success_count.fetch_add(1, Ordering::Relaxed);
            }
        }
        let permit = {
            let mut probes = self.pending_probes.lock().unwrap_or_else(|e| e.into_inner());
            probes.pop_front()
        };
        if let Some(pending) = permit {
            pending.permit.record(outcome, NOMINAL_LATENCY, now);
        } else {
            self.slot.record(outcome, NOMINAL_LATENCY, now);
        }
    }

    fn to_json(&self, now: Now) -> Value {
        let view = self.slot.view(now);
        let retry_after_ms = self
            .slot
            .breaker()
            .retry_after_readonly(now)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        json!({
            "name": self.name,
            "state": state_label(view.state),
            "inFlight": view.in_flight,
            "capacity": view.capacity,
            "errorRate": view.error_rate,
            "latencyUs": view.latency_us,
            "flapping": self.slot.breaker().flapping(now),
            "retryAfterMs": retry_after_ms,
            "allowedCount": self.allowed_count.load(Ordering::Relaxed),
            "rejectedCount": self.rejected_count.load(Ordering::Relaxed),
            "successCount": self.success_count.load(Ordering::Relaxed),
            "failureCount": self.failure_count.load(Ordering::Relaxed),
        })
    }
}

struct CircuitGuardRegistry {
    clock: Arc<dyn Clock>,
    epoch: Instant,
    services: HashMap<&'static str, ServiceGuard>,
}

impl CircuitGuardRegistry {
    fn new(clock: Arc<dyn Clock>) -> Self {
        let epoch = clock.now_instant();
        let mut services = HashMap::with_capacity(PRE_REGISTERED_SERVICES.len());
        for &name in PRE_REGISTERED_SERVICES {
            services.insert(name, ServiceGuard::new(name));
        }
        Self {
            clock,
            epoch,
            services,
        }
    }

    fn now(&self) -> Now {
        let elapsed = self
            .clock
            .now_instant()
            .saturating_duration_since(self.epoch);
        let ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        Now::from_ms(ms)
    }

    fn allow(&self, service: &str) -> bool {
        match self.services.get(service) {
            Some(guard) => guard.allow(self.now()),
            None => true,
        }
    }

    fn record_success(&self, service: &str) {
        if let Some(guard) = self.services.get(service) {
            guard.record(Outcome::Ok, self.now());
        }
    }

    fn record_failure(&self, service: &str) {
        if let Some(guard) = self.services.get(service) {
            guard.record(Outcome::Failure, self.now());
        }
    }

    fn snapshot_json(&self) -> Value {
        let now = self.now();
        let services: Vec<Value> = PRE_REGISTERED_SERVICES
            .iter()
            .filter_map(|name| self.services.get(name).map(|g| g.to_json(now)))
            .collect();
        json!({
            "engine": "gap-balance::Breaker",
            "services": services,
        })
    }
}

static GLOBAL_CIRCUITS: LazyLock<CircuitGuardRegistry> =
    LazyLock::new(|| CircuitGuardRegistry::new(Arc::new(SystemClock)));

fn state_label(state: BreakerState) -> &'static str {
    match state {
        BreakerState::Closed => "closed",
        BreakerState::HalfOpen => "half_open",
        BreakerState::Open => "open",
    }
}

/// Check whether a call to `service` is currently permitted.
/// Unknown services fail open (`true`).
pub fn allow(service: &str) -> bool {
    GLOBAL_CIRCUITS.allow(service)
}

/// Record a successful call against `service`.
/// Unknown services are ignored.
pub fn record_success(service: &str) {
    GLOBAL_CIRCUITS.record_success(service);
}

/// Record a failed call against `service`.
/// Unknown services are ignored.
pub fn record_failure(service: &str) {
    GLOBAL_CIRCUITS.record_failure(service);
}

/// Export health and counters for all pre-registered circuit breakers.
pub fn snapshot_json() -> Value {
    GLOBAL_CIRCUITS.snapshot_json()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gap_core::clock::ManualClock;

    #[test]
    fn closed_to_open_to_half_open_to_closed_transition() {
        let clock = Arc::new(ManualClock::new(1_700_000_000_000));
        let reg = CircuitGuardRegistry::new(clock.clone());

        assert!(reg.allow("docker"));
        // gap_balance::Breaker requires MIN_WINDOW_CALLS = 20 before tripping.
        for _ in 0..20 {
            reg.record_failure("docker");
        }

        // Now Open for 5,000 ms (k = 0).
        assert!(!reg.allow("docker"));
        let snap_open = reg.snapshot_json();
        let docker_open = snap_open["services"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "docker")
            .unwrap();
        assert_eq!(docker_open["state"], "open");
        assert_eq!(docker_open["rejectedCount"], 1);
        assert_eq!(docker_open["failureCount"], 20);

        // Advance past Open(0) timeout (5 s) -> HalfOpen admits probes; 2 successes close.
        clock.advance(Duration::from_millis(5_000));
        assert!(reg.allow("docker"));
        reg.record_success("docker");
        assert!(reg.allow("docker"));
        reg.record_success("docker");

        let snap_closed = reg.snapshot_json();
        let docker_closed = snap_closed["services"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "docker")
            .unwrap();
        assert_eq!(docker_closed["state"], "closed");
        assert_eq!(docker_closed["successCount"], 2);
        assert!(reg.allow("docker"));
    }

    #[test]
    fn unknown_service_fails_open_without_registering() {
        let clock = Arc::new(ManualClock::new(1_700_000_000_000));
        let reg = CircuitGuardRegistry::new(clock);

        assert!(reg.allow("nonexistent-cli"));
        for _ in 0..50 {
            reg.record_failure("nonexistent-cli");
        }
        reg.record_success("nonexistent-cli");
        assert!(reg.allow("nonexistent-cli"));

        let snap = reg.snapshot_json();
        assert_eq!(snap["services"].as_array().unwrap().len(), 6);
    }

    #[test]
    fn stale_half_open_probes_are_evicted_before_admit() {
        let clock = Arc::new(ManualClock::new(1_700_000_000_000));
        let reg = CircuitGuardRegistry::new(clock.clone());

        for _ in 0..20 {
            reg.record_failure("colima");
        }
        clock.advance(Duration::from_millis(5_000));
        // Reserve all 3 HalfOpen probe permits without recording.
        assert!(reg.allow("colima"));
        assert!(reg.allow("colima"));
        assert!(reg.allow("colima"));
        assert!(!reg.allow("colima"));

        // After STALE_PROBE_MS, forgotten permits are dropped so recovery cannot wedge.
        clock.advance(Duration::from_millis(STALE_PROBE_MS));
        assert!(reg.allow("colima"));
    }
}
