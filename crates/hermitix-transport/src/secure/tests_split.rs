//! secure 测试续篇（按规则 22 拆出 ✓ —— 母件超 800 行 ✓）。

use super::tests_helpers::paired_sessions;
use super::*;
use hermitix_core::HostCommandOutcome;
use hermitix_session::{HandshakeInitiator, HandshakeResponder};
use std::thread;

/// 单端口集成：握手 + 视频 + 输入全部复用同一个 UDP 端口（M2-T01 核心验收）。
#[test]
fn single_port_handshake_video_and_input() {
    let port = 49310;
    let responder = HandshakeResponder::new().unwrap();
    let host_socket = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();
    let host_sock = Arc::new(host_socket);
    let host_thread = thread::spawn(move || {
        // 握手与后续数据流共用同一 socket。
        let (ctx, peer, _client_name) = responder.accept(&host_sock).unwrap();
        // Host 先发一帧视频给握手来源地址。
        let mut video_tx = SecureFrameSender::shared(host_sock.clone(), ctx.clone());
        let frame = b"video-over-single-port".to_vec();
        video_tx.send_frame(&frame, &peer).unwrap();
        // 再经分发循环收一个输入事件。
        let mut input_rx = SecureInputReceiver::detached(ctx.clone());
        host_sock
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut buf = vec![0u8; 4096];
        loop {
            let (n, _) = host_sock.recv_from(&mut buf).unwrap();
            if let Some(ev) = input_rx.feed_packet(&buf[..n]) {
                return (frame, ev);
            }
        }
    });

    thread::sleep(Duration::from_millis(50));
    // Client：一个 socket 同时用于握手、发输入、收视频。
    let client_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let ctx = HandshakeInitiator::new()
        .unwrap()
        .handshake(&client_sock, &format!("127.0.0.1:{port}"), "回环客户端")
        .unwrap();
    client_sock
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut input_tx = SecureInputSender::shared(client_sock.clone(), ctx.clone());
    let ev = InputEvent::Key {
        key: "f".into(),
        down: true,
    };
    input_tx.send(&ev, &format!("127.0.0.1:{port}")).unwrap();
    // 分发循环：只认视频包。
    let mut video_rx = SecureFrameReceiver::detached(ctx.clone());
    let mut buf = vec![0u8; 65535];
    loop {
        let (n, _) = client_sock.recv_from(&mut buf).unwrap();
        if let Some((_, got)) = video_rx.feed_packet(&buf[..n]) {
            let (frame, got_ev) = host_thread.join().unwrap();
            assert_eq!(got, frame);
            assert_eq!(got_ev, ev);
            return;
        }
    }
}

/// v0.6 输入回执流（stream=7）分类与端到端往返：
/// 主机对不可执行事件（input 包线序号 42）回 Nack，客户端解出同一序号；
/// 重放与跨会话包被拒绝；输入接收器暴露线序号供回执引用。
#[test]
fn nack_stream_roundtrip_and_replay_rejected() {
    let (host_ctx, client_ctx) = paired_sessions();
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());

    // 分类：stream=5 的加密包识别为 InputResult。
    let mut nack_tx = SecureNackSender::bind("127.0.0.1:0", host_ctx.clone()).unwrap();
    nack_tx.send_nack(42, "未知键名: f13", &target).unwrap();
    let mut buf = vec![0u8; 1024];
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    assert_eq!(stream_kind(&buf[..n]), StreamKind::InputResult);

    // 客户端解出同一被拒序号与原因。
    let mut nack_rx = SecureNackReceiver::detached(client_ctx.clone());
    let got = nack_rx.feed_packet(&buf[..n]).expect("合法 Nack 必须解出");
    assert_eq!(
        got,
        InputNack {
            seq: 42,
            reason: "未知键名: f13".into(),
            code: 0,
        }
    );
    // 重放拒绝。
    assert_eq!(nack_rx.feed_packet(&buf[..n]), None);
    // 异会话密钥拒绝。
    let (other, _) = paired_sessions();
    let mut nack_rx_other = SecureNackReceiver::detached(other);
    assert_eq!(nack_rx_other.feed_packet(&buf[..n]), None);

    // 主机输入接收器暴露被拒包的线序号（Nack 引用源）。
    let mut input_rx = SecureInputReceiver::detached(host_ctx);
    assert_eq!(input_rx.last_packet_seq(), None);
    let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut input_tx = SecureInputSender::shared(std::sync::Arc::new(client_sock), client_ctx);
    input_tx
        .send(
            &InputEvent::Key {
                key: "z".into(),
                down: true,
            },
            &target,
        )
        .unwrap();
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    assert!(input_rx.feed_packet(&buf[..n]).is_some());
    assert_eq!(input_rx.last_packet_seq(), Some(0));
}

