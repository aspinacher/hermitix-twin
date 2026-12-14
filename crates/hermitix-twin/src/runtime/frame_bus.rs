//!
//!
//!
//! ## 关键约束
//!

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};

pub(crate) const SUBSCRIBER_QUEUE_LIMIT: usize = 8;

#[derive(Debug, Clone, Default)]
pub(crate) struct ProducerInfo {
    pub(crate) encoder: String,
    pub(crate) hdr: String,
}

static GLOBAL_PUBLISHED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn global_published_frames() -> u64 {
    GLOBAL_PUBLISHED.load(Ordering::Relaxed)
}

pub(crate) type SharedFrame = Arc<Vec<u8>>;

#[derive(Debug, Default)]
pub(crate) struct FrameBus {
    inner: Mutex<BusInner>,
    next_id: AtomicU64,
    dropped_frames: AtomicU64,
    published_frames: AtomicU64,
    producer: Mutex<ProducerInfo>,
}

#[derive(Debug, Default)]
struct BusInner {
    subscribers: HashMap<u64, SyncSender<SharedFrame>>,
}

impl FrameBus {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn subscribe(&self) -> (u64, Receiver<SharedFrame>) {
        let (tx, rx) = sync_channel(SUBSCRIBER_QUEUE_LIMIT);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.subscribers.insert(id, tx);
        (id, rx)
    }

    pub(crate) fn unsubscribe(&self, id: u64) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.subscribers.remove(&id).is_some()
    }

    pub(crate) fn subscriber_count(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.subscribers.len()
    }

    pub(crate) fn dropped_frames(&self) -> u64 {
        self.dropped_frames.load(Ordering::Relaxed)
    }

    pub(crate) fn set_producer_info(&self, encoder: &str, hdr: &str) {
        let mut guard = self.producer.lock().unwrap_or_else(|e| e.into_inner());
        guard.encoder = encoder.to_string();
        guard.hdr = hdr.to_string();
    }

    pub(crate) fn published_frames(&self) -> u64 {
        self.published_frames.load(Ordering::Relaxed)
    }

    pub(crate) fn producer_info(&self) -> ProducerInfo {
        let guard = self.producer.lock().unwrap_or_else(|e| e.into_inner());
        guard.clone()
    }

    pub(crate) fn publish(&self, frame: SharedFrame) {
        self.published_frames.fetch_add(1, Ordering::Relaxed);
        GLOBAL_PUBLISHED.fetch_add(1, Ordering::Relaxed);
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for tx in guard.subscribers.values() {
            if tx.try_send(frame.clone()).is_err() {
                self.dropped_frames.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_reaches_every_subscriber() {
        let bus = FrameBus::new();
        let (_id_a, rx_a) = bus.subscribe();
        let (_id_b, rx_b) = bus.subscribe();
        assert_eq!(bus.subscriber_count(), 2);

        bus.publish(Arc::new(vec![1u8, 2, 3]));
        assert_eq!(rx_a.recv().expect("A 应收到帧 ✓").as_slice(), &[1u8, 2, 3]);
        assert_eq!(rx_b.recv().expect("B 应收到帧 ✓").as_slice(), &[1u8, 2, 3]);
        assert_eq!(bus.dropped_frames(), 0);
    }

    #[test]
    fn unsubscribe_stops_delivery() {
        let bus = FrameBus::new();
        let (id_a, rx_a) = bus.subscribe();
        let (_id_b, _rx_b) = bus.subscribe();
        assert!(bus.unsubscribe(id_a), "退订应返回 true ✓");
        assert!(!bus.unsubscribe(id_a), "重复退订应返回 false ✓");
        assert_eq!(bus.subscriber_count(), 1);

        bus.publish(Arc::new(vec![7u8]));
        assert!(rx_a.try_recv().is_err(), "已退订的订阅者不得再收到帧 ✓");
    }

    #[test]
    fn slow_subscriber_drops_frames_without_blocking() {
        let bus = FrameBus::new();
        let (_id_slow, _rx_slow) = bus.subscribe();
        let (_id_fast, rx_fast) = bus.subscribe();

        for i in 0..(SUBSCRIBER_QUEUE_LIMIT + 4) {
            bus.publish(Arc::new(vec![i as u8]));
        }
        assert!(
            bus.dropped_frames() >= 4,
            "慢订阅者导致的丢帧必须计数 ✓（实际 {}）",
            bus.dropped_frames()
        );
        let got = rx_fast.recv().expect("快订阅者应收到帧 ✓");
        assert!(!got.is_empty());
    }

    #[test]
    fn publish_without_subscribers_is_safe() {
        let bus = FrameBus::new();
        bus.publish(Arc::new(vec![0u8]));
        assert_eq!(bus.subscriber_count(), 0);
        assert_eq!(bus.dropped_frames(), 0, "没有订阅者就不存在丢帧 ✓");
    }
}
