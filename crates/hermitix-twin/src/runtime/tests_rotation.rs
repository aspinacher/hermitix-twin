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

#[test]
fn sender_switches_when_pending_rotation_arrives() {
    // §10 全局槽进程级独占（tests_rotation_multi 同款锁）。
    let _slot_guard = ROTATION_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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

#[test]
fn sender_does_not_switch_without_pending_or_on_same_epoch() {
    // §10 全局槽进程级独占（tests_rotation_multi 同款锁）。
    let _slot_guard = ROTATION_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ctx = test_session_context();
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut sender = hermitix_transport::secure::SecureFrameSender::shared(
        std::sync::Arc::new(sock),
        ctx.clone(),
    );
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
    assert!(
        !apply_pending_to(&mut sender, ctx.session_id),
        "同纪元不得重复切换"
    );
    assert_eq!(sender.epoch(), 2);
}

#[test]
fn automatic_trigger_detects_threshold_and_refuses_duplicate() {
    // §10 全局槽进程级独占（INITIATED 槽；tests_rotation_multi 同款锁）。
    let _slot_guard = ROTATION_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let below = hermitix_transport::secure::rotation::RotationTriggers {
        age: Duration::from_secs(60),
        packets: 10,
        manual: false,
        epoch_jump: false,
    };
    assert!(hermitix_transport::secure::rotation::should_rotate(&below).is_none());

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