/// 协议 §10：REKEY 请求/确认走**控制通道**（指令流）往返 ✓。
#[test]
fn rekey_control_messages_travel_over_command_stream() {
    let (host_ctx, client_ctx) = paired_sessions();
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let mut buf = vec![0u8; 1024];

    // 客户端 → 主机：REKEY 请求（stream=6 ✓）解出载荷 ✓。
    let payload_hex = "ab".repeat(44);
    let mut cmd_tx =
        SecureCommandSender::bind("127.0.0.1:0", client_ctx.clone(), CommandFlow::Command).unwrap();
    cmd_tx.send_rekey(&payload_hex, &target).unwrap();
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    assert_eq!(stream_kind(&buf[..n]), StreamKind::Command);
    let mut host_rx = SecureCommandReceiver::detached(host_ctx.clone(), CommandFlow::Command);
    let got = host_rx.feed_packet(&buf[..n]).expect("REKEY 请求必须解出");
    assert_eq!(
        got.command(),
        Some(&HostCommand::Rekey {
            payload_hex: payload_hex.clone(),
        }),
        "REKEY 请求必须原样到达主机"
    );

    // 主机 → 客户端：REKEY 确认（stream=9 ✓）解出响应方新公钥与切换点 ✓。
    let ack = RekeyAck {
        new_pub: [3u8; 32],
        switch_at_seq: 4242,
    };
    let mut ack_tx =
        SecureCommandSender::bind("127.0.0.1:0", host_ctx, CommandFlow::Result).unwrap();
    ack_tx.send_rekey_ack(&ack, &target).unwrap();
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    assert_eq!(stream_kind(&buf[..n]), StreamKind::CommandResult);
    let mut client_rx = SecureCommandReceiver::detached(client_ctx, CommandFlow::Result);
    let got = client_rx
        .feed_packet(&buf[..n])
        .expect("REKEY 确认必须解出");
    assert_eq!(got.rekey_ack(), Some(&ack), "REKEY 确认必须原样到达客户端");
    assert_eq!(
        got.report(),
        None,
        "REKEY 确认不是指令回执（两者形状互斥 ✓）"
    );
}

/// 协议 §10：**主机发起**轮换时的双向往返 ✓（角色对称 ✓ —— C0 是双向流 ✓）。
///
/// 旧实现只支持「客户端发起」✓ → 主机的请求**发不出去** ✓ → 主机无法主动轮换 ✓。
#[test]
fn host_initiated_rekey_travels_over_result_stream() {
    let (host_ctx, client_ctx) = paired_sessions();
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let mut buf = vec![0u8; 1024];

    // 主机 → 客户端：REKEY 请求 ✓（Result 方向 ✓ = host → client ✓）。
    let payload_hex = "cd".repeat(44);
    let mut req_tx =
        SecureCommandSender::bind("127.0.0.1:0", host_ctx.clone(), CommandFlow::Result).unwrap();
    req_tx.send_rekey_to_client(&payload_hex, &target).unwrap();
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    assert_eq!(stream_kind(&buf[..n]), StreamKind::CommandResult);
    let mut client_rx = SecureCommandReceiver::detached(client_ctx.clone(), CommandFlow::Result);
    let got = client_rx
        .feed_packet(&buf[..n])
        .expect("主机的 REKEY 请求必须解出");
    assert_eq!(
        got.command(),
        Some(&HostCommand::Rekey {
            payload_hex: payload_hex.clone(),
        }),
        "主机的 REKEY 请求必须原样到达客户端 ✓"
    );

    // 客户端 → 主机：REKEY 确认 ✓（Command 方向 ✓ = client → host ✓）。
    let ack = RekeyAck {
        new_pub: [5u8; 32],
        switch_at_seq: 777,
    };
    let mut ack_tx =
        SecureCommandSender::bind("127.0.0.1:0", client_ctx, CommandFlow::Command).unwrap();
    ack_tx.send_rekey_ack_to_host(&ack, &target).unwrap();
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    assert_eq!(stream_kind(&buf[..n]), StreamKind::Command);
    let mut host_rx = SecureCommandReceiver::detached(host_ctx, CommandFlow::Command);
    let got = host_rx
        .feed_packet(&buf[..n])
        .expect("客户端的 REKEY 确认必须解出");
    match got.command() {
        Some(HostCommand::RekeyAck { ack: got_ack }) => {
            assert_eq!(got_ack, &ack, "确认载荷必须原样到达主机 ✓")
        }
        other => panic!("应解出 RekeyAck 变体，实际 {other:?}"),
    }
}

