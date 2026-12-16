//! D2 回归（P1c）：§10 轮换后短消息发送器 nonce/线 seq 一致性（红→绿硬门）。
//!
//! 不变量：**短消息流 nonce == 线 seq**——接收器唯一可见的序号是线 seq（全部
//! 短消息接收器都用 decrypt_at(wire_seq) 解密），故发送器 nonce 必须跟随线 seq
//! （encrypt_at 路径，与 frame/audio 发送器统一）。
//!
//! 缺陷（修复前）：四个短消息发送器（input/command/display/nack）用
//! AeadContext::encrypt()，其 nonce 取自内部 counter；轮换（rotate_key）把 counter
//! 重置为 0，而发送器的线 seq 继续递增（生产里 keepalive/先前输入保证 seq>0）
//! → 轮换后所发每一包 nonce(0) vs nonce(wire_seq) 失配 → 接收器认证必败 →
//! 轮换后的输入/指令/显示切换包被静默丢弃（D2 多轮轮换缺口的 transport 侧根因；
//! twin client_frames.rs 的对称切换是业务侧修复，本文件钉死 transport 不变量）。
//!
//! 每个用例：包 1（轮换前线 seq 0）必须解出（同步期基线——线兼容：同步期
//! encrypt() 与 encrypt_at(wire_seq) 产生相同字节）→ 双方 switch_to(epoch 2 +
//! 新钥) → 包 2（轮换后线 seq 1）必须被接收器以新钥解出。
//! 修复前包 2 必认证失败（红）；修复后全绿。

use super::*;
use hermitix_crypto::{derive_session_keys, IdentityKeypair};
use std::net::UdpSocket;
use std::time::Duration;

/// 构造一对相同的测试会话上下文（跳过网络握手，直接固定密钥；tests_replay 同款）。
fn paired_sessions() -> (SessionContext, SessionContext) {
    let alice = IdentityKeypair::generate().unwrap();
    let bob = IdentityKeypair::generate().unwrap();
    let shared = alice.diffie_hellman(bob.public_bytes());
    let keys = derive_session_keys(b"test-salt-rekey-nonce", &shared).unwrap();
    let mk = || SessionContext {
        session_id: [9, 9, 9, 9],
        epoch: 1,
        keys: keys.clone(),
        peer_pubkey: [0u8; 32],
        protocol_version: hermitix_core::PROTOCOL_VERSION,
        peer_caps: 0,
        cipher: hermitix_crypto::CipherKind::Aes256Gcm,
    };
    (mk(), mk())
}

/// 轮换后新钥（生产 derive_rotation_keys 同源：DH + 独立盐）。
fn rotated_keys() -> hermitix_crypto::SessionKeys {
    let a = IdentityKeypair::generate().unwrap();
    let b = IdentityKeypair::generate().unwrap();
    let shared = a.diffie_hellman(b.public_bytes());
    derive_session_keys(b"test-salt-rotated-001", &shared).unwrap()
}

/// 接收侧回环 socket（port 0 绑零 + local_addr；端口纪律见夹具头注）。
fn loopback_rx() -> UdpSocket {
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    rx_sock
}

/// 收一个原始包（2s 超时）。
fn recv_raw(rx_sock: &UdpSocket) -> Vec<u8> {
    let mut buf = vec![0u8; 65535];
    let (n, _) = rx_sock
        .recv_from(&mut buf)
        .expect("接收 socket 应收到包");
    buf.truncate(n);
    buf
}

const GRACE: Duration = Duration::from_secs(60);

#[test]
fn input_sender_post_rotation_packet_decrypts_with_new_seq() {
    let (host_ctx, client_ctx) = paired_sessions();
    let rx_sock = loopback_rx();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let mut tx = SecureInputSender::shared(
        std::sync::Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap()),
        client_ctx,
    );
    let mut rx = SecureInputReceiver::detached(host_ctx);

    let ev = InputEvent::Key {
        key: "a".into(),
        down: true,
    };
    // 包 1（轮换前，线 seq 0）：同步期基线必须解出。
    tx.send(&ev, &target).unwrap();
    let pkt = recv_raw(&rx_sock);
    assert!(
        rx.feed_packet(&pkt).is_some(),
        "轮换前输入包（线 seq 0）必须解出",
    );

    // §10 轮换：发送器已发过 1 包（线 seq 即将 =1>0——生产 keepalive/先前输入
    // 必然如此，正是失步显形前提）；双方切到新纪元 + input 域新钥。
    let rotated = rotated_keys();
    tx.switch_to(2, rotated.input, GRACE);
    rx.switch_to(2, rotated.input, GRACE);

    // 包 2（轮换后，线 seq 1）：接收器必须以新钥解出。
    tx.send(&ev, &target).unwrap();
    let pkt = recv_raw(&rx_sock);
    let got = rx.feed_packet(&pkt);
    assert!(
        got.is_some(),
        "轮换后输入包（线 seq 1）必须以新钥解出：nonce 必须跟随线 seq（修复前 encrypt() 内部 counter 被 rotate_key 重置为 0，与线 seq 失步 → 认证失败）",
    );
    assert_eq!(got.unwrap(), ev, "解密事件逐字段一致");
}

