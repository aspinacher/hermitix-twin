//! 协议 §10 纪元窗口在**接收器**上的行为（轮换窗口内仍接受上一纪元的包）。
//!
//! 覆盖：窗口开启后接收器接受旧纪元；关闭/过期后立即拒绝；当前纪元始终接受。

use super::*;

/// 构造一对测试会话上下文（与 secure/tests.rs 同口径）。
fn test_session_context() -> SessionContext {
    let alice = hermitix_crypto::IdentityKeypair::generate().unwrap();
    let bob = hermitix_crypto::IdentityKeypair::generate().unwrap();
    let shared = alice.diffie_hellman(bob.public_bytes());
    let keys = hermitix_crypto::derive_session_keys(b"test-salt-000000", &shared).unwrap();
    SessionContext {
        session_id: [1, 2, 3, 4],
        epoch: 1,
        keys,
        peer_pubkey: [0u8; 32],
        protocol_version: hermitix_core::PROTOCOL_VERSION,
        peer_caps: 0,
        cipher: hermitix_crypto::CipherKind::Aes256Gcm,
    }
}

/// 正例：开窗后接收器接受上一纪元（乱序包 → 媒体流不中断 ✓）。
#[test]
fn receiver_accepts_previous_epoch_within_rotation_window() {
    let ctx = test_session_context();
    let mut rx = SecureFrameReceiver::detached(ctx.clone());
    assert!(rx.accepts_epoch(ctx.epoch), "当前纪元必须接受");
    assert!(
        !rx.accepts_epoch(ctx.epoch.wrapping_sub(1)),
        "未开窗时上一纪元不得接受"
    );
    rx.open_rotation(
        ctx.epoch.wrapping_sub(1),
        std::time::Duration::from_secs(60),
    );
    assert!(
        rx.accepts_epoch(ctx.epoch.wrapping_sub(1)),
        "开窗后上一纪元必须接受（轮换不丢在途包）"
    );
    assert!(rx.rotation_open(), "窗口应处于开放态");
}

/// 反例：关闭窗口后旧纪元立即作废。
#[test]
fn receiver_rejects_previous_epoch_after_close() {
    let ctx = test_session_context();
    let mut rx = SecureFrameReceiver::detached(ctx.clone());
    rx.open_rotation(
        ctx.epoch.wrapping_sub(1),
        std::time::Duration::from_secs(60),
    );
    rx.close_rotation();
    assert!(
        !rx.accepts_epoch(ctx.epoch.wrapping_sub(1)),
        "关闭窗口后上一纪元不得再被接受"
    );
}
