//! Unified LMAX Disruptor event bus built directly on [`gap_core::ring::SpmcBroadcastRing`].
//!
//! Provides a fixed-capacity power-of-two broadcast ring (`256` slots) for process-wide
//! structured events with wait-free multi-consumer fanout and exact lag detection
//! ([`RecvError::Lagged`]). Slow subscribers never stall publishers or fast subscribers.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub use gap_core::ring::RecvError;
use gap_core::ring::{SpmcBroadcastRing, SpmcSubscriber};
use serde::{Deserialize, Serialize};

/// Power-of-two slot count for the unified event broadcast ring.
pub const DEFAULT_CAPACITY: usize = 256;

const RING_ENGINE: &str = "gap-core::SpmcBroadcastRing";

/// Sequence-tagged event envelope stored inside [`SpmcBroadcastRing`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventEnvelope {
    pub seq: u64,
    pub ts_ms: u64,
    pub topic: String,
    pub payload: serde_json::Value,
}

/// Independent lock-free subscriber cursor on the unified event ring.
pub struct EventRingSubscriber {
    sub: SpmcSubscriber<EventEnvelope>,
    active_subscribers: Arc<AtomicU64>,
    lagged_total: Arc<AtomicU64>,
}

impl EventRingSubscriber {
    /// Current read cursor sequence number.
    #[must_use]
    pub fn cursor(&self) -> u64 {
        self.sub.cursor()
    }

    /// Receives a single next event without blocking.
    ///
    /// Returns [`RecvError::Lagged`] (and increments the ring's `laggedTotal` counter)
    /// when the publisher lapped this subscriber by more than the ring capacity.
    pub fn try_recv(&mut self) -> Result<Option<Arc<EventEnvelope>>, RecvError> {
        match self.sub.try_recv() {
            Err(RecvError::Lagged { missed }) => {
                self.lagged_total.fetch_add(missed, Ordering::Relaxed);
                Err(RecvError::Lagged { missed })
            }
            other => other,
        }
    }

    /// Receives up to `max` available events in a single batch without blocking.
    ///
    /// Returns [`RecvError::Lagged`] (and increments `laggedTotal`) if unread slots
    /// were overwritten before this subscriber caught up.
    pub fn try_recv_batch(
        &mut self,
        out: &mut Vec<Arc<EventEnvelope>>,
        max: usize,
    ) -> Result<usize, RecvError> {
        match self.sub.try_recv_batch(out, max) {
            Err(RecvError::Lagged { missed }) => {
                self.lagged_total.fetch_add(missed, Ordering::Relaxed);
                Err(RecvError::Lagged { missed })
            }
            other => other,
        }
    }
}

impl Drop for EventRingSubscriber {
    fn drop(&mut self) {
        self.active_subscribers.fetch_sub(1, Ordering::Relaxed);
    }
}

struct EventRing {
    ring: Arc<SpmcBroadcastRing<EventEnvelope>>,
    // Serializes sequence assignment with slot publish so `envelope.seq` strictly
    // matches the ring slot sequence; readers remain completely wait-free.
    publish_guard: Mutex<()>,
    active_subscribers: Arc<AtomicU64>,
    lagged_total: Arc<AtomicU64>,
}

impl EventRing {
    fn with_capacity(capacity: usize) -> Self {
        let ring = SpmcBroadcastRing::with_capacity(capacity)
            .expect("event ring capacity must be a power of two >= 2");
        Self {
            ring: Arc::new(ring),
            publish_guard: Mutex::new(()),
            active_subscribers: Arc::new(AtomicU64::new(0)),
            lagged_total: Arc::new(AtomicU64::new(0)),
        }
    }

    fn publish(&self, topic: &str, payload: serde_json::Value) -> u64 {
        let _guard = self.publish_guard.lock().unwrap_or_else(|e| e.into_inner());
        let seq = self.ring.published_count();
        let envelope = Arc::new(EventEnvelope {
            seq,
            ts_ms: now_ms(),
            topic: topic.to_string(),
            payload,
        });
        self.ring.publish(envelope)
    }

    fn subscribe(&self) -> EventRingSubscriber {
        let sub = self.ring.subscribe();
        self.active_subscribers.fetch_add(1, Ordering::Relaxed);
        EventRingSubscriber {
            sub,
            active_subscribers: Arc::clone(&self.active_subscribers),
            lagged_total: Arc::clone(&self.lagged_total),
        }
    }

