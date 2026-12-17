//! PIN 尝试限速（F-DIS-004）：连续 N 次错误锁定 T 秒。
//!
//! 但实现里主机每次失败都只是「已拒绝（继续等待）」、客户端失败后立刻能再提交
//! 正确形状的 6 位码——**无限次尝试**，等于没有限速。
//!
//! 本模块给出唯一裁决口径，**双方各自一份**：
//!
//! - 主机侧：按对端 IP 计数（防真实爆破——攻击者是客户端）；
//! - 客户端侧：按目标主机计数（防锁定期反复发握手、给出可见倒计时）。
//!
//! 两者共用同一状态机与同一组常量，保证口径一致；差异只在「键」是什么。
//!
//! 时间一律**外部注入**（`Instant` 参数），因此测试无需 sleep 即可覆盖
//! 「到期恢复」这类时间相关分支。

use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

/// 连续失败达到该次数即锁定（F-DIS-004「限 5 次」）。
pub const PIN_MAX_FAILURES: u32 = 5;
/// 锁定时长（F-DIS-004「锁定 60s」）。
pub const PIN_LOCK_SECS: u64 = 60;

/// 一次 PIN 尝试的裁决结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinAttemptOutcome {
    /// 未达阈值，可继续尝试；`attempts_left` = 剩余允许次数。
    Allowed { attempts_left: u32 },
    /// 已达阈值并进入锁定；`retry_after_secs` = 剩余锁定秒数。
    Locked { retry_after_secs: u64 },
}

/// 单个对端（单个键）的 PIN 尝试状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PinAttemptState {
    failures: u32,
    locked_until: Option<Instant>,
}

impl PinAttemptState {
    /// 新建（无失败、未锁定）。
    pub const fn new() -> Self {
        Self {
            failures: 0,
            locked_until: None,
        }
    }

    /// 累计失败次数（锁定后归零——锁定窗口结束时重新从 0 起算）。
    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// 是否处于锁定中；**已过锁定窗口即视为未锁定**（到期自动恢复）。
    pub fn is_locked(&mut self, now: Instant) -> bool {
        self.lock_remaining(now).is_some()
    }

    /// 剩余锁定时长；`None` = 未锁定。过期时同时清零计数。
    pub fn lock_remaining(&mut self, now: Instant) -> Option<Duration> {
        match self.locked_until {
            Some(until) if now < until => Some(until - now),
            Some(_) => {
                // 到期：锁定解除，失败计数重新从 0 起算。
                self.locked_until = None;
                self.failures = 0;
                None
            }
            None => None,
        }
    }

    /// 记录一次失败并给出裁决。
    ///
    /// - 未达阈值 → `Allowed { attempts_left }`（剩余次数 = 阈值 - 累计失败）；
    /// - 达到阈值 → 进入锁定并返回 `Locked { retry_after_secs }`；
    /// - 已在锁定期内再失败 → **不延长锁定**（避免被无限续期），仍返回 Locked。
    pub fn record_failure(
        &mut self,
        now: Instant,
        max_failures: u32,
        lock: Duration,
    ) -> PinAttemptOutcome {
        if let Some(remaining) = self.lock_remaining(now) {
            return PinAttemptOutcome::Locked {
                retry_after_secs: remaining.as_secs().max(1),
            };
        }
        self.failures += 1;
        if self.failures >= max_failures {
            self.locked_until = Some(now + lock);
            // 锁定窗口内不再累计；窗口结束后从 0 重新起算。
            self.failures = 0;
            PinAttemptOutcome::Locked {
                retry_after_secs: lock.as_secs().max(1),
            }
        } else {
            PinAttemptOutcome::Allowed {
                attempts_left: max_failures - self.failures,
            }
        }
    }

    /// 成功一次 → 失败计数与锁定同时清零（成功即证明凭据正确）。
    pub fn record_success(&mut self) {
        self.failures = 0;
        self.locked_until = None;
    }

    /// P10：显式解锁（本地操作者动作）——锁定时长与失败计数一并清零。
    ///
    /// 语义区别于另两条恢复路径：到期恢复是自动的（时间驱动），record_success
    /// 是凭据已证明正确；本方法是「操作者负责、立即恢复可试」的唯一入口，
    /// 不设时间条件。
    pub fn unlock(&mut self) {
        self.locked_until = None;
        self.failures = 0;
    }
}

/// 多键 PIN 尝试登记表（主机按对端 IP、客户端按目标主机名）。
#[derive(Debug, Clone)]
pub struct PinGuardRegistry<K> {
    max_failures: u32,
    lock: Duration,
    peers: HashMap<K, PinAttemptState>,
}

