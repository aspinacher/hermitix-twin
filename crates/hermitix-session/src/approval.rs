//! 主机侧批准管理器（session 层，阶段2a「主机审批协议」）。
//!
//! Moonlight 式「主机审批列表」的协议状态机：陌生设备（信任库不认其公钥）连接时
//! 进**待批准清单**（设备名 + 指纹 + 时间戳），握手**挂起**等待主机裁决——
//! 批准 → 互信落账（mark_mutual）+ 挂起的握手继续（此后 trust_fast）；
//! 拒绝 → 客户端收拒绝（REJECT detail=0x02「主机拒绝」）+ 拒绝记忆（同指纹不再弹）；
//! 超时（默认 [`DEFAULT_APPROVAL_TIMEOUT`]，可注入测试）→ 客户端收超时拒绝（detail=0x03）。
//!
//! 本管理器是**协议层**状态机（挂起/唤醒 + 落账一体：approve 即完成互信落账），
//! 供主机应用直接消费；防骚扰双护栏（拒绝记忆 + 按 IP 限速）内建于 [`Self::route`]。
//!
//! 线程安全：`state` 全锁；`approve`/`reject` 由主机 UI 线程调用，`route` 由 accept
//! 线程调用；挂起方持 `Receiver`（随握手线程栈），管理器只持 `Sender`（Send+Sync）。
//!
//! ## 阶段2b（twin UI）消费面
//! - `list_pending()`：审批卡片数据源（设备名/指纹/时间戳/尝试次数，最旧在前）；
//! - `approve(指纹)`：批准按钮——互信落账 + 挂起握手继续 + 会话建立，一步到位；
//! - `reject(指纹)`：拒绝按钮——客户端收拒绝 + 拒绝记忆。

use crate::trust::TrustStore;
use hermitix_core::HermitixError;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// 默认批准等待窗口：主机 60 秒内未裁决 → 客户端收超时拒绝。
pub const DEFAULT_APPROVAL_TIMEOUT: Duration = Duration::from_secs(60);

/// 限速窗口（秒）：同一 IP 的批准请求计数周期。
const RATE_WINDOW_SECS: u64 = 60;
/// 限速阈值：同 IP 窗口内超过此数 → 直接拒（不弹，防刷屏/DoS）。
const RATE_MAX_PER_WINDOW: u32 = 5;

/// 一条待批准请求（UI 展示 + 批准/拒绝寻址）。
#[derive(Debug, Clone)]
pub struct PendingApproval {
    /// 公钥指纹（32 字符 hex）：批准/拒绝的寻址键，也是 UI 展示的身份锚点。
    pub fingerprint: String,
    /// 对端长期公钥（互信落账用；UI 无需展示）。
    pub pubkey: [u8; 32],
    /// 设备名（对端自报，仅展示，不作信任判据）。
    pub name: String,
    /// 对端地址（展示/排查用；不作信任判据）。
    pub peer: SocketAddr,
    /// 首次请求时间（UI 排序：最旧在前）。
    pub requested_at: SystemTime,
    /// 最近一次请求时间（客户端重试刷新）。
    pub last_seen: SystemTime,
    /// 同指纹累计请求数（UI 展示：该设备试了几次）。
    pub attempts: u32,
}

impl PendingApproval {
    fn from_internal(p: &InternalPending) -> Self {
        Self {
            fingerprint: TrustStore::fingerprint(&p.pubkey),
            pubkey: p.pubkey,
            name: p.name.clone(),
            peer: p.peer,
            requested_at: p.requested_at,
            last_seen: p.last_seen,
            attempts: p.attempts,
        }
    }
}

/// 挂起握手的裁决结果（管理器 → accept 线程）。
#[derive(Debug, Clone, Copy)]
pub(crate) enum HoldOutcome {
    /// 主机批准：互信已落账，握手继续。
    Approved,
    /// 主机拒绝：回 REJECT+detail=0x02。
    Rejected,
    /// 批准等待超时：回 REJECT+detail=0x03（responder 侧 recv 超时产生）。
    TimedOut,
}

