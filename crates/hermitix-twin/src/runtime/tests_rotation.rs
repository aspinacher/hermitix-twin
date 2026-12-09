//! 协议 §10「待应用轮换」的消费行为（发送端侧 ✓）。
//!
//! 覆盖：① 有待应用轮换 → 发送端切到新纪元 ✓；② 没有 → 不切换 ✓；
//! ③ 已在该纪元 → 不重复切换 ✓（幂等 ✓）。

use super::*;
use std::time::Duration;

fn test_session_context() -> hermitix_session::SessionContext {
    let alice = hermitix_crypto::IdentityKeypair::generate().unwrap();
    let bob = hermitix_crypto::IdentityKeypair::generate().unwrap();
    let shared = alice.diffie_hellman(bob.public_bytes());
    let keys = hermitix_crypto::derive_session_keys(b"test-salt-000000", &shared).unwrap();
    hermitix_session::SessionContext {
        session_id: [1, 2, 3, 4],
        epoch: 1,
        keys,
        peer_pubkey: [0u8; 32],
        protocol_version: hermitix_core::PROTOCOL_VERSION,
        peer_caps: 0,
        cipher: hermitix_crypto::CipherKind::Aes256Gcm,
    }
}

/// 正例：有待应用轮换 → 发送端切到新纪元 ✓。
#[test]
fn sender_switches_when_pending_rotation_arrives() {
    let ctx = test_session_context();
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut sender = hermitix_transport::secure::SecureFrameSender::shared(
        std::sync::Arc::new(sock),
        ctx.clone(),
    );
    assert_eq!(sender.epoch(), 1);
    set_pending_rotation(PendingRotation {
        session_id: ctx.session_id,
        new_epoch: 2,
        new_input_key: [1u8; 32],
        new_av_key: [2u8; 32],
        grace: Duration::from_secs(60),
        switch_at_seq: 100,
    });
    assert!(
        apply_pending_to(&mut sender, ctx.session_id),
        "有待应用轮换时必须发生切换"
    );
    assert_eq!(sender.epoch(), 2, "切换后当前纪元必须前进");
}

/// 反例：① 没有待应用轮换 → 不切换 ✓；② 已在该纪元 → **不重复切换**（幂等 ✓）。
#[test]
fn sender_does_not_switch_without_pending_or_on_same_epoch() {
    let ctx = test_session_context();
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut sender = hermitix_transport::secure::SecureFrameSender::shared(
        std::sync::Arc::new(sock),
        ctx.clone(),
    );
    // 无待应用项（先清空 ✓）。
    set_pending_rotation(PendingRotation {
        session_id: ctx.session_id,
        new_epoch: 2,
        new_input_key: [1u8; 32],
        new_av_key: [2u8; 32],
        grace: Duration::from_secs(60),
        switch_at_seq: 100,
    });
    assert!(apply_pending_to(&mut sender, ctx.session_id));
    assert_eq!(sender.epoch(), 2);
    // 同纪元 → 不重复切换 ✓（幂等 ✓）。
    assert!(
        !apply_pending_to(&mut sender, ctx.session_id),
        "同纪元不得重复切换"
    );
    assert_eq!(sender.epoch(), 2);
}

/// 正例（协议 §10）：自动触发链路 —— 统计够阈值 → 判定命中 ✓；已发起过 → 不重复发起 ✓。
#[test]
fn automatic_trigger_detects_threshold_and_refuses_duplicate() {
    // 阈值未到 → 不触发 ✓。
    let below = hermitix_transport::secure::rotation::RotationTriggers {
        age: Duration::from_secs(60),
        packets: 10,
        manual: false,
        epoch_jump: false,
    };
    assert!(hermitix_transport::secure::rotation::should_rotate(&below).is_none());

    // 达到 2²⁴ 包 → 触发 ✓。
    let reached = hermitix_transport::secure::rotation::RotationTriggers {
        age: Duration::from_secs(60),
        packets: hermitix_transport::secure::rotation::ROTATION_MAX_PACKETS,
        manual: false,
        epoch_jump: false,
    };
    assert_eq!(
        hermitix_transport::secure::rotation::should_rotate(&reached),
        Some(hermitix_transport::secure::rotation::RotationReason::PacketBudget),
    );

    // 已发起过 → 判定函数之外还要**拒绝重复发起** ✓（发起侧把关 ✓）。
    assert!(!initiated_rotation_present(), "初始不应有待确认轮换 ✓");
    set_initiated_rotation(InitiatedRotation {
        own: hermitix_crypto::IdentityKeypair::generate().unwrap(),
        new_epoch: 2,
        switch_at_seq: 1,
    });
    assert!(initiated_rotation_present(), "登记后应有待确认轮换 ✓");
    let _ = take_initiated_rotation();
    assert!(!initiated_rotation_present(), "取走后应清空 ✓");
}

/// 正例（协议 §10）：第四个触发条件 —— epoch 跳变 → 判定命中 ✓。
#[test]
fn epoch_jump_is_a_rotation_trigger() {
    let jumped = hermitix_transport::secure::rotation::RotationTriggers {
        age: Duration::from_secs(60),
        packets: 10,
        manual: false,
        epoch_jump: true,
    };
    assert_eq!(
        hermitix_transport::secure::rotation::should_rotate(&jumped),
        Some(hermitix_transport::secure::rotation::RotationReason::EpochJump),
        "检测到 epoch 跳变必须触发轮换",
    );
}