impl<K> PinGuardRegistry<K>
where
    K: Eq + Hash + Clone,
{
    /// 默认策略（F-DIS-004：5 次 / 60s）。
    pub fn new() -> Self {
        Self::with_policy(PIN_MAX_FAILURES, Duration::from_secs(PIN_LOCK_SECS))
    }

    /// 指定策略（测试用短窗口；生产走 `new()`）。
    pub fn with_policy(max_failures: u32, lock: Duration) -> Self {
        Self {
            max_failures: max_failures.max(1),
            lock,
            peers: HashMap::new(),
        }
    }

    /// 查询某键的剩余锁定时长；`None` = 未锁定。
    pub fn lock_remaining(&mut self, key: &K, now: Instant) -> Option<Duration> {
        self.peers
            .entry(key.clone())
            .or_default()
            .lock_remaining(now)
    }

    /// 记录一次失败并给出裁决。
    pub fn record_failure(&mut self, key: &K, now: Instant) -> PinAttemptOutcome {
        let max_failures = self.max_failures;
        let lock = self.lock;
        self.peers
            .entry(key.clone())
            .or_default()
            .record_failure(now, max_failures, lock)
    }

    /// 外部权威（主机）判定已锁定 → 本地同步该锁定窗口。
    ///
    /// 客户端收到主机的锁定信号时用它对齐本地冷却，避免继续发握手。
    pub fn lock_for(&mut self, key: &K, now: Instant, duration: Duration) {
        let state = self.peers.entry(key.clone()).or_default();
        state.locked_until = Some(now + duration);
        // 锁定窗口内失败计数不再累计（窗口结束从 0 重新起算）。
        state.failures = 0;
    }

    /// 成功一次 → 清零该键的状态。
    pub fn record_success(&mut self, key: &K) {
        self.peers.entry(key.clone()).or_default().record_success();
    }

    /// 当前处于锁定中的对端数量（UI 状态查询；时间注入循本模块惯例）。
    ///
    /// 锁定窗口已过、尚未被惰性清理的条目**不计入**（过期即不再锁定）。
    pub fn locked_peer_count(&self, now: Instant) -> usize {
        self.peers
            .values()
            .filter(|s| s.locked_until.is_some_and(|until| now < until))
            .count()
    }

    /// P10：一键解锁（本地操作者显式动作）——清空全部键（锁定时长+失败计数）。
    ///
    /// 远程对端无路径触发：仅 in-process UI 直调可达（twin 侧分享本机页）。
    pub fn unlock_all(&mut self) {
        self.peers.clear();
    }

    /// 该键累计失败次数（用于提示剩余尝试次数）。
    pub fn failures(&self, key: &K) -> u32 {
        self.peers.get(key).map(|s| s.failures()).unwrap_or(0)
    }

    /// 当前登记的键数量（用于确认状态表不会无限膨胀的观测点）。
    pub fn tracked_keys(&self) -> usize {
        self.peers.len()
    }
}

