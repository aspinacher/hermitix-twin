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

// ---------------------------------------------------------------------------
// D2 发现 b 回归（P1c 条目 5）：command/input 接收器 switch_to 的纪元窗口
// previous 必须是**旧纪元**（SecureFrameReceiver 先读后写序）。旧实现 store
// 新纪元后重读 self.epoch() → previous=新纪元 → 切换后在途旧纪元包被判
// Rollback 拒绝（epoch 维度宽限失效；密钥维度不受影响）。
// ---------------------------------------------------------------------------

/// 回环收包：闭包内建发送器向 rx_sock 发一包；返回 (rx_sock, 原始包)。
fn loopback_capture(send: impl FnOnce(&str)) -> (UdpSocket, Vec<u8>) {
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    send(&target);
    let mut buf = vec![0u8; 65535];
    let (n, _) = rx_sock.recv_from(&mut buf).expect("应收到包");
    buf.truncate(n);
    (rx_sock, buf)
}

#[test]
fn command_receiver_epoch_grace_accepts_previous_epoch_within_window() {
    let ctx = test_session_context();
    let (_rx_sock, pkt) = loopback_capture(|target| {
        let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut tx = SecureCommandSender::shared(
            std::sync::Arc::new(tx_sock),
            ctx.clone(),
            CommandFlow::Command,
        );
        tx.send_command(&HostCommand::Reboot, target).unwrap();
    });
    let mut rx = SecureCommandReceiver::detached(ctx, CommandFlow::Command);
    rx.switch_to(2, [9u8; 32], Duration::from_secs(60));
    // 在途旧纪元+旧钥包：纪元窗口（previous=1）+ 密钥宽限（旧钥保留）→ 必须解出。
    let got = rx.feed_packet(&pkt);
    assert_eq!(
        got,
        Some(CommandPacket::Command(HostCommand::Reboot)),
        "宽限窗内旧纪元+旧钥指令包必须仍可解出（switch_to 窗口 previous 错开新纪元会使 epoch 宽限失效）"
    );
}

#[test]
fn command_receiver_epoch_grace_rejects_previous_epoch_after_expiry() {
    let ctx = test_session_context();
    let (_rx_sock, pkt) = loopback_capture(|target| {
        let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut tx = SecureCommandSender::shared(
            std::sync::Arc::new(tx_sock),
            ctx.clone(),
            CommandFlow::Command,
        );
        tx.send_command(&HostCommand::Reboot, target).unwrap();
    });
    let mut rx = SecureCommandReceiver::detached(ctx, CommandFlow::Command);
    rx.switch_to(2, [9u8; 32], Duration::from_millis(0));
    assert!(
        rx.feed_packet(&pkt).is_none(),
        "宽限过后旧纪元包必须被拒（窗口过期）"
    );
}

#[test]
fn input_receiver_epoch_grace_accepts_previous_epoch_within_window() {
    let ctx = test_session_context();
    let ev = InputEvent::Key {
        key: "a".into(),
        down: true,
    };
    let (_rx_sock, pkt) = loopback_capture(|target| {
        let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut tx = SecureInputSender::shared(std::sync::Arc::new(tx_sock), ctx.clone());
        tx.send(&ev, target).unwrap();
    });
    let mut rx = SecureInputReceiver::detached(ctx);
    rx.switch_to(2, [9u8; 32], Duration::from_secs(60));
    let got = rx.feed_packet(&pkt);
    assert_eq!(
        got,
        Some(ev),
        "宽限窗内旧纪元+旧钥输入包必须仍可解出（switch_to 窗口 previous 错开新纪元会使 epoch 宽限失效）"
    );
}

#[test]
fn input_receiver_epoch_grace_rejects_previous_epoch_after_expiry() {
    let ctx = test_session_context();
    let ev = InputEvent::Key {
        key: "a".into(),
        down: true,
    };
    let (_rx_sock, pkt) = loopback_capture(|target| {
        let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut tx = SecureInputSender::shared(std::sync::Arc::new(tx_sock), ctx.clone());
        tx.send(&ev, target).unwrap();
    });
    let mut rx = SecureInputReceiver::detached(ctx);
    rx.switch_to(2, [9u8; 32], Duration::from_millis(0));
    assert!(
        rx.feed_packet(&pkt).is_none(),
        "宽限过后旧纪元包必须被拒（窗口过期）"
    );
}

#[test]
fn nack_receiver_epoch_grace_accepts_previous_epoch_within_window() {
    let ctx = test_session_context();
    let (_rx_sock, pkt) = loopback_capture(|target| {
        let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut tx = SecureNackSender::shared(std::sync::Arc::new(tx_sock), ctx.clone());
        tx.send_nack_with_code(1, 0xA002, "权限拒收", target)
            .unwrap();
    });
    let mut rx = SecureNackReceiver::detached(ctx);
    rx.switch_to(2, [9u8; 32], Duration::from_secs(60));
    let got = rx.feed_packet(&pkt);
    assert!(
        got.as_ref().is_some_and(|n| n.seq == 1 && n.code == 0xA002),
        "宽限窗内旧纪元+旧钥 Nack 必须仍可解出（switch_to 窗口 previous 错开新纪元会使 epoch 宽限失效）：{got:?}"
    );
}

#[test]
fn nack_receiver_epoch_grace_rejects_previous_epoch_after_expiry() {
    let ctx = test_session_context();
    let (_rx_sock, pkt) = loopback_capture(|target| {
        let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut tx = SecureNackSender::shared(std::sync::Arc::new(tx_sock), ctx.clone());
        tx.send_nack_with_code(1, 0xA002, "权限拒收", target)
            .unwrap();
    });
    let mut rx = SecureNackReceiver::detached(ctx);
    rx.switch_to(2, [9u8; 32], Duration::from_millis(0));
    assert!(
        rx.feed_packet(&pkt).is_none(),
        "宽限过后旧纪元 Nack 必须被拒（窗口过期）"
    );
}
