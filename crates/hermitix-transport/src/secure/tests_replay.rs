//! F-DIS-004 / 协议设计 §8：重放防护的**策略分流**测试（按规则 22 从 tests.rs 拆出）。
//!
//! 背景：设计 §8 承诺「每方向 1024 位滑动窗口」，实现原状是各接收器一律
//! `seq <= last`（严格递增）。严格递增比窗口更严，但会让**按序号关联的回执**
//! 被永久丢弃——客户端按输入包 seq 等特定 Nack，两条 Nack 乱序到达时，
//! 先到的那条会被当成旧包丢掉 → 客户端只能等到超时并误报「未生效」。
//!
//! 本文件锁死分流后的语义：
//!
//! - 正例：Nack 流（按 seq 关联）→ 1024 位窗口，**乱序两条都收**、重放仍拒；
//! - 反例：输入事件流（最新意图）→ 严格递增，**乱序包照旧丢弃**
//!   （否则 KeyDown/KeyUp 颠倒 → 按键粘滞）。

use super::*;
use hermitix_crypto::{derive_session_keys, IdentityKeypair};
use std::net::UdpSocket;
use std::time::Duration;

/// 构造一对相同的测试会话上下文（跳过网络握手，直接固定密钥）。
fn paired_sessions() -> (SessionContext, SessionContext) {
    let alice = IdentityKeypair::generate().unwrap();
    let bob = IdentityKeypair::generate().unwrap();
    let shared = alice.diffie_hellman(bob.public_bytes());
    let keys = derive_session_keys(b"test-salt-replay", &shared).unwrap();
    let mk = || SessionContext {
        session_id: [7, 7, 7, 7],
        epoch: 1,
        keys: keys.clone(),
        peer_pubkey: [0u8; 32],
        protocol_version: hermitix_core::PROTOCOL_VERSION,
        peer_caps: 0,
        cipher: hermitix_crypto::CipherKind::Aes256Gcm,
    };
    (mk(), mk())
}

/// 抓两个 Nack 包（按发送顺序）。
fn capture_two_nacks(host_ctx: SessionContext) -> (Vec<u8>, Vec<u8>) {
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let mut tx = SecureNackSender::bind("127.0.0.1:0", host_ctx).unwrap();
    tx.send_nack(41, "第一条", &target).unwrap();
    tx.send_nack(42, "第二条", &target).unwrap();
    let mut first = vec![0u8; 1024];
    let (n1, _) = rx_sock.recv_from(&mut first).unwrap();
    first.truncate(n1);
    let mut second = vec![0u8; 1024];
    let (n2, _) = rx_sock.recv_from(&mut second).unwrap();
    second.truncate(n2);
    (first, second)
}

/// 正例：Nack 流乱序到达时**两条都收**（窗口容忍乱序）。
///
/// 这是本项重构修掉的真实缺陷：客户端按 Nack 载荷里的输入 seq 匹配在途请求，
/// 丢一条就意味着那次请求只能等到超时（并误报「未生效」）。
#[test]
fn nack_stream_accepts_out_of_order_packets() {
    let (host_ctx, client_ctx) = paired_sessions();
    let (first, second) = capture_two_nacks(host_ctx);
    let mut rx = SecureNackReceiver::detached(client_ctx);

    // 故意**逆序**投喂：后发的（stream seq=1）先到。
    let got_second = rx.feed_packet(&second).expect("后发的 Nack 必须解出");
    assert_eq!(got_second.seq, 42);
    let got_first = rx
        .feed_packet(&first)
        .expect("窗口内的先发 Nack 不得被当旧包丢弃");
    assert_eq!(got_first.seq, 41);
}