#[test]
fn command_sender_post_rotation_packet_decrypts_with_new_seq() {
    let (host_ctx, client_ctx) = paired_sessions();
    let rx_sock = loopback_rx();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let mut tx = SecureCommandSender::shared(
        std::sync::Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap()),
        client_ctx,
        CommandFlow::Command,
    );
    let mut rx = SecureCommandReceiver::detached(host_ctx, CommandFlow::Command);

    tx.send_command(&HostCommand::Reboot, &target).unwrap();
    let pkt = recv_raw(&rx_sock);
    assert!(
        matches!(
            rx.feed_packet(&pkt),
            Some(CommandPacket::Command(HostCommand::Reboot))
        ),
        "轮换前指令包（线 seq 0）必须解出",
    );

    let rotated = rotated_keys();
    tx.switch_to(2, rotated.input, GRACE);
    rx.switch_to(2, rotated.input, GRACE);

    tx.send_command(&HostCommand::Reboot, &target).unwrap(); // 线 seq 1
    let pkt = recv_raw(&rx_sock);
    let got = rx.feed_packet(&pkt);
    assert!(
        matches!(
            got,
            Some(CommandPacket::Command(HostCommand::Reboot))
        ),
        "轮换后指令包（线 seq 1）必须以新钥解出（修复前 nonce/线 seq 失步 → 认证失败）",
    );
}

#[test]
fn display_sender_post_rotation_packet_decrypts_with_new_seq() {
    let (host_ctx, client_ctx) = paired_sessions();
    let rx_sock = loopback_rx();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let mut tx = SecureDisplaySender::shared(
        std::sync::Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap()),
        client_ctx,
        DisplayFlow::Mode,
    );
    let mut rx = SecureDisplayReceiver::detached(host_ctx, DisplayFlow::Mode);

    tx.send_mode(DisplayMode::Extend, &target).unwrap();
    let pkt = recv_raw(&rx_sock);
    assert!(
        matches!(
            rx.feed_packet(&pkt),
            Some(DisplayPacket::Mode(DisplayMode::Extend))
        ),
        "轮换前显示切换包（线 seq 0）必须解出",
    );

    let rotated = rotated_keys();
    tx.switch_to(2, rotated.input, GRACE);
    rx.switch_to(2, rotated.input, GRACE);

    tx.send_mode(DisplayMode::PrimaryOnly, &target).unwrap(); // 线 seq 1
    let pkt = recv_raw(&rx_sock);
    let got = rx.feed_packet(&pkt);
    assert!(
        matches!(
            got,
            Some(DisplayPacket::Mode(DisplayMode::PrimaryOnly))
        ),
        "轮换后显示切换包（线 seq 1）必须以新钥解出（修复前失步 → 认证失败）",
    );
}

#[test]
fn nack_sender_post_rotation_packet_decrypts_with_new_seq() {
    let (host_ctx, client_ctx) = paired_sessions();
    let rx_sock = loopback_rx();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let mut tx = SecureNackSender::shared(
        std::sync::Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap()),
        host_ctx,
    );
    let mut rx = SecureNackReceiver::detached(client_ctx);

    tx.send_nack_with_code(1, 0xA002, "第一条", &target).unwrap();
    let pkt = recv_raw(&rx_sock);
    let got = rx.feed_packet(&pkt);
    assert!(
        got.as_ref().is_some_and(|n| n.seq == 1 && n.code == 0xA002),
        "轮换前 Nack（线 seq 0）必须解出：{:?}",
        got,
    );

    let rotated = rotated_keys();
    tx.switch_to(2, rotated.av, GRACE);
    rx.switch_to(2, rotated.av, GRACE);

    tx.send_nack_with_code(2, 0xA003, "第二条", &target).unwrap(); // 线 seq 1
    let pkt = recv_raw(&rx_sock);
    let got = rx.feed_packet(&pkt);
    assert!(
        got.as_ref().is_some_and(|n| n.seq == 2 && n.code == 0xA003),
        "轮换后 Nack（线 seq 1）必须以新钥解出（修复前失步 → 认证失败）：{:?}",
        got,
    );
}