/// [`ApprovalManager::route`] 的路由结果。
pub(crate) enum HoldRoute {
    /// 拒绝记忆/限速命中：不弹，直接拒。
    Rejected,
    /// 已进待批准清单：accept 线程持 receiver 挂起等待裁决。
    Wait(Receiver<HoldOutcome>),
}

struct InternalPending {
    pubkey: [u8; 32],
    name: String,
    peer: SocketAddr,
    requested_at: SystemTime,
    last_seen: SystemTime,
    attempts: u32,
    /// 挂起握手的唤醒端；同指纹重连替换（旧挂起方按断连→超时处理）。
    waiter: Option<Sender<HoldOutcome>>,
}

#[derive(Debug, Clone, Copy)]
struct RateWindow {
    start: Instant,
    count: u32,
}

#[derive(Default)]
struct State {
    /// key = 公钥指纹。
    pending: BTreeMap<String, InternalPending>,
    /// 拒绝记忆：主机明确拒绝过的指纹（不再弹）。
    rejected: BTreeSet<String>,
    /// 按 IP 限速窗口。
    rate: BTreeMap<IpAddr, RateWindow>,
}

/// 批准管理器：待批准清单 + 挂起唤醒 + 拒绝记忆 + 按 IP 限速。
///
/// 状态必须跨连接存活：在 accept 循环外建一次、`Arc` 共享——否则刚进待批准的
/// 设备会随 responder 重建而丢记录。
pub struct ApprovalManager {
    state: Mutex<State>,
    /// 批准等待窗口（挂起握手的超时，responder 侧 recv_timeout 消费）。
    timeout: Duration,
}

impl Default for ApprovalManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ApprovalManager {
    /// 新建：默认窗口 [`DEFAULT_APPROVAL_TIMEOUT`]（60s）。
    pub fn new() -> Self {
        Self::with_timeout(DEFAULT_APPROVAL_TIMEOUT)
    }

