use super::*;
use std::time::Duration;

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

#[test]
fn switch_advances_epoch_and_keeps_previous_within_window() {
    let ctx = test_session_context();
    let mut rx = SecureFrameReceiver::detached(ctx.clone());
    assert_eq!(rx.epoch(), 1);
    rx.switch_to(2, [7u8; 32], Duration::from_secs(60));
    assert_eq!(rx.epoch(), 2, "切换后当前纪元必须前进");
    assert!(rx.accepts_epoch(2), "新纪元必须接受");
    assert!(rx.accepts_epoch(1), "窗口内旧纪元仍必须接受（乱序包不丢）");
}

#[test]
fn switch_with_expired_grace_drops_previous_epoch() {
    let ctx = test_session_context();
    let mut rx = SecureFrameReceiver::detached(ctx.clone());
    rx.switch_to(2, [7u8; 32], Duration::from_millis(0));
    assert_eq!(rx.epoch(), 2);
    assert!(!rx.accepts_epoch(1), "窗口过期后旧纪元不得再被接受");
}

#[test]
fn switch_rotates_key_and_keeps_previous_within_window() {
    let ctx = test_session_context();
    let old_key = ctx.av_key();
    let new_key = [9u8; 32];
    let mut rx = SecureFrameReceiver::detached(ctx.clone());
    let aad_old = AeadContext::build_aad(ctx.session_id, 1, STREAM_VIDEO, 42);
    let old_ct = rx
        .cipher
        .encrypt_at(b"old-packet", &aad_old, 42)
        .expect("旧钥加密");

    rx.switch_to(2, new_key, Duration::from_secs(60));
    let plain = rx
        .cipher
        .decrypt_at(&old_ct, &aad_old, 42)
        .expect("窗口内旧钥仍应能解密");
    assert_eq!(plain, b"old-packet".to_vec());

    let aad_new = AeadContext::build_aad(ctx.session_id, 2, STREAM_VIDEO, 43);
    let new_ct = rx
        .cipher
        .encrypt_at(b"new-packet", &aad_new, 43)
        .expect("新钥加密");
    let plain = rx
        .cipher
        .decrypt_at(&new_ct, &aad_new, 43)
        .expect("新钥解密");
    assert_eq!(plain, b"new-packet".to_vec());
    let _ = old_key;
}
