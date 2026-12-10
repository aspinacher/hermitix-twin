//! 主机侧**产帧池**（协议 §12「共享同一编码帧 ✓」· 缺陷 D-01 后续 S5.2b）。
//!
//! ## 职责
//!
//! 主机级维护若干条**产帧管线** ✓，每条按**客户端能力签名**（`HdrGates` ✓）分桶 ✓：
//! 能力不同（HEVC 支持 ✓ / 协议版本 ✓ / HDR 请求 ✓）的客户端**不能共用一条编码链** ✓
//!（否则会给不支持的客户端发 HEVC/HDR 流 ✓ → 客户端解不出来 ✓）。
//!
//! 每个桶：一条产帧线程 ✓ + 一条帧总线 ✓；
//! - 首个会话加入该桶 → **启动**产帧线程 ✓；
//! - 末个会话离开 → **停止**产帧线程 ✓（不空转占 CPU ✓）；
//! - 桶内多个会话 → **共享同一份编码结果** ✓（协议 §12 的核心 ✓）。

use super::*;
use crate::runtime::frame_bus::FrameBus;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// 一个能力桶的运行时状态 ✓。
#[derive(Debug)]
struct Bucket {
    bus: Arc<FrameBus>,
    stop: Arc<AtomicBool>,
    producer: Option<std::thread::JoinHandle<()>>,
    subs: usize,
}

/// 产帧池：按能力签名分桶的主机级产帧管理器 ✓。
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
    /// 新建产帧池 ✓。
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 会话加入某个能力桶 ✓，返回该桶的帧总线 ✓。
    ///
    /// `spawn` = 启动产帧线程的回调 ✓（首个会话进入该桶时调用一次 ✓）。
    /// 注入式设计 ✓ → 单测可用假产帧线程验证「首进启动 ✓ / 末走停止 ✓」✓。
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

    /// 会话离开能力桶 ✓（末个会话离开则停止产帧线程 ✓）。
    pub(crate) fn leave(&self, gates: HdrGates) {
        // **必须先出锁再 join 产帧线程** ✓（2026-12-10 实测缺陷 ✓）。
        // 持锁 join 时 ✓：产帧线程收尾可能要一会儿 ✓（采集/GPU 初始化 ✓）→
        // 期间任何 `join`/`leave` 都被堵住 ✓ → accept 循环卡住 ✓ →
        // 主机对客户端表现为「无响应」✓（客户端重连 10060 ✓、零视频分片 ✓）。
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

    /// 本池**累计产帧数** ✓（只统计本池的产帧 ✓）。
    ///
    /// 为什么不用进程级全局计数 ✓：全量套件里**别的用例**也会产帧 ✓ → 全局计数被污染 ✗
    /// → 共享断言会**假失败** ✓ → 故按池统计 ✓（口径与被测对象一致 ✓）。
    pub(crate) fn published_frames_total(&self) -> u64 {
        let guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        guard.values().map(|b| b.bus.published_frames()).sum()
    }

    /// 当前桶数 ✓（可观测 ✓）。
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

    /// 正例：同桶的两个会话**共享一条总线** ✓（协议 §12 的共享语义 ✓）。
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

    /// 正例：能力不同的会话**分属不同桶** ✓（不能共用一条编码链 ✓）。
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

    /// 反例（2026-12-10 实测缺陷的回归锁）：**慢产帧线程不得阻塞其他会话入池** ✓。
    /// 旧实现持锁 join ✓ → 产帧线程收尾期间 accept 循环被堵 ✓ → 主机无响应 ✓。
    #[test]
    fn slow_producer_stop_does_not_block_other_buckets() {
        let pool = Arc::new(ProducerPool::new());
        let spawn_slow = |_bus: Arc<FrameBus>, stop: Arc<AtomicBool>| {
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                // 模拟「采集/GPU 初始化收尾慢」✓：停标志后再磨蹭一会儿 ✓。
                std::thread::sleep(Duration::from_millis(1500));
            })
        };
        pool.join(gates(true, HdrMode::Auto), spawn_slow);
        // 后台线程执行「末个会话离开」✓（会等产帧线程收尾 ✓）。
        let pool_bg = pool.clone();
        let leaving = std::thread::spawn(move || pool_bg.leave(gates(true, HdrMode::Auto)));
        std::thread::sleep(Duration::from_millis(200)); // 等它进入 join 阶段 ✓
                                                        // 此刻**另一个桶**的入池必须立即返回 ✓。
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

    /// 反例：桶内只剩一个会话时离开 → 产帧线程必须停 ✓（不空转占 CPU ✓）。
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
