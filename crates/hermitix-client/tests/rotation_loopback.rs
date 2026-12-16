//! 轮换后输入回环（P1c 条目 7）：主机发起 §10 Rekey → 客户端 dispatch
//! apply_switch 全量对称切换（av 接收器 + input/command 发送器 + 活纪元）→
//! epoch() 活值漂移（轮换后 != 握手纪元）+ 客户端新钥输入包被主机侧以新钥
//! 真解密（逐字段一致）。
//!
//! hermitix-client 是自动客户端（有分发线程）——测试不模拟客户端：只发
//! Rekey、等 epoch 漂移，再经 send_input 发输入；主机侧（测试进程）从客户端
//! RekeyAck 派生新钥后解密。夹具与 loopback_*.rs 同源（tests/common/mod.rs）。
//!
//! 时序要点：客户端 dispatch 先回 RekeyAck 再 apply_switch（epoch_live 最后
//! 更新）——故「epoch()==2」⇒ 发送器已切换，send_input 无竞态。

mod common;

use common::{handshake_pair, RecordingSink, SinkEvent};
use hermitix_client::MediaSession;
use hermitix_core::InputEvent;
use hermitix_crypto::IdentityKeypair;
use hermitix_transport::secure::{
    rotation::derive_rotation_keys,
    rekey::RekeyPayload,
    CommandFlow,
    CommandPacket,
    SecureCommandReceiver,
    SecureCommandSender,
    SecureInputReceiver,
};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// 从 stream=1 包头解析（epoch, seq）：HXS1(4) | stream(1) | epoch(4 BE) |
/// seq(8 BE) | len(2)（loopback_input.rs 同款）。
fn parse_input_header(pkt: &[u8]) -> Option<(u32, u64)> {
    if pkt.len() < 19 || pkt[..4] != *b"HXS1" || pkt[4] != 1 {
        return None;
    }
    let epoch = u32::from_be_bytes(pkt[5..9].try_into().ok()?);
    let seq = u64::from_be_bytes(pkt[9..17].try_into().ok()?);
    Some((epoch, seq))
}

#[test]
fn host_initiated_rekey_drives_client_switch_and_new_key_input() {
    let (host_sock, host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let client_addr = client_sock.local_addr().expect("client local_addr").to_string();
    let (sink_arc, rx) = RecordingSink::new();
    let session = MediaSession::new(
        client_ctx.clone(),
        client_sock.clone(),
        host_addr.clone(),
        false,
    );
    session
        .start(Arc::clone(&sink_arc) as Arc<dyn hermitix_client::MediaSink>, false)
        .expect("start");

    // 主机发起 §10：Rekey(epoch 2 + 主机临时公钥) 经命令通道（Result 方向，av 钥）。
    let host_eph = IdentityKeypair::generate().expect("主机轮换临时身份");
    let payload = RekeyPayload {
        epoch: 2,
        new_pub: host_eph.public_bytes(),
        switch_at_seq: 1,
    };
    let mut cmd =
        SecureCommandSender::shared(host_sock.clone(), host_ctx.clone(), CommandFlow::Result);
    cmd.send_rekey_to_client(&payload.to_hex(), &client_addr)
        .expect("发送 Rekey");

    // 主机侧收客户端 RekeyAck（Command 流）→ 派生新钥 → 切输入接收器。
    let mut cmd_rx = SecureCommandReceiver::detached(host_ctx.clone(), CommandFlow::Command);
    let mut input_rx = SecureInputReceiver::detached(host_ctx.clone());
    let keys = {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut ack_pub = None;
        while Instant::now() < deadline && ack_pub.is_none() {
            let timeout = deadline.saturating_duration_since(Instant::now());
            let _ = host_sock.set_read_timeout(Some(timeout.min(Duration::from_millis(100))));
            let mut buf = vec![0u8; 65535];
            match host_sock.recv_from(&mut buf) {
                Ok((n, _)) => {
                    if let Some(CommandPacket::Command(hermitix_core::HostCommand::RekeyAck {
                        ack,
                    })) = cmd_rx.feed_packet(&buf[..n])
                    {
                        ack_pub = Some(ack.new_pub);
                    }
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
        let peer_pub = ack_pub.expect("应收到客户端 RekeyAck");
        derive_rotation_keys(host_ctx.session_id, &host_eph, peer_pub)
            .expect("主机侧轮换密钥派生")
    };
    input_rx.switch_to(2, keys.input, Duration::from_secs(60));

    // epoch() 活值：漂移到 2（≠ 握手纪元 1）——apply_switch 最后更新 epoch_live。
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.epoch() != 2 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        session.epoch(),
        2,
        "epoch() 必须随 §10 轮换漂移为新纪元（活值，非握手快照）",
    );

    // 客户端以新钥发输入 → 主机侧以新钥真解密（线 epoch/seq + 逐字段）。
    let wire_seq = session
        .send_input(InputEvent::MouseMove {
            nx: 0.25,
            ny: 0.75,
        })
        .expect("send_input");
    let got = {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got = None;
        while Instant::now() < deadline && got.is_none() {
            let timeout = deadline.saturating_duration_since(Instant::now());
            let _ = host_sock.set_read_timeout(Some(timeout.min(Duration::from_millis(100))));
            let mut buf = vec![0u8; 65535];
            match host_sock.recv_from(&mut buf) {
                Ok((n, _)) => {
                    if let Some((epoch, seq)) = parse_input_header(&buf[..n]) {
                        assert_eq!(
                            epoch,
                            2,
                            "输入包线 epoch = 新纪元（发送器已随轮换切换）",
                        );
                        assert_eq!(seq, wire_seq, "输入包线 seq 与 send_input 一致");
                        let event = input_rx
                            .feed_packet(&buf[..n])
                            .expect("主机侧应以新钥真解密客户端轮换后输入");
                        got = Some(event);
                    }
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
        got
    };
    assert_eq!(
        got,
        Some(InputEvent::MouseMove {
            nx: 0.25,
            ny: 0.75,
        }),
        "解密事件逐字段一致",
    );

    session.stop().expect("stop");
    // 轮换回环全程不应终断。
    for ev in RecordingSink::drain(&rx) {
        assert!(
            !matches!(ev, SinkEvent::SessionLost { .. }),
            "轮换回环不应终断会话：{ev:?}",
        );
    }
}