impl<K> Default for PinGuardRegistry<K>
where
    K: Eq + Hash + Clone,
{
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> Instant {
        Instant::now()
    }

    #[test]
    fn failures_below_threshold_stay_allowed() {
        let t = now();
        let mut s = PinAttemptState::new();
        for expected_left in [4, 3, 2, 1] {
            assert_eq!(
                s.record_failure(t, PIN_MAX_FAILURES, Duration::from_secs(PIN_LOCK_SECS)),
                PinAttemptOutcome::Allowed {
                    attempts_left: expected_left
                }
            );
        }
        assert!(!s.is_locked(t));
    }

    #[test]
    fn fifth_failure_locks_for_sixty_seconds() {
        let t = now();
        let mut s = PinAttemptState::new();
        for _ in 0..4 {
            s.record_failure(t, PIN_MAX_FAILURES, Duration::from_secs(PIN_LOCK_SECS));
        }
        assert_eq!(
            s.record_failure(t, PIN_MAX_FAILURES, Duration::from_secs(PIN_LOCK_SECS)),
            PinAttemptOutcome::Locked {
                retry_after_secs: PIN_LOCK_SECS
            }
        );
        assert!(s.is_locked(t));
        assert!(s.lock_remaining(t).is_some());
    }

    #[test]
    fn failures_during_lock_do_not_extend_it() {
        let t = now();
        let mut s = PinAttemptState::new();
        for _ in 0..5 {
            s.record_failure(t, PIN_MAX_FAILURES, Duration::from_secs(PIN_LOCK_SECS));
        }
        let before = s.lock_remaining(t).unwrap();
        let outcome = s.record_failure(t, PIN_MAX_FAILURES, Duration::from_secs(PIN_LOCK_SECS));
        assert!(matches!(outcome, PinAttemptOutcome::Locked { .. }));
        let after = s.lock_remaining(t).unwrap();
        assert!(
            after <= before,
            "锁定时间不得被续期：{before:?} → {after:?}"
        );
    }

    #[test]
    fn lock_expires_and_counter_resets() {
        let t = now();
        let mut s = PinAttemptState::new();
        for _ in 0..5 {
            s.record_failure(t, PIN_MAX_FAILURES, Duration::from_secs(PIN_LOCK_SECS));
        }
        assert!(s.is_locked(t));
        let after_expiry = t + Duration::from_secs(PIN_LOCK_SECS + 1);
        assert!(!s.is_locked(after_expiry), "到期后必须恢复");
        assert_eq!(s.failures(), 0, "到期后失败计数归零");
        assert_eq!(
            s.record_failure(
                after_expiry,
                PIN_MAX_FAILURES,
                Duration::from_secs(PIN_LOCK_SECS)
            ),
            PinAttemptOutcome::Allowed { attempts_left: 4 }
        );
    }

    #[test]
    fn success_clears_failure_count() {
        let t = now();
        let mut s = PinAttemptState::new();
        for _ in 0..3 {
            s.record_failure(t, PIN_MAX_FAILURES, Duration::from_secs(PIN_LOCK_SECS));
        }
        assert_eq!(s.failures(), 3);
        s.record_success();
        assert_eq!(s.failures(), 0);
        assert!(!s.is_locked(t));
    }

    #[test]
    fn different_keys_have_independent_counters() {
        let t = now();
        let mut g = PinGuardRegistry::<String>::new();
        for _ in 0..5 {
            g.record_failure(&"host-a".to_string(), t);
        }
        assert!(g.lock_remaining(&"host-a".to_string(), t).is_some());
        assert!(
            g.lock_remaining(&"host-b".to_string(), t).is_none(),
            "另一台主机不得被连带锁定"
        );
        assert_eq!(
            g.record_failure(&"host-b".to_string(), t),
            PinAttemptOutcome::Allowed { attempts_left: 4 }
        );
    }

    #[test]
    fn success_only_clears_its_own_key() {
        let t = now();
        let mut g = PinGuardRegistry::<String>::new();
        g.record_failure(&"a".to_string(), t);
        g.record_failure(&"b".to_string(), t);
        g.record_success(&"a".to_string());
        assert_eq!(g.failures(&"a".to_string()), 0);
        assert_eq!(g.failures(&"b".to_string()), 1);
    }

    #[test]
    fn external_lock_is_mirrored_locally() {
        let t = now();
        let mut g = PinGuardRegistry::<String>::new();
        g.lock_for(&"host-a".to_string(), t, Duration::from_secs(60));
        let remaining = g
            .lock_remaining(&"host-a".to_string(), t)
            .expect("外部锁定必须生效");
        assert!(remaining.as_secs() >= 59);
        assert!(g.lock_remaining(&"host-b".to_string(), t).is_none());
    }

    /// 默认策略常量必须与需求 F-DIS-004 一致（5 次 / 60s）。
    #[test]
    fn default_policy_matches_requirement() {
        assert_eq!(PIN_MAX_FAILURES, 5);
        assert_eq!(PIN_LOCK_SECS, 60);
    }

    /// P10：显式解锁后立即可再试（不等 60s 窗口）。
    #[test]
    fn unlock_clears_lock_and_failures() {
        let t = now();
        let mut s = PinAttemptState::new();
        for _ in 0..5 {
            s.record_failure(t, PIN_MAX_FAILURES, Duration::from_secs(PIN_LOCK_SECS));
        }
        assert!(s.is_locked(t));
        s.unlock();
        assert!(!s.is_locked(t), "显式解锁后不得仍处锁定");
        assert_eq!(s.failures(), 0, "显式解锁后失败计数归零");
        assert_eq!(
            s.record_failure(t, PIN_MAX_FAILURES, Duration::from_secs(PIN_LOCK_SECS)),
            PinAttemptOutcome::Allowed { attempts_left: 4 },
            "解锁后必须立即可重试（不等窗口到期）"
        );
    }

    /// P10：unlock_all 清全部键；到期恢复与显式解锁互不干扰（时间注入，免 sleep）。
    #[test]
    fn unlock_all_clears_every_peer_and_expiry_still_works() {
        let t = now();
        let mut g = PinGuardRegistry::<String>::new();
        for _ in 0..5 {
            g.record_failure(&"a".to_string(), t);
            g.record_failure(&"b".to_string(), t);
        }
        assert_eq!(g.locked_peer_count(t), 2);
        g.unlock_all();
        assert_eq!(g.locked_peer_count(t), 0);
        assert_eq!(g.tracked_keys(), 0, "unlock_all 清空全部键");
        // 解锁后再锁定：到期自动恢复路径不受显式解锁影响。
        for _ in 0..5 {
            g.record_failure(&"a".to_string(), t);
        }
        assert_eq!(g.locked_peer_count(t), 1);
        let after = t + Duration::from_secs(PIN_LOCK_SECS + 1);
        assert_eq!(g.locked_peer_count(after), 0, "到期后不得计入锁定数");
        assert!(g.lock_remaining(&"a".to_string(), after).is_none());
    }

    /// locked_peer_count 只数「当前锁定」：未达阈值的失败与已过期条目都不计。
    #[test]
    fn locked_peer_count_excludes_unlocked_and_expired() {
        let t = now();
        let mut g = PinGuardRegistry::<String>::new();
        g.record_failure(&"a".to_string(), t); // 1 次失败：未锁定，不计
        for _ in 0..5 {
            g.record_failure(&"b".to_string(), t);
        }
        assert_eq!(g.locked_peer_count(t), 1, "只有 b 在锁定中");
        let after = t + Duration::from_secs(PIN_LOCK_SECS + 1);
        assert_eq!(g.locked_peer_count(after), 0, "b 到期后不计");
    }
}
