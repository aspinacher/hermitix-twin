//! 主机侧批准管理器（「移除 PIN / 主机批准」机制的核心状态机）。
//!
//! 陌生设备（信任库不认其公钥）连接时不再直接走 PIN 引导，而是进「待批准清单」，
//! 由主机 UI 弹［批准/拒绝］。批准 → 调用方落信任库 mark_mutual（此后互信快速通道、免 PIN）；
//! 拒绝 → 记住拒绝（该指纹不再弹，防骚扰）。
//!
//! 状态必须跨连接存活：在 accept 循环外建一次、Arc 共享（与 pin_guard 每轮重建不同）——
//! 否则刚进待批准的设备会随 responder 重建而丢记录。
//!
//! 防骚扰双护栏（移除 PIN 后的最低安全保证）：
//! - 按 IP 限速：同 IP 在 RATE_WINDOW 秒内超过 RATE_MAX 次请求 → 直接 Rejected（不弹，防刷屏/DoS）；
//! - 拒绝记忆：主机明确拒绝过的指纹不再弹。
//!
//! ⚠ 设计缺口（调研实测，剩余步骤必须正视）：mark_mutual 只写**主机侧**信任库；客户端
//! want_fast = 客户端自己库的 has_mutual_named——主机批准**不会**让客户端库长出记录，故新批准
//! 设备重连时 want_fast=false → 不请求快速通道（TRUST_REQ）→ 落 PIN 路径 → 无 PIN 必败。
//! 结论：第③b 步「客户端退避重试」单独做没用——重试须同时 ①请求快速通道 ②放行空 PIN（现被
//! want_fast 把住，见 client_start.rs 空 PIN 分支）。这三件与第⑤步移除 PIN 强耦合，须作一个
//! 整体协同改，零敲碎打就是死结。快速通道双条件（handshake）：客户端 TRUST_REQ + 主机
//! trust_gate 命中 Mutual（tests.rs::trust_fast_path_establishes_without_pin 实证免 PIN 成立）。
#![allow(dead_code)]
// 接线说明：本模块条目在 start_host 接入批准策略时（第 5 步，与移除 PIN + 适配 e2e
// 协同）被消费。接线前非测试构建视其为未使用——模块级 allow 保持零警告；接线后删除本行
// 与上一条 allow。单独提前激活会打挂 12 个「陌生设备+PIN」e2e（批准截断 PIN，而客户端
// 重试与批准 UI 尚未就绪），故激活与移除 PIN 同一步做。
use hermitix_session::{ApprovalDecision, TrustStore};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

/// 限速窗口（秒）：同一 IP 的批准请求计数周期。
const RATE_WINDOW_SECS: u64 = 60;
/// 限速阈值：同 IP 窗口内超过此数 → 直接拒（不弹）。
const RATE_MAX_PER_WINDOW: u32 = 5;

/// 一条待批准请求。
#[derive(Debug, Clone)]
pub struct PendingApproval {
    /// 对端长期公钥（批准时落 mark_mutual 用；UI 展示/批准拒绝寻址所需的指纹，
    /// 由调用方用 `TrustStore::fingerprint(&pubkey)` 现算——本结构不冗余存一份）。
    pub pubkey: [u8; 32],
    /// 设备名（对端自报，仅展示，不作信任判据）。
    pub name: String,
    /// 首次请求时间（UI 排序：最旧在前）。
    pub first_seen: Instant,
    /// 最近一次请求时间。
    pub last_seen: Instant,
    /// 同指纹累计请求数（UI 展示：该设备试了几次）。
    pub attempts: u32,
}

#[derive(Debug, Clone, Copy)]
struct RateWindow {
    start: Instant,
    count: u32,
}

/// 批准管理器：待批准清单 + 拒绝记忆 + 按 IP 限速。
#[derive(Default)]
pub struct ApprovalManager {
    pending: BTreeMap<String, PendingApproval>,
    rejected: BTreeMap<String, ()>,
    rate: BTreeMap<IpAddr, RateWindow>,
}

