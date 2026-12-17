//! 回环断言 ③：send_input 产出可解密 stream=1 包（主机侧回声逐字段比对），
//! 另覆盖 keepalive 2s 心跳自送（主机侧可见 InputEvent::Keepalive）与
//! 输入回执 Nack → sink.on_input_nack。
//!
//! Host 侧用 SecureInputReceiver::detached 真解密（AEAD input_key），
//! 线 seq/epoch 从包头手工解析比对（feed_packet 只回事件不回 seq）。

mod common;

use common::{handshake_pair, RecordingSink, SinkEvent};
use hermitix_client::MediaSession;
use hermitix_core::{InputEvent, Mods, Phase, TouchPhase};
use hermitix_transport::secure::{stream_kind, SecureInputReceiver, SecureNackSender, StreamKind};
use std::net::UdpSocket;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Host 收到的输入包记录：（线 epoch, 线 seq, 事件）。
#[derive(Debug, Clone)]
struct RecvInput {
    epoch: u32,
    seq: u64,
    event: InputEvent,
}

/// 从 stream=1 包头解析（epoch, seq）：HXS1(4) | stream(1) | epoch(4) | seq(8 BE) | len(2)。
fn parse_input_header(pkt: &[u8]) -> Option<(u32, u64)> {
    if pkt.len() < 19 || pkt[..4] != *b"HXS1" || pkt[4] != 1 {
        return None;
    }
    let epoch = u32::from_be_bytes(pkt[5..9].try_into().ok()?);
    let seq = u64::from_be_bytes(pkt[9..17].try_into().ok()?);
    Some((epoch, seq))
}

/// Host 输入接收线程：收包 → stream=1 真解密 → 记录进 channel；限时退出。
fn spawn_host_input(
    host_sock: Arc<UdpSocket>,
    host_ctx: hermitix_session::SessionContext,
    limit: Duration,
) -> Receiver<RecvInput> {
    let (tx, rx) = channel();
    let _host_thread = thread::spawn(move || {
        let mut receiver = SecureInputReceiver::detached(host_ctx);
        let mut buf = vec![0u8; 4096];
        let started = Instant::now();
        let _ = host_sock.set_read_timeout(Some(Duration::from_millis(100)));
        while started.elapsed() < limit {
            let (n, _) = match host_sock.recv_from(&mut buf) {
                Ok(v) => v,
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(_) => break,
            };
            if stream_kind(&buf[..n]) != StreamKind::Input {
                continue;
            }
            let (epoch, seq) = match parse_input_header(&buf[..n]) {
                Some(v) => v,
                None => continue,
            };
            if let Some(event) = receiver.feed_packet(&buf[..n]) {
                if tx.send(RecvInput { epoch, seq, event }).is_err() {
                    break;
                }
            }
        }
    });
    rx
}

#[test]
fn send_input_roundtrips_and_keepalive_self_sends() {
    let (host_sock, host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let client_addr = client_sock
        .local_addr()
        .expect("client local_addr")
        .to_string();
    let (sink_arc, rx) = RecordingSink::new();

    // Host 回声接收限时 4s（覆盖 keepalive 首个 2s 心跳）。
    let host_rx = spawn_host_input(host_sock.clone(), host_ctx.clone(), Duration::from_secs(4));

    let session = MediaSession::new(
        client_ctx.clone(),
        client_sock.clone(),
        host_addr.clone(),
        false,
    );
    session
        .start(
            Arc::clone(&sink_arc) as Arc<dyn hermitix_client::MediaSink>,
            false,
        )
        .expect("start");

    // 四类输入事件（v2 全族：MouseMove/Key/Chord/Touch），逐字段可回比对。
    let events = vec![
        InputEvent::MouseMove { nx: 0.25, ny: 0.75 },
        InputEvent::Key {
            key: "F5".into(),
            down: true,
        },
        InputEvent::Chord {
            mods: Mods::CTRL,
            key: Some("F5".into()),
            phase: Phase::Tap,
        },
        InputEvent::Touch {
            id: 7,
            phase: TouchPhase::Down,
            nx: 0.5,
            ny: 0.5,
            pressure: 0.8,
        },
    ];
    let mut sent_seqs = Vec::new();
    for ev in &events {
        let seq = session.send_input(ev.clone()).expect("send_input");
        sent_seqs.push(seq);
        thread::sleep(Duration::from_millis(20));
    }
    // 首四包 seq 连续从 0 起（keepalive 2s 后才来，不抢占序号）。
    assert_eq!(sent_seqs, vec![0, 1, 2, 3], "send_input 回传线 seq");

    // 主机侧回声：逐字段一致 + seq/epoch 对齐。
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut echoed: Vec<RecvInput> = Vec::new();
    let mut keepalive_seen: Option<RecvInput> = None;
    while Instant::now() < deadline {
        let timeout = deadline.saturating_duration_since(Instant::now());
        if let Ok(rec) = host_rx.recv_timeout(timeout.min(Duration::from_millis(100))) {
            match rec.event {
                InputEvent::Keepalive => {
                    keepalive_seen.get_or_insert(rec);
                }
                _ => echoed.push(rec),
            }
        }
        if echoed.len() >= events.len() && keepalive_seen.is_some() {
            break;
        }
    }
    assert_eq!(
        echoed.len(),
        events.len(),
        "四类输入事件全部回声（实得 {}）",
        echoed.len()
    );
    for (i, rec) in echoed.iter().enumerate() {
        assert_eq!(rec.event, events[i], "事件 {i} 逐字段一致");
        assert_eq!(rec.seq, sent_seqs[i], "事件 {i} 线 seq 一致");
        assert_eq!(
            rec.epoch, client_ctx.epoch,
            "事件 {i} 线 epoch = 会话纪元（活值起点）"
        );
    }
    // keepalive 核心自送：4s 窗口内至少 1 次（首拍 2s）。
    let ka = keepalive_seen.expect("keepalive 应自送（2s 心跳）");
    assert!(ka.seq >= 4, "keepalive 续接输入 seq（实得 {}）", ka.seq);

    // Nack 回声：主机拒收 seq=1（Key 事件）→ 客户端 sink.on_input_nack。
    let mut nack = SecureNackSender::shared(host_sock.clone(), host_ctx.clone());
    nack.send_nack_with_code(1, 0xA002, "权限拒收（测试）", &client_addr)
        .expect("发送 Nack");
    let nack_deadline = Instant::now() + Duration::from_secs(3);
    let mut nack_ev = None;
    while Instant::now() < nack_deadline && nack_ev.is_none() {
        match rx.recv_timeout(nack_deadline.saturating_duration_since(Instant::now())) {
            Ok(SinkEvent::InputNack { seq, reason, code }) => {
                nack_ev = Some((seq, reason, code));
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let (seq, reason, code) = nack_ev.expect("客户端应收 Nack");
    assert_eq!(seq, 1, "Nack 关联被拒输入 seq");
    assert_eq!(code, 0xA002, "Nack 码透传（权限拒收域）");
    assert!(reason.contains("权限拒收"), "Nack 文案透传：{reason}");

    let stats = session.stats();
    assert_eq!(
        stats.input_sent, 4,
        "input_sent 计显式发送（不含 keepalive）"
    );

    session.stop().expect("stop");
    // host 输入线程随 4s 限时自然退出；join 兜底（限时已过）。
    let _ = host_rx.recv_timeout(Duration::from_millis(100));
}