    /// 新建并注入批准等待窗口（回环测试用短窗口；生产用默认 60s）。
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            state: Mutex::new(State::default()),
            timeout,
        }
    }

    /// 当前批准等待窗口（responder 发 HOLD 帧携带、recv 超时消费）。
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// 当前待批准清单（UI 展示用），按首次请求时间排序（最旧在前）。
    pub fn list_pending(&self) -> Vec<PendingApproval> {
        let st = self.lock_state();
        let mut v: Vec<PendingApproval> = st
            .pending
            .values()
            .map(PendingApproval::from_internal)
            .collect();
        // 时间相同按指纹 tiebreak：排序稳定、UI 刷新不跳序。
        v.sort_by(|a, b| {
            a.requested_at
                .cmp(&b.requested_at)
                .then_with(|| a.fingerprint.cmp(&b.fingerprint))
        });
        v
    }

    /// 待批准条目数（UI 角标）。
    pub fn pending_count(&self) -> usize {
        self.lock_state().pending.len()
    }

    /// 该指纹是否仍在待批准清单。
    pub fn is_pending(&self, fingerprint: &str) -> bool {
        self.lock_state().pending.contains_key(fingerprint)
    }

    /// 该指纹是否已被主机明确拒绝（拒绝记忆）。
    pub fn is_rejected(&self, fingerprint: &str) -> bool {
        self.lock_state().rejected.contains(fingerprint)
    }

    /// 批准：互信落账（mark_mutual，内部锁内重读 + 原子落盘）+ 摘除条目 + 唤醒挂起握手。
    ///
    /// 批准后该设备重连即 trust_gate 命中 Mutual → 互信快速通道（免 PIN）。
    /// 落账先于唤醒：落盘失败则保留条目返回错误（用户可重试），挂起握手等到超时为止。
    pub fn approve(&self, fingerprint: &str) -> hermitix_core::Result<PendingApproval> {
        // ① 快照（不摘除）：无记录 → 错误（不碰信任库）。
        let (pubkey, name) = {
            let st = self.lock_state();
            match st.pending.get(fingerprint) {
                Some(p) => (p.pubkey, p.name.clone()),
                None => {
                    return Err(HermitixError::Protocol(format!(
                        "没有待批准记录：{fingerprint}"
                    )));
                }
            }
        };
        // ② 互信落账（此后 trust_fast）；失败 → 条目保留，用户可重试。
        TrustStore::load().mark_mutual(&pubkey, &name)?;
        // ③ 摘除 + 唤醒挂起的握手。与超时竞态时条目可能已不在——互信记录无害，
        //   如实报「不在清单」（挂起方已按超时收场）。
        let mut st = self.lock_state();
        match st.pending.remove(fingerprint) {
            Some(mut p) => {
                if let Some(tx) = p.waiter.take() {
                    let _ = tx.send(HoldOutcome::Approved);
                }
                Ok(PendingApproval::from_internal(&p))
            }
            None => Err(HermitixError::Protocol(format!(
                "没有待批准记录（可能已超时移除）：{fingerprint}"
            ))),
        }
    }

    /// 拒绝：写拒绝记忆（该指纹不再弹）+ 摘除条目 + 唤醒挂起握手（收拒绝）。
    ///
    /// 返回被摘除的条目（None = 本就不在清单——拒绝记忆仍然写入，预拒同样生效）。
    pub fn reject(&self, fingerprint: &str) -> Option<PendingApproval> {
        let mut st = self.lock_state();
        st.rejected.insert(fingerprint.to_string());
        st.pending.remove(fingerprint).map(|mut p| {
            if let Some(tx) = p.waiter.take() {
                let _ = tx.send(HoldOutcome::Rejected);
            }
            PendingApproval::from_internal(&p)
        })
    }

    /// responder 的「陌生设备」路由（仅批准模式主机：PIN 空 + 注入本管理器时由
    /// accept 调用）：拒绝记忆/限速命中 → [`HoldRoute::Rejected`]；否则进/更新
    /// 待批准清单并返回挂起 receiver。
    pub(crate) fn route(&self, pubkey: &[u8; 32], name: &str, peer: SocketAddr) -> HoldRoute {
        let fp = TrustStore::fingerprint(pubkey);
        let mut st = self.lock_state();
        let now = Instant::now();
        // 1) 拒绝记忆：被明确拒绝过的指纹直接拒（不再弹打扰主机）。
        if st.rejected.contains(&fp) {
            return HoldRoute::Rejected;
        }
        // 2) 按 IP 限速：窗口内超数 → 直接拒（防刷屏/DoS）。
        if Self::rate_limited(&mut st, peer.ip(), now) {
            return HoldRoute::Rejected;
        }
        // 3) 进/更新待批准清单 + 建挂起 waiter。
        let entry = st
            .pending
            .entry(fp.clone())
            .or_insert_with(|| InternalPending {
                pubkey: *pubkey,
                name: name.to_string(),
                peer,
                requested_at: SystemTime::now(),
                last_seen: SystemTime::now(),
                attempts: 0,
                waiter: None,
            });
        entry.attempts += 1;
        entry.last_seen = SystemTime::now();
        // 重连刷新对端地址（最近一次连接才是 UI 该显示的）。
        entry.peer = peer;
        if !name.is_empty() {
            entry.name = name.to_string();
        }
        let (tx, rx) = mpsc::channel();
        // 同指纹重连替换旧 waiter：旧挂起方 recv 得断连 → 按超时收场。
        entry.waiter = Some(tx);
        HoldRoute::Wait(rx)
    }

    /// 批准等待超时的清理：摘除待批准条目（**不写拒绝记忆**——超时 ≠ 拒绝，
    /// 设备可重试再弹）。responder 在 recv_timeout 触发 / waiter 断连时调用。
    pub(crate) fn expire(&self, pubkey: &[u8; 32]) {
        let fp = TrustStore::fingerprint(pubkey);
        let mut st = self.lock_state();
        st.pending.remove(&fp);
    }

    /// 按 IP 滑动窗口限速：返回 true = 该拒。
    fn rate_limited(st: &mut State, ip: IpAddr, now: Instant) -> bool {
        let win = st.rate.entry(ip).or_insert(RateWindow {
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

    fn lock_state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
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

    /// 纯状态机单测不触盘：route/reject/list/限速；approve 的落账路径由
    /// tests_approval.rs 的回环用例（隔离数据目录）覆盖。

    #[test]
    fn defaults_and_timeout_injection() {
        let m = ApprovalManager::new();
        assert_eq!(m.timeout(), DEFAULT_APPROVAL_TIMEOUT);
        let short = ApprovalManager::with_timeout(Duration::from_millis(250));
        assert_eq!(short.timeout(), Duration::from_millis(250));
    }

    #[test]
    fn route_registers_pending_with_display_fields() {
        let m = ApprovalManager::new();
        let fp = TrustStore::fingerprint(&pk(1));
        assert!(matches!(
            m.route(&pk(1), "书房-笔记本", peer(4000)),
            HoldRoute::Wait(_)
        ));
        assert!(m.is_pending(&fp));
        assert_eq!(m.pending_count(), 1);
        let list = m.list_pending();
        assert_eq!(list[0].name, "书房-笔记本");
        assert_eq!(list[0].fingerprint, fp);
        assert_eq!(list[0].attempts, 1);
    }

    #[test]
    fn reconnection_updates_same_entry() {
        let m = ApprovalManager::new();
        drop(m.route(&pk(2), "Phone", peer(4000)));
        drop(m.route(&pk(2), "Phone", peer(4001)));
        assert_eq!(m.pending_count(), 1, "同指纹只一条");
        assert_eq!(m.list_pending()[0].attempts, 2);
        assert_eq!(m.list_pending()[0].peer.port(), 4001, "条目刷新到最近连接");
    }

    #[test]
    fn reject_is_remembered_and_not_reprompted() {
        let m = ApprovalManager::new();
        let fp = TrustStore::fingerprint(&pk(3));
        drop(m.route(&pk(3), "BadDevice", peer(4000)));
        let entry = m.reject(&fp).expect("reject 应取到待批准条目");
        assert_eq!(entry.name, "BadDevice");
        assert!(m.is_rejected(&fp));
        assert!(!m.is_pending(&fp));
        // 同指纹再连：拒绝记忆 → 直接拒（不再弹）。
        assert!(matches!(
            m.route(&pk(3), "BadDevice", peer(4001)),
            HoldRoute::Rejected
        ));
        // 预拒（本就不在清单）：拒绝记忆同样写入。
        let fp2 = TrustStore::fingerprint(&pk(9));
        assert!(m.reject(&fp2).is_none());
        assert!(m.is_rejected(&fp2));
    }

    #[test]
    fn per_ip_rate_limit_rejects_beyond_threshold() {
        let m = ApprovalManager::new();
        let mk = |port: u16| format!("10.0.0.9:{port}").parse().unwrap();
        for i in 0..RATE_MAX_PER_WINDOW {
            let routed = m.route(&pk(100 + i as u8), "x", mk((5000 + i) as u16));
            assert!(
                matches!(routed, HoldRoute::Wait(_)),
                "窗口内第 {i} 次应放行"
            );
        }
        assert!(
            matches!(m.route(&pk(200), "x", mk(5100)), HoldRoute::Rejected),
            "超阈值应被限速"
        );
        // 不同 IP 不受牵连。
        let other: SocketAddr = "10.0.1.1:5000".parse().unwrap();
        assert!(matches!(m.route(&pk(201), "x", other), HoldRoute::Wait(_)));
    }

    #[test]
    fn approve_unknown_fingerprint_errors_before_trust_write() {
        let m = ApprovalManager::new();
        let fp = TrustStore::fingerprint(&pk(42));
        assert!(!m.is_pending(&fp), "前提：该指纹不在待批准清单");
        let err = m.approve(&fp).unwrap_err();
        match err {
            HermitixError::Protocol(msg) => {
                assert!(
                    msg.contains("没有待批准记录"),
                    "错误应含『没有待批准记录』：{msg}"
                );
            }
            other => panic!("应得 Protocol(没有待批准记录)，实得：{other:?}"),
        }
        assert_eq!(m.pending_count(), 0, "错误路径不应改动清单");
    }
}