impl ApprovalManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// responder 的「陌生设备」路由调用：决定 Pending（进清单）/ Rejected（直接拒）。
    ///
    /// 返回 `(decision, is_new)`：`is_new=true` 仅当「新增进待批准清单」——调用方（策略闭包）
    /// 据此决定是否发 UI 通知（同设备重复连接不重复打扰）。
    ///
    /// `now` 由调用方注入（不在内部取）：单测可给定时刻，使限速/排序断言确定。
    pub fn decide(
        &mut self,
        pubkey: &[u8; 32],
        name: &str,
        peer: SocketAddr,
        now: Instant,
    ) -> (ApprovalDecision, bool) {
        let fp = TrustStore::fingerprint(pubkey);
        // 1) 拒绝记忆：被明确拒绝过的指纹直接拒（不再弹打扰主机）。
        if self.rejected.contains_key(&fp) {
            return (ApprovalDecision::Rejected, false);
        }
        // 2) 按 IP 限速：窗口内超数 → 直接拒（防刷屏/DoS）。
        if self.rate_limited(peer.ip(), now) {
            return (ApprovalDecision::Rejected, false);
        }
        // 3) 进/更新待批准清单。
        let is_new = !self.pending.contains_key(&fp);
        let entry = self
            .pending
            .entry(fp.clone())
            .or_insert_with(|| PendingApproval {
                pubkey: *pubkey,
                name: name.to_string(),
                first_seen: now,
                last_seen: now,
                attempts: 0,
            });
        entry.attempts += 1;
        entry.last_seen = now;
        if !name.is_empty() {
            entry.name = name.to_string();
        }
        (ApprovalDecision::Pending, is_new)
    }

    /// 按 IP 滑动窗口限速：返回 true = 该拒。
    fn rate_limited(&mut self, ip: IpAddr, now: Instant) -> bool {
        let win = self.rate.entry(ip).or_insert(RateWindow {
            start: now,
            count: 0,
        });
        if now.duration_since(win.start) >= Duration::from_secs(RATE_WINDOW_SECS) {
            win.start = now;
            win.count = 0;
        }
        win.count += 1;
        win.count > RATE_MAX_PER_WINDOW
    }

    /// 批准：从待批准清单摘除并返回该条。
    ///
    /// **不直接落信任库**——调用方（UI/接线层）用返回的 pubkey/name 调
    /// `TrustStore::mark_mutual`（其内部 mutate_locked 原子落盘）。分离使本模块保持纯状态机、
    /// 单测无需落盘。
    pub fn approve(&mut self, fingerprint: &str) -> Option<PendingApproval> {
        self.pending.remove(fingerprint)
    }

    /// 拒绝：写入拒绝记忆 + 从待批准清单摘除。返回被摘除的条目（None = 本就不在清单）。
    pub fn reject(&mut self, fingerprint: &str) -> Option<PendingApproval> {
        self.rejected.insert(fingerprint.to_string(), ());
        self.pending.remove(fingerprint)
    }

    /// 当前待批准清单（UI 展示用），按 first_seen 排序（最旧在前）。
    pub fn pending_list(&self) -> Vec<PendingApproval> {
        let mut v: Vec<PendingApproval> = self.pending.values().cloned().collect();
        // clippy::unnecessary_sort_by（lint 建议形态；D8 同族既有警告清理，非本条目逻辑改动）。
        v.sort_by_key(|a| a.first_seen);
        v
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    pub fn is_pending(&self, fingerprint: &str) -> bool {
        self.pending.contains_key(fingerprint)
    }

    pub fn is_rejected(&self, fingerprint: &str) -> bool {
        self.rejected.contains_key(fingerprint)
    }
}

