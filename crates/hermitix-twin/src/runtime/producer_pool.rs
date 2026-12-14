//! ## 职责
//!
//!

use super::*;
use crate::runtime::frame_bus::FrameBus;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug)]
struct Bucket {
    bus: Arc<FrameBus>,
    stop: Arc<AtomicBool>,
    producer: Option<std::thread::JoinHandle<()>>,
    subs: usize,
}

#[derive(Debug)]
pub(crate) struct ProducerPool {
    buckets: Mutex<HashMap<HdrGates, Bucket>>,
}

impl Default for ProducerPool {
    fn default() -> Self {
        Self {
            buckets: Mutex::new(HashMap::new()),
        }
    }
}

impl ProducerPool {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn join<F>(&self, gates: HdrGates, spawn: F) -> Arc<FrameBus>
    where
        F: FnOnce(Arc<FrameBus>, Arc<AtomicBool>) -> std::thread::JoinHandle<()>,
    {
        let mut guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let bucket = guard.entry(gates).or_insert_with(|| Bucket {
            bus: Arc::new(FrameBus::new()),
            stop: Arc::new(AtomicBool::new(false)),
            producer: None,
            subs: 0,
        });
        if bucket.producer.is_none() {
            let bus = bucket.bus.clone();
            let stop = bucket.stop.clone();
            bucket.producer = Some(spawn(bus, stop));
            tracing::info!("启动产帧管线（能力桶）✓");
        }
        bucket.subs += 1;
        tracing::info!(subs = bucket.subs, "会话加入产帧桶 ✓");
        bucket.bus.clone()
    }

    pub(crate) fn leave(&self, gates: HdrGates) {
        let to_stop: Option<Bucket> = {
            let mut guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
            let Some(bucket) = guard.get_mut(&gates) else {
                return;
            };
            bucket.subs = bucket.subs.saturating_sub(1);
            if bucket.subs == 0 {
                bucket.stop.store(true, Ordering::Relaxed);
                guard.remove(&gates)
            } else {
                tracing::info!(subs = bucket.subs, "会话离开产帧桶 ✓");
                None
            }
        };
        if let Some(mut bucket) = to_stop {
            if let Some(handle) = bucket.producer.take() {
                let _ = handle.join();
            }
            tracing::info!("末个会话离开，产帧管线已停止 ✓");
        }
    }

    pub(crate) fn published_frames_total(&self) -> u64 {
        let guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        guard.values().map(|b| b.bus.published_frames()).sum()
    }

    pub(crate) fn bucket_count(&self) -> usize {
        let guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        guard.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gates(hevc: bool, hdr: HdrMode) -> HdrGates {
        HdrGates {
            peer_supports_hevc: hevc,
            protocol_v2: true,
            client_hdr_request: Some(hdr),
        }
    }

    #[test]
    fn same_gates_share_one_bus() {
        let pool = ProducerPool::new();
        let started = Arc::new(AtomicBool::new(false));
        let s = started.clone();
        let spawn = |bus: Arc<FrameBus>, stop: Arc<AtomicBool>| {
            s.store(true, Ordering::Relaxed);
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    bus.publish(Arc::new(vec![1u8]));
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
        };
        let bus_a = pool.join(gates(true, HdrMode::Auto), spawn);
        let bus_b = pool.join(gates(true, HdrMode::Auto), spawn);
        assert!(
            Arc::ptr_eq(&bus_a, &bus_b),
            "同能力会话必须共享同一条总线 ✓"
        );
        assert_eq!(pool.bucket_count(), 1, "同能力只应有一个桶 ✓");
        assert!(started.load(Ordering::Relaxed), "首个会话应启动产帧线程 ✓");
        pool.leave(gates(true, HdrMode::Auto));
        pool.leave(gates(true, HdrMode::Auto));
        assert_eq!(pool.bucket_count(), 0, "末个会话离开后桶应清空 ✓");
    }

    #[test]
    fn different_gates_use_different_buckets() {
        let pool = ProducerPool::new();
        let spawn = |_bus: Arc<FrameBus>, stop: Arc<AtomicBool>| {
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
        };
        let bus_a = pool.join(gates(true, HdrMode::Auto), spawn);
        let bus_b = pool.join(gates(false, HdrMode::Sdr), spawn);
        assert!(!Arc::ptr_eq(&bus_a, &bus_b), "能力不同不得共用总线 ✓");
        assert_eq!(pool.bucket_count(), 2, "两种能力应有两个桶 ✓");
        pool.leave(gates(true, HdrMode::Auto));
        pool.leave(gates(false, HdrMode::Sdr));
    }

    #[test]
    fn slow_producer_stop_does_not_block_other_buckets() {
        let pool = Arc::new(ProducerPool::new());
        let spawn_slow = |_bus: Arc<FrameBus>, stop: Arc<AtomicBool>| {
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                std::thread::sleep(Duration::from_millis(1500));
            })
        };
        pool.join(gates(true, HdrMode::Auto), spawn_slow);
        let pool_bg = pool.clone();
        let leaving = std::thread::spawn(move || pool_bg.leave(gates(true, HdrMode::Auto)));
        std::thread::sleep(Duration::from_millis(200));
        let t = Instant::now();
        pool.join(gates(false, HdrMode::Sdr), |_bus, stop| {
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
        });
        assert!(
            t.elapsed() < Duration::from_millis(500),
            "产帧线程收尾期间不得阻塞其他会话入池（回归锁：持锁 join 会把 accept 循环堵死 ✓）——入池耗时={:?} ✗",
            t.elapsed()
        );
        let _ = leaving.join();
        pool.leave(gates(false, HdrMode::Sdr));
    }

    #[test]
    fn last_leave_stops_producer_thread() {
        let pool = ProducerPool::new();
        let stopped = Arc::new(AtomicBool::new(false));
        let st = stopped.clone();
        let spawn = |_bus: Arc<FrameBus>, stop: Arc<AtomicBool>| {
            let st = st.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                st.store(true, Ordering::Relaxed);
            })
        };
        pool.join(gates(true, HdrMode::Auto), spawn);
        pool.leave(gates(true, HdrMode::Auto));
        assert!(
            stopped.load(Ordering::Relaxed),
            "产帧线程必须随末个会话停止 ✓"
        );
        assert_eq!(pool.bucket_count(), 0);
    }
}