/// 反例：窗口**不放宽重放防护**——同一条 Nack 重放必须仍被拒。
#[test]
fn nack_stream_still_rejects_replay() {
    let (host_ctx, client_ctx) = paired_sessions();
    let (first, second) = capture_two_nacks(host_ctx);
    let mut rx = SecureNackReceiver::detached(client_ctx);

    assert!(rx.feed_packet(&second).is_some());
    assert!(rx.feed_packet(&first).is_some());
    // 两条都收过一次后，重放任一条都必须被拒（位图记得住）。
    assert!(rx.feed_packet(&second).is_none(), "重放必须被拒");
    assert!(rx.feed_packet(&first).is_none(), "重放必须被拒");
}

/// 反例：**认证失败的包不得推进重放窗口**（否则伪造高序号可打瘫会话）。
///
/// 攻击者构造一个包头合法、密文被篡改（认证必失败）且 seq 很大的包——
/// 若接收器在解密前就把窗口推进到该 seq，其后**所有真实包**（seq 更小）
/// 都会被判「不大于 highest」而丢弃 → 会话直接瘫掉。
///
/// 本用例是 2026-12-08 R-7 实施中被集成用例
/// `it13_stale_session_keepalive_rejected` 抓到的真实回归的正面防线。
#[test]
fn failed_authentication_does_not_advance_window() {
    let (host_ctx, client_ctx) = paired_sessions();
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());

    let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut tx = SecureInputSender::shared(std::sync::Arc::new(client_sock), client_ctx);
    tx.send(
        &InputEvent::Key {
            key: "a".into(),
            down: true,
        },
        &target,
    )
    .unwrap();
    let mut buf = vec![0u8; 1024];
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    let genuine = buf[..n].to_vec();

    // 伪造包：沿用真包头（含 seq=0），但把密文最后一个字节翻转 → 认证必失败。
    let mut forged = genuine.clone();
    let last = forged.len() - 1;
    forged[last] ^= 0xff;
    // 把伪造包的 seq 改成一个很大的值（模拟攻击者抢先把窗口顶高）。
    let forged_seq = 99_999u64.to_be_bytes();
    forged[9..17].copy_from_slice(&forged_seq);

    let mut rx = SecureInputReceiver::detached(host_ctx);
    // 伪造包：认证失败 → 丢弃，且**不得推进窗口**。
    assert!(rx.feed_packet(&forged).is_none(), "认证失败的包必须丢弃");
    // 真实包（seq=0）仍必须被收下——窗口没被伪造包顶走。
    assert!(
        rx.feed_packet(&genuine).is_some(),
        "认证失败的包不得推进重放窗口（否则真实流量被误杀 → 会话瘫掉）"
    );
}

/// 反例：输入事件流维持**严格递增**——乱序包照旧丢弃。
///
/// 理由（见 hermitix-core/src/replay_window.rs 模块文档）：KeyDown(9) 迟到而
/// KeyUp(10) 先到时，若两条都收，注入顺序颠倒 → 按键粘滞
/// （hermitix-input 的 held 跟踪与 release_stuck_modifiers 清扫即为此而存在）。
#[test]
fn input_stream_still_rejects_out_of_order_packets() {
    let (host_ctx, client_ctx) = paired_sessions();
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());

    let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut tx = SecureInputSender::shared(std::sync::Arc::new(client_sock), client_ctx);
    tx.send(
        &InputEvent::Key {
            key: "a".into(),
            down: true,
        },
        &target,
    )
    .unwrap();
    tx.send(
        &InputEvent::Key {
            key: "a".into(),
            down: false,
        },
        &target,
    )
    .unwrap();

    let mut buf = vec![0u8; 1024];
    let (n1, _) = rx_sock.recv_from(&mut buf).unwrap();
    let first = buf[..n1].to_vec();
    let (n2, _) = rx_sock.recv_from(&mut buf).unwrap();
    let second = buf[..n2].to_vec();

    let mut rx = SecureInputReceiver::detached(host_ctx);
    // 逆序投喂：后发的先收，先发的必须被丢（顺序语义）。
    assert!(rx.feed_packet(&second).is_some());
    assert!(
        rx.feed_packet(&first).is_none(),
        "输入事件流不得接受乱序包（按键按下/抬起颠倒会粘滞）"
    );
}
