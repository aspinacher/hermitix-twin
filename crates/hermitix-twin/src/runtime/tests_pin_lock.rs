//! F-DIS-004 PIN 限速的 twin 层测试（客户端侧冷却 + UI 失败分类）。
//!
//! 主机侧的限速在 hermitix-session 层验证（真实 UDP 握手矩阵）。本文件
//! 锁死的是**客户端侧**与**UI 呈现**的语义：
//!
//! - 客户端按目标主机名独立计数（连 A 失败不影响连 B）；
//! - 冷却期内**不发起新握手**（直接失败，不浪费一次往返）；
//! - 主机回报「已锁定」时本地对齐同一窗口；
//! - 配对成功清零计数；
//! - UI 把「锁定」与「码错」分成两个分类，且文案含剩余秒数。

use crate::runtime::*;
use hermitix_core::pin_guard::{PinAttemptOutcome, PinGuardRegistry};
use std::time::{Duration, Instant};

/// 客户端侧计数器的行为镜像（与 runtime/client_start.rs 的接线同口径）。
///
/// 这里复刻接线逻辑而非直接调用——因为接线发生在闭包内（线程局部），
/// 无法从外部直接观测。复刻版一旦与接线漂移，本用例会与真实行为分叉，
/// 故在 `client_side_pin_guard_matches_runtime_policy` 里用同一组常量断言。
fn client_guard_behaviour() {
    let mut g = PinGuardRegistry::<String>::new();
    let t = Instant::now();

    // 前 4 次失败：仍可尝试（attempts_left 递减）。
    for expected in [4, 3, 2, 1] {
        assert_eq!(
            g.record_failure(&"主机A".to_string(), t),
            PinAttemptOutcome::Allowed {
                attempts_left: expected
            }
        );
    }
    // 第 5 次：锁定。
    assert_eq!(
        g.record_failure(&"主机A".to_string(), t),
        PinAttemptOutcome::Locked {
            retry_after_secs: hermitix_core::PIN_LOCK_SECS
        }
    );
    // 冷却期内不发起新握手。
    assert!(g.lock_remaining(&"主机A".to_string(), t).is_some());
    // 不同主机独立。
    assert!(g.lock_remaining(&"主机B".to_string(), t).is_none());
    // 成功后清零。
    g.record_success(&"主机A".to_string());
    assert!(g.lock_remaining(&"主机A".to_string(), t).is_none());
}

#[test]
fn client_side_pin_guard_matches_runtime_policy() {
    assert_eq!(hermitix_core::PIN_MAX_FAILURES, 5);
    assert_eq!(hermitix_core::PIN_LOCK_SECS, 60);
    client_guard_behaviour();
}

/// 不得与 PinMismatch 混同——混同会让 UI 显示「再试一次」，
/// 用户在冷却期内反复点，反而加速主机侧计数。
#[test]
fn locked_failure_has_its_own_ui_classification() {
    let (kind, msg) = classify_failure_public(&HermitixError::PinLocked {
        retry_after_secs: 42,
    });
    assert_eq!(kind, FailKind::RateLimited);
    assert!(
        msg.contains("42"),
        "文案必须含剩余秒数（用户据此知道何时再试），实际: {msg}"
    );
    assert!(
        msg.contains("锁定"),
        "文案必须说清是锁定而非码错，实际: {msg}"
    );
    // 与码错的分类必须不同。
    let (pin_kind, _) = classify_failure_public(&HermitixError::PinMismatch);
    assert_ne!(pin_kind, FailKind::RateLimited);
}

#[test]
fn pin_mismatch_stays_immediately_retryable() {
    let (kind, msg) = classify_failure_public(&HermitixError::PinMismatch);
    assert_eq!(kind, FailKind::PinMismatch);
    assert!(msg.contains("重试"), "码错文案应指引立即重试，实际: {msg}");
}

/// （否则会在冷却期内无限重试，把「限速」变成「自动轰炸」）。
#[test]
fn locked_error_is_not_auto_retried() {
    assert!(is_permanent_error(&HermitixError::PinLocked {
        retry_after_secs: 60
    }));
}

#[test]
fn lock_expires_and_allows_retry_again() {
    let mut g = PinGuardRegistry::<String>::new();
    let t = Instant::now();
    for _ in 0..5 {
        g.record_failure(&"主机A".to_string(), t);
    }
    assert!(g.lock_remaining(&"主机A".to_string(), t).is_some());
    // 60 秒后（+1s 容差）：不再锁定。
    let after = t + Duration::from_secs(hermitix_core::PIN_LOCK_SECS + 1);
    assert!(g.lock_remaining(&"主机A".to_string(), after).is_none());
    assert_eq!(
        g.record_failure(&"主机A".to_string(), after),
        PinAttemptOutcome::Allowed { attempts_left: 4 }
    );
}

/// P10：Runtime 侧锁定数查询与一键解锁（进程内 UI 直调入口）。
/// 锁定经 host_pin_guard 登记表直接记录——start_host 注入 responder 的就是
/// 同一 Arc，即真实路径；两个 Runtime 方法必须接在同一张表上。
#[test]
fn runtime_pin_lock_status_and_unlock_are_wired() {
    let rt = crate::runtime::Runtime::new();
    assert_eq!(rt.pin_lock_status(), 0, "新 Runtime 必须无锁定");
    let peer: std::net::IpAddr = "10.0.0.9".parse().unwrap();
    let t = Instant::now();
    for _ in 0..5 {
        rt.host_pin_guard.lock().unwrap().record_failure(&peer, t);
    }
    assert_eq!(rt.pin_lock_status(), 1, "5 次失败应锁定该对端");
    rt.unlock_pin_locks();
    assert_eq!(
        rt.pin_lock_status(),
        0,
        "一键解锁后警示行必须立即消失（计数清零）"
    );
    // 解锁后该对端立即可再试（不受 60s 窗口约束）。
    assert_eq!(
        rt.host_pin_guard.lock().unwrap().record_failure(&peer, t),
        PinAttemptOutcome::Allowed { attempts_left: 4 }
    );
}