/// 反例：方向用错 ✓ → 必须**明确拒绝** ✓（绝不静默发到错误方向 ✓）。
#[test]
fn rekey_send_rejects_wrong_direction() {
    let (host_ctx, client_ctx) = paired_sessions();
    let target = "127.0.0.1:9";
    let mut wrong =
        SecureCommandSender::bind("127.0.0.1:0", host_ctx, CommandFlow::Command).unwrap();
    assert!(
        wrong
            .send_rekey_to_client(&"ab".repeat(44), target)
            .is_err(),
        "主机发起必须走 Result 方向 ✓"
    );
    let mut wrong2 =
        SecureCommandSender::bind("127.0.0.1:0", client_ctx, CommandFlow::Result).unwrap();
    let ack = RekeyAck {
        new_pub: [1u8; 32],
        switch_at_seq: 1,
    };
    assert!(
        wrong2.send_rekey_ack_to_host(&ack, target).is_err(),
        "回确认必须走 Command 方向 ✓"
    );
}

/// R3 指令流往返：stream=6/7 分类 + HostCommand/Reboot 载荷解出 +
/// 回执方向互换 + 重放/异会话拒绝。
#[test]
fn command_stream_roundtrip_and_replay_rejected() {
    let (host_ctx, client_ctx) = paired_sessions();
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let mut buf = vec![0u8; 1024];

    // Client → Host 指令：stream=6 识别为 Command，主机解出 Reboot。
    let mut cmd_tx =
        SecureCommandSender::bind("127.0.0.1:0", client_ctx.clone(), CommandFlow::Command).unwrap();
    cmd_tx.send_command(&HostCommand::Reboot, &target).unwrap();
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    assert_eq!(stream_kind(&buf[..n]), StreamKind::Command);
    let mut host_rx = SecureCommandReceiver::detached(host_ctx.clone(), CommandFlow::Command);
    assert_eq!(
        host_rx.feed_packet(&buf[..n]),
        Some(CommandPacket::Command(HostCommand::Reboot))
    );
    // 重放拒绝。
    assert_eq!(host_rx.feed_packet(&buf[..n]), None);
    // 异会话密钥拒绝。
    let (other, _) = paired_sessions();
    let mut host_rx_other = SecureCommandReceiver::detached(other, CommandFlow::Command);
    assert_eq!(host_rx_other.feed_packet(&buf[..n]), None);

    // Host → Client 回执：stream=9 识别为 CommandResult，客户端解出 Accepted。
    let mut rep_tx =
        SecureCommandSender::bind("127.0.0.1:0", host_ctx, CommandFlow::Result).unwrap();
    rep_tx
        .send_report(
            &HostCommandReport::new(HostCommandOutcome::Accepted, "30 秒后断开"),
            &target,
        )
        .unwrap();
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    assert_eq!(stream_kind(&buf[..n]), StreamKind::CommandResult);
    let mut client_rx = SecureCommandReceiver::detached(client_ctx, CommandFlow::Result);
    let got = client_rx.feed_packet(&buf[..n]).expect("合法回执必须解出");
    assert_eq!(
        got,
        CommandPacket::Report(HostCommandReport::new(
            HostCommandOutcome::Accepted,
            "30 秒后断开"
        ))
    );
    // R-17：标签与指令种类无关（具体结论看 detail）——「切换采集屏」也走这个标签，
    // 固定写「正在重启」会向客户端谎报主机要重启。
    assert_eq!(got.report().unwrap().outcome.label(), "主机已受理");

    // 方向守卫：指令发送器不能发回执（协议层显式拒绝）。
    assert!(cmd_tx
        .send_report(
            &HostCommandReport::new(HostCommandOutcome::Accepted, ""),
            &target
        )
        .is_err());
}