/// 批准一台待批准设备：从清单摘除 + 落信任库（mark_mutual，内部原子落盘）。
/// 批准后该设备重连即 trust_gate 命中 Mutual → 走快速通道（免 PIN：③c 始终请求 + ③b 客户端已在重试）。
/// 「拒绝」对应 [`ApprovalManager::reject`]（写拒绝记忆、不再弹）。④ 批准 UI 的「批准」按钮调本函数、
/// 调完刷新待批准清单。独立成函数（而非 ApprovalManager 方法）：保持状态机纯净、不耦合 TrustStore 落盘。
pub fn approve_device(
    manager: &mut ApprovalManager,
    fingerprint: &str,
) -> hermitix_core::Result<PendingApproval> {
    let entry = manager.approve(fingerprint).ok_or_else(|| {
        hermitix_core::HermitixError::Protocol(format!("没有待批准记录：{fingerprint}"))
    })?;
    TrustStore::load().mark_mutual(&entry.pubkey, &entry.name)?;
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pk(byte: u8) -> [u8; 32] {
        [byte; 32]
    }

    fn peer(port: u16) -> SocketAddr {
        format!("127.0.0.1:{port}").parse().unwrap()
    }

    fn base() -> Instant {
        Instant::now()
    }

    /// ④ 后端：批准一个不在待批准清单的指纹 → 报错（不碰信任库，故无需数据目录隔离）。
    /// 成功路径（approve→mark_mutual→Mutual）由 trust.rs 的 mark_mutual 测试 + 本模块
    /// approve_removes_from_pending 覆盖；approve_device = 两者组合 + 此错误守卫。
    #[test]
    fn approve_device_errors_on_unknown_fingerprint() {
        let mut mgr = ApprovalManager::new();
        let fp = TrustStore::fingerprint(&[42u8; 32]);
        assert!(!mgr.is_pending(&fp), "前提：该指纹不在待批准清单");
        let err = approve_device(&mut mgr, &fp).unwrap_err();
        match err {
            hermitix_core::HermitixError::Protocol(m) => {
                assert!(
                    m.contains("没有待批准记录"),
                    "错误应含『没有待批准记录』：{m}"
                );
            }
            other => panic!("应得 Protocol(没有待批准记录)，实得：{other:?}"),
        }
        assert_eq!(mgr.pending_count(), 0, "错误路径不应改动清单");
    }

    #[test]
    fn unknown_device_goes_pending_and_is_new_once() {
        let mut m = ApprovalManager::new();
        let now = base();
        let (d1, new1) = m.decide(&pk(1), "Phone", peer(4000), now);
        let (d2, new2) = m.decide(&pk(1), "Phone", peer(4001), now + Duration::from_secs(1));
        assert_eq!(d1, ApprovalDecision::Pending);
        assert!(new1, "首次应为新请求（通知 UI）");
        assert_eq!(d2, ApprovalDecision::Pending);
        assert!(!new2, "同指纹重复连接不应再通知 UI");
        assert_eq!(m.pending_count(), 1);
        let list = m.pending_list();
        assert_eq!(list[0].attempts, 2);
        assert_eq!(list[0].name, "Phone");
    }

    #[test]
    fn approve_removes_from_pending() {
        let mut m = ApprovalManager::new();
        let now = base();
        m.decide(&pk(2), "Tablet", peer(4000), now);
        let fp = TrustStore::fingerprint(&pk(2));
        assert!(m.is_pending(&fp));
        let entry = m.approve(&fp).expect("应能取到待批准条目");
        assert_eq!(entry.pubkey, pk(2));
        assert_eq!(entry.name, "Tablet");
        assert!(!m.is_pending(&fp));
        assert_eq!(m.pending_count(), 0);
    }

    #[test]
    fn reject_is_remembered_and_not_reprompted() {
        let mut m = ApprovalManager::new();
        let now = base();
        let fp = TrustStore::fingerprint(&pk(3));
        m.decide(&pk(3), "BadDevice", peer(4000), now);
        m.reject(&fp);
        assert!(m.is_rejected(&fp));
        let (d, new) = m.decide(
            &pk(3),
            "BadDevice",
            peer(4001),
            now + Duration::from_secs(1),
        );
        assert_eq!(d, ApprovalDecision::Rejected);
        assert!(!new);
        assert_eq!(m.pending_count(), 0);
    }

    #[test]
    fn per_ip_rate_limit_rejects_beyond_threshold() {
        let mut m = ApprovalManager::new();
        let now = base();
        let mk = |port: u16| format!("10.0.0.9:{port}").parse().unwrap();
        for i in 0..RATE_MAX_PER_WINDOW {
            let (d, _) = m.decide(&pk(100 + i as u8), "x", mk((5000 + i) as u16), now);
            assert_eq!(d, ApprovalDecision::Pending, "窗口内第 {i} 次应放行");
        }
        let (d, _) = m.decide(&pk(200), "x", mk(5100), now);
        assert_eq!(d, ApprovalDecision::Rejected, "超阈值应被限速");
    }

    #[test]
    fn rate_window_resets_after_expiry() {
        let mut m = ApprovalManager::new();
        let now = base();
        let mk = |port: u16| format!("10.0.0.8:{port}").parse().unwrap();
        for i in 0..RATE_MAX_PER_WINDOW {
            m.decide(&pk(10 + i as u8), "x", mk((5000 + i) as u16), now);
        }
        assert_eq!(
            m.decide(&pk(50), "x", mk(5100), now).0,
            ApprovalDecision::Rejected
        );
        let later = now + Duration::from_secs(RATE_WINDOW_SECS + 1);
        assert_eq!(
            m.decide(&pk(51), "x", mk(5101), later).0,
            ApprovalDecision::Pending
        );
    }
}
