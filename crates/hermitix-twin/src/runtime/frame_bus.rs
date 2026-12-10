//! 主机侧**帧总线**（协议 §12「共享同一编码帧 ✓」· 缺陷 D-01 后续 S5.1）。
//!
//! ## 为什么需要它
//!
//! 协议 §12 原文：「只读观看者最多 4 路，**共享同一编码帧**（不重复编码）」✓。
//! 现状：每个会话各自采集 + 各自编码 ✓ → N 路观看 = N 次采集 + N 次编码 ✓
//! → CPU/带宽成倍 ✗。
//!
//! 本模块提供共享的**分发面** ✓：采集+编码只做一次 ✓ → 产出的载荷通过
//! [`FrameBus`] 交给 N 个订阅者 ✓ → 各订阅者**用各自的会话密钥**加密发送 ✓
//!（帧内容相同 ✓、密文必然不同 ✓ —— 这是安全边界 ✓）。
//!
//! ## 关键约束
//!
//! 1. **有界** ✓：每个订阅者一条有界队列 ✓ → 慢观看者不得拖住采集 ✓；
//! 2. **满则丢帧** ✓（不是阻塞 ✓、不是无限堆积 ✓）—— 画面允许掉帧 ✓，
//!    内存不允许无限增长 ✓；
//! 3. **载荷共享** ✓：用 `Arc` 传递 ✓ → N 个订阅者不重复拷贝 ✓；
//! 4. **退订即止** ✓：会话结束必须退订 ✓ → 否则总线一直持有死会话 ✓。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};

/// 每个订阅者的队列容量 ✓（满则丢帧 ✓）。
pub(crate) const SUBSCRIBER_QUEUE_LIMIT: usize = 8;

/// 产帧侧的最新信息 ✓（会话侧统计上报要用 ✓）。
///
/// `encoder` = 当前生效编码器名 ✓（设置页实况 ✓）；
/// `hdr` = 采集显示器的 HDR 桌面实况 ✓（每秒由产帧侧刷新 ✓）。
#[derive(Debug, Clone, Default)]
pub(crate) struct ProducerInfo {
    pub(crate) encoder: String,
    pub(crate) hdr: String,
}

/// 全进程累计产帧数 ✓（跨所有总线 ✓）。
///
/// 用途：验证「多路共享时采集+编码只发生一次」✓ —— 用**全局**计数 ✓
/// 才能同时覆盖「共享一条总线」与「每路各自产帧」两种形态 ✓。
static GLOBAL_PUBLISHED: AtomicU64 = AtomicU64::new(0);

/// 全进程累计产帧数 ✓。
pub(crate) fn global_published_frames() -> u64 {
    GLOBAL_PUBLISHED.load(Ordering::Relaxed)
}

/// 一份编码后的帧载荷（多个观看者共享同一份 ✓）。
pub(crate) type SharedFrame = Arc<Vec<u8>>;

/// 帧总线：采集产出一份 ✓ → 分发给 N 个订阅者 ✓。
#[derive(Debug, Default)]
pub(crate) struct FrameBus {
    inner: Mutex<BusInner>,
    next_id: AtomicU64,
    /// 因订阅者队列满而丢弃的帧数（可观测 ✓）。
    dropped_frames: AtomicU64,
    /// 已发布帧数 ✓（可观测 ✓ —— 排查「主机没画面」先看它 ✓）。
    published_frames: AtomicU64,
    /// 产帧侧最新信息 ✓（会话侧统计读取 ✓）。
    producer: Mutex<ProducerInfo>,
}

#[derive(Debug, Default)]
struct BusInner {
    subscribers: HashMap<u64, SyncSender<SharedFrame>>,
}

impl FrameBus {
    /// 新建总线 ✓。
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 订阅 ✓，返回订阅号与接收端 ✓。
    pub(crate) fn subscribe(&self) -> (u64, Receiver<SharedFrame>) {
        let (tx, rx) = sync_channel(SUBSCRIBER_QUEUE_LIMIT);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.subscribers.insert(id, tx);
        (id, rx)
    }

    /// 退订 ✓（会话结束必须调用 ✓）。
    pub(crate) fn unsubscribe(&self, id: u64) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.subscribers.remove(&id).is_some()
    }

    /// 当前订阅数 ✓（可观测 ✓）。
    pub(crate) fn subscriber_count(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.subscribers.len()
    }

    /// 因队列满而丢弃的帧数 ✓（可观测 ✓）。
    pub(crate) fn dropped_frames(&self) -> u64 {
        self.dropped_frames.load(Ordering::Relaxed)
    }

    /// 更新产帧侧信息 ✓（编码器名 ✓ / HDR 实况 ✓）。
    pub(crate) fn set_producer_info(&self, encoder: &str, hdr: &str) {
        let mut guard = self.producer.lock().unwrap_or_else(|e| e.into_inner());
        guard.encoder = encoder.to_string();
        guard.hdr = hdr.to_string();
    }

    /// 已发布帧数 ✓（可观测 ✓）。
    pub(crate) fn published_frames(&self) -> u64 {
        self.published_frames.load(Ordering::Relaxed)
    }

    /// 读取产帧侧信息 ✓（会话侧统计用 ✓）。
    pub(crate) fn producer_info(&self) -> ProducerInfo {
        let guard = self.producer.lock().unwrap_or_else(|e| e.into_inner());
        guard.clone()
    }

    /// 已发布帧数 ✓（可观测 ✓ —— 排查「主机没画面」先看它 ✓）。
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

    /// 正例：一帧交给所有订阅者 ✓（内容相同 ✓ —— 密文由各订阅者自行加密 ✓）。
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

    /// 正例：退订后不再收帧 ✓（会话结束不得让总线继续持有死会话 ✓）。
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

    /// 反例：慢订阅者队列满 → **丢帧但不阻塞** ✓（采集不得被拖住 ✓）。
    #[test]
    fn slow_subscriber_drops_frames_without_blocking() {
        let bus = FrameBus::new();
        let (_id_slow, _rx_slow) = bus.subscribe();
        let (_id_fast, rx_fast) = bus.subscribe();

        // 塞满慢订阅者的队列 ✓（容量 = SUBSCRIBER_QUEUE_LIMIT ✓）。
        for i in 0..(SUBSCRIBER_QUEUE_LIMIT + 4) {
            bus.publish(Arc::new(vec![i as u8]));
        }
        assert!(
            bus.dropped_frames() >= 4,
            "慢订阅者导致的丢帧必须计数 ✓（实际 {}）",
            bus.dropped_frames()
        );
        // 快订阅者照常收到帧 ✓（慢者不得拖累别人 ✓）。
        let got = rx_fast.recv().expect("快订阅者应收到帧 ✓");
        assert!(!got.is_empty());
    }

    /// 反例：无订阅者时发布帧 ✓ → 不报错 ✓（不崩 ✓）。
    #[test]
    fn publish_without_subscribers_is_safe() {
        let bus = FrameBus::new();
        bus.publish(Arc::new(vec![0u8]));
        assert_eq!(bus.subscriber_count(), 0);
        assert_eq!(bus.dropped_frames(), 0, "没有订阅者就不存在丢帧 ✓");
    }
}