    fn stats_json(&self) -> serde_json::Value {
        serde_json::json!({
            "capacity": self.ring.capacity(),
            "published": self.ring.published_count(),
            "laggedTotal": self.lagged_total.load(Ordering::Relaxed),
            "activeSubscribers": self.active_subscribers.load(Ordering::Relaxed),
            "ringEngine": RING_ENGINE,
        })
    }
}

static GLOBAL_RING: LazyLock<EventRing> =
    LazyLock::new(|| EventRing::with_capacity(DEFAULT_CAPACITY));

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Publish an event onto the global unified LMAX broadcast ring, returning its
/// assigned zero-based sequence number.
pub fn publish(topic: &str, payload: serde_json::Value) -> u64 {
    GLOBAL_RING.publish(topic, payload)
}

/// Subscribe to future events on the global unified LMAX broadcast ring.
#[must_use]
pub fn subscribe() -> EventRingSubscriber {
    GLOBAL_RING.subscribe()
}

/// Return current ring capacity, publish/lag counters, subscriber count, and engine label.
#[must_use]
pub fn stats_json() -> serde_json::Value {
    GLOBAL_RING.stats_json()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_consumer_fanout_delivers_matching_envelopes() {
        let ring = EventRing::with_capacity(8);
        let mut sub_a = ring.subscribe();
        let mut sub_b = ring.subscribe();

        let seq0 = ring.publish("docker-state-updated", serde_json::json!({ "n": 0 }));
        let seq1 = ring.publish("instances-update", serde_json::json!({ "n": 1 }));
        assert_eq!(seq0, 0);
        assert_eq!(seq1, 1);

        let a0 = sub_a.try_recv().unwrap().expect("sub_a first event");
        let a1 = sub_a.try_recv().unwrap().expect("sub_a second event");
        assert_eq!(a0.seq, 0);
        assert_eq!(a0.topic, "docker-state-updated");
        assert_eq!(a0.payload["n"], 0);
        assert_eq!(a1.seq, 1);
        assert_eq!(a1.topic, "instances-update");
        assert_eq!(a1.payload["n"], 1);
        assert!(sub_a.try_recv().unwrap().is_none());

        let mut batch = Vec::new();
        let count = sub_b.try_recv_batch(&mut batch, 10).unwrap();
        assert_eq!(count, 2);
        assert_eq!(batch[0].seq, 0);
        assert_eq!(batch[1].seq, 1);
        assert_eq!(sub_b.cursor(), 2);

        let stats = ring.stats_json();
        assert_eq!(stats["capacity"], 8);
        assert_eq!(stats["published"], 2);
        assert_eq!(stats["laggedTotal"], 0);
        assert_eq!(stats["activeSubscribers"], 2);
        assert_eq!(stats["ringEngine"], "gap-core::SpmcBroadcastRing");
    }

    #[test]
    fn slow_subscriber_reports_exact_lag_and_updates_stats() {
        let ring = EventRing::with_capacity(4);
        let mut slow = ring.subscribe();
        let mut fast = ring.subscribe();

        for i in 0..7u64 {
            let seq = ring.publish("tick", serde_json::json!({ "i": i }));
            assert_eq!(seq, i);
            let ev = fast.try_recv().unwrap().expect("fast consumer keeps up");
            assert_eq!(ev.seq, i);
            assert_eq!(ev.payload["i"], i);
        }

        // Capacity is 4, tail is 7 -> live window is [3, 4, 5, 6]; missed [0, 1, 2] = 3.
        assert_eq!(slow.try_recv(), Err(RecvError::Lagged { missed: 3 }));
        let mut remaining = Vec::new();
        let count = slow.try_recv_batch(&mut remaining, 8).unwrap();
        assert_eq!(count, 4);
        let seqs: Vec<u64> = remaining.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![3, 4, 5, 6]);

        let stats = ring.stats_json();
        assert_eq!(stats["published"], 7);
        assert_eq!(stats["laggedTotal"], 3);
        assert_eq!(stats["activeSubscribers"], 2);
    }

    #[test]
    fn dropping_subscribers_decrements_active_count_and_global_capacity_is_256() {
        let ring = EventRing::with_capacity(4);
        let s1 = ring.subscribe();
        {
            let _s2 = ring.subscribe();
            assert_eq!(ring.stats_json()["activeSubscribers"], 2);
        }
        assert_eq!(ring.stats_json()["activeSubscribers"], 1);
        drop(s1);
        assert_eq!(ring.stats_json()["activeSubscribers"], 0);

        let global_stats = stats_json();
        assert_eq!(global_stats["capacity"], DEFAULT_CAPACITY);
        assert_eq!(global_stats["ringEngine"], "gap-core::SpmcBroadcastRing");
    }
}
