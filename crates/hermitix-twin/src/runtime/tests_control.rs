//! 协议 §12 控制权仲裁的单元测试（默认单控制者 + 空闲 60 s 自动让出）。
//!
//! 锁死：首台设备取得控制权；同一台继续放行；另一台在**活跃**控制器持有时被拒；
//! 控制器空闲满 60s 后控制权**自动让出**，另一台的输入随即被接受。

use super::*;
use std::time::{Duration, Instant};

/// 正例：首台成为控制器，同一台持续放行。
#[test]
fn first_peer_becomes_controller_and_keeps_it() {
    let mut state = ControlState::default();
    let now = Instant::now();
    assert_eq!(
        decide_control(&mut state, "fp-a", now),
        ControlDecision::Allow { took_over: false }
    );
    assert_eq!(
        decide_control(&mut state, "fp-a", now + Duration::from_secs(1)),
        ControlDecision::Allow { took_over: false }
    );
}

/// 反例：另一台设备在控制器**仍活跃**时被拒（默认单控制者）。
#[test]
fn second_peer_is_denied_while_controller_is_active() {
    let mut state = ControlState::default();
    let now = Instant::now();
    decide_control(&mut state, "fp-a", now);
    let decision = decide_control(&mut state, "fp-b", now + Duration::from_secs(5));
    assert_eq!(
        decision,
        ControlDecision::Deny {
            controller: "fp-a".to_string()
        }
    );
}

/// 正例：控制器空闲满 60s → 控制权**自动让出**（协议 §12）。
#[test]
fn idle_controller_releases_control_after_60s() {
    let mut state = ControlState::default();
    let now = Instant::now();
    decide_control(&mut state, "fp-a", now);
    let decision = decide_control(&mut state, "fp-b", now + CONTROLLER_IDLE_TIMEOUT);
    assert_eq!(
        decision,
        ControlDecision::Allow { took_over: true },
        "空闲满 60s 应自动让出"
    );
    // 让出后，原控制器若再来也要重新排队（它已不是控制器）。
    assert_eq!(
        decide_control(
            &mut state,
            "fp-a",
            now + CONTROLLER_IDLE_TIMEOUT + Duration::from_secs(1)
        ),
        ControlDecision::Deny {
            controller: "fp-b".to_string()
        }
    );
}

/// 正例：主人允许 → 控制权切给请求方。
#[test]
fn allowing_takeover_switches_controller() {
    let mut state = ControlState::default();
    let now = Instant::now();
    decide_control(&mut state, "fp-a", now);
    let request = request_takeover(&mut state, "fp-b", now).expect("应发起接管请求");
    assert_eq!(request.fingerprint, "fp-b");
    let switched = resolve_takeover(&mut state, true, now + Duration::from_secs(1));
    assert_eq!(
        switched,
        Some("fp-b".to_string()),
        "允许后控制权应切到请求方"
    );
    // 切换后 fp-b 的输入直接放行（不再需要请求）。
    assert_eq!(
        decide_control(&mut state, "fp-b", now + Duration::from_secs(2)),
        ControlDecision::Allow { took_over: false }
    );
}

/// 反例：主人拒绝 / 超时无响应 → 控制权**保持不变**（协议 §12）。
#[test]
fn denying_or_expiring_takeover_keeps_controller() {
    let mut state = ControlState::default();
    let now = Instant::now();
    decide_control(&mut state, "fp-a", now);
    request_takeover(&mut state, "fp-b", now).expect("应发起接管请求");
    assert_eq!(
        resolve_takeover(&mut state, false, now + Duration::from_secs(1)),
        None,
        "拒绝不得切换"
    );
    // 拒绝后原控制器仍在位。
    assert_eq!(
        decide_control(&mut state, "fp-a", now + Duration::from_secs(2)),
        ControlDecision::Allow { took_over: false }
    );

    // 超时（无响应）= 拒绝。
    request_takeover(&mut state, "fp-c", now + Duration::from_secs(3)).expect("应发起接管请求");
    assert_eq!(
        resolve_takeover(
            &mut state,
            true,
            now + Duration::from_secs(3) + TAKEOVER_WINDOW
        ),
        None,
        "超时后即便点允许也不得切换"
    );
}

/// 反例：已有未过期请求 → 不重复发起（避免刷屏）。
#[test]
fn pending_request_is_not_duplicated() {
    let mut state = ControlState::default();
    let now = Instant::now();
    decide_control(&mut state, "fp-a", now);
    assert!(
        request_takeover(&mut state, "fp-b", now).is_some(),
        "首次应发起"
    );
    assert!(
        request_takeover(&mut state, "fp-c", now + Duration::from_secs(1)).is_none(),
        "已有未过期请求时不得重复发起"
    );
}
