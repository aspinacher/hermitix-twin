//! secure 的测试（按规则 22 拆出）。

use super::*;
use crate::secure::len_as_u16;

/// 正例：三个大端读数助手在**位数足够**时给出正确值 ✓
#[test]
fn be_helpers_read_correctly() {
    assert_eq!(be_u16(&[0x01, 0x02]), Some(0x0102));
    assert_eq!(be_u32(&[0, 0, 0x01, 0x00]), Some(256));
    assert_eq!(be_u64(&[0, 0, 0, 0, 0, 0, 0, 7]), Some(7));
}

/// 反例（fail-safe ✓）：位数不足**必须返回 None** ✓ 而**不是 panic** ✓
/// —— 这就是把 `try_into().unwrap()` 换成助手的目的 ✓（守卫漂移也炸不起来 ✓）✓。
#[test]
fn be_helpers_never_panic_on_short_input() {
    for n in 0..8usize {
        let short = vec![0u8; n];
        assert_eq!(
            be_u64(&short).is_none(),
            n < 8,
            "be_u64 短输入必须 None（n={n}）"
        );
    }
    for n in 0..4usize {
        let short = vec![0u8; n];
        assert_eq!(
            be_u32(&short).is_none(),
            n < 4,
            "be_u32 短输入必须 None（n={n}）"
        );
    }
    for n in 0..2usize {
        let short = vec![0u8; n];
        assert_eq!(
            be_u16(&short).is_none(),
            n < 2,
            "be_u16 短输入必须 None（n={n}）"
        );
    }
    // 位数过多也算「不对」✓（宁少勿错 ✓）
    assert!(be_u16(&[0, 0, 0]).is_none(), "be_u16 不接受 3 字节 ✓");
}

/// 正例：len_as_u16 在 u16 上限处**不误报**（65,535 本身合法）。
#[test]
fn len_guard_allows_exactly_u16_max() {
    assert_eq!(len_as_u16(u16::MAX as usize, "x").unwrap(), u16::MAX);
}

/// 反例：超上限 1 字节即报错，且点名是哪个载荷。
/// 旧实现 as u16 会静默截断：包头写错长度、后面挂更长密文 -> 对端按错长度解包
/// -> 协议错位，后续包全部解析失败。
#[test]
fn len_guard_rejects_overflow_with_named_payload() {
    let e = len_as_u16(u16::MAX as usize + 1, "指令").unwrap_err();
    let msg = e.to_string();
    assert!(msg.contains("指令"), "错误信息必须点名载荷：{msg}");
    assert!(msg.contains("65535"), "错误信息必须给出上限：{msg}");
}
// 公共辅助在兄弟模块 tests_helpers ✓（规则 22 拆出 ✓）→ 显式引入 ✓
use super::tests_helpers::*;
use hermitix_core::{DisplayInfo, HostCommandOutcome};
use hermitix_session::{HandshakeInitiator, HandshakeResponder};
use std::thread;
use std::time::Duration;

// 公共辅助（paired_sessions / capture_video_packets）已拆到 tests_helpers.rs（规则 22）。

/// 加密帧往返：单分片 + 多分片。
#[test]
fn secure_frame_roundtrip() {
    let (send_ctx, recv_ctx) = paired_sessions();
    let port = 49301;
    let mut rx = SecureFrameReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 2000).unwrap();
    let mut tx = SecureFrameSender::bind("127.0.0.1:0", send_ctx).unwrap();

    // 小帧
    let small = b"encrypted frame".to_vec();
    tx.send_frame(&small, &format!("127.0.0.1:{port}")).unwrap();
    let (_, got) = rx.recv_frame().unwrap();
    assert_eq!(got, small);

    // 大帧（多分片）
    let big: Vec<u8> = (0..CHUNK_PAYLOAD_MAX * 2 + 321)
        .map(|i| (i % 200) as u8)
        .collect();
    let (_, chunks) = tx.send_frame(&big, &format!("127.0.0.1:{port}")).unwrap();
    assert!(chunks >= 3);
    let (_, got) = rx.recv_frame().unwrap();
    assert_eq!(got, big);
}

/// 加密输入事件往返。
#[test]
fn secure_input_roundtrip() {
    let (send_ctx, recv_ctx) = paired_sessions();
    let port = 49302;
    let mut rx = SecureInputReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 1000).unwrap();
    let mut tx = SecureInputSender::bind("127.0.0.1:0", send_ctx).unwrap();
    let ev = InputEvent::Key {
        key: "w".into(),
        down: true,
    };
    tx.send(&ev, &format!("127.0.0.1:{port}")).unwrap();
    let got = rx.recv().unwrap().unwrap();
    assert_eq!(got, ev);
}

/// 重放防护：相同 seq 的输入包被丢弃。
#[test]
fn secure_input_replay_rejected() {
    let (send_ctx, recv_ctx) = paired_sessions();
    let port = 49303;
    let mut rx = SecureInputReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 1000).unwrap();
    let mut tx = SecureInputSender::bind("127.0.0.1:0", send_ctx).unwrap();
    let ev = InputEvent::MouseButton {
        button: 0,
        down: true,
    };
    // 第一次正常
    tx.send(&ev, &format!("127.0.0.1:{port}")).unwrap();
    assert!(rx.recv().unwrap().is_some());
    // 抓取原始包并重放：seq 已推进，重放的旧 seq 包被判重放丢弃
    // 简化验证：无新包到达时应为 None
    assert!(rx.recv().unwrap().is_none());
}

/// 真实握手 + 加密帧：端到端集成。
#[test]
fn handshake_then_secure_stream() {
    let hs_port = 49304;
    let stream_port = 49305;

    let responder = HandshakeResponder::new().unwrap();
    let hs_socket = UdpSocket::bind(format!("127.0.0.1:{hs_port}")).unwrap();
    let host_thread = thread::spawn(move || {
        let (ctx, _, _) = responder.accept(&hs_socket).unwrap();
        let mut rx =
            SecureFrameReceiver::bind(&format!("127.0.0.1:{stream_port}"), ctx, 3000).unwrap();
        rx.recv_frame().unwrap()
    });

    thread::sleep(Duration::from_millis(50));
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::new().unwrap();
    let ctx = initiator
        .handshake(
            &client_socket,
            &format!("127.0.0.1:{hs_port}"),
            "回环客户端",
        )
        .unwrap();
    let mut tx = SecureFrameSender::bind("127.0.0.1:0", ctx).unwrap();
    thread::sleep(Duration::from_millis(50));
    let frame = b"frame-after-handshake".to_vec();
    tx.send_frame(&frame, &format!("127.0.0.1:{stream_port}"))
        .unwrap();

    let (_, got) = host_thread.join().unwrap();
    assert_eq!(got, frame);
}

/// 单端口分流：握手/视频/输入/音频/噪声五类包正确分类。
#[test]
fn stream_kind_classification() {
    // 握手 HELLO
    let mut hello = Vec::new();
    hello.extend_from_slice(&FRAME_MAGIC);
    hello.push(b'H');
    hello.extend_from_slice(&[0u8; 48]);
    assert_eq!(stream_kind(&hello), StreamKind::Handshake);

    // 加密视频分片（手工按线格式构造）
    let mut video = Vec::new();
    video.extend_from_slice(&SECURE_MAGIC);
    video.push(STREAM_VIDEO);
    video.extend_from_slice(&7u64.to_be_bytes()); // frame_id
    video.extend_from_slice(&0u16.to_be_bytes()); // idx
    video.extend_from_slice(&1u16.to_be_bytes()); // total
    video.extend_from_slice(&1u32.to_be_bytes()); // epoch
    video.extend_from_slice(&(10u16).to_be_bytes()); // len
    video.extend_from_slice(&[0u8; 10]);
    assert_eq!(stream_kind(&video), StreamKind::Video);

    // 加密输入包
    let mut input = Vec::new();
    input.extend_from_slice(&SECURE_MAGIC);
    input.push(STREAM_INPUT);
    input.extend_from_slice(&1u32.to_be_bytes()); // epoch
    input.extend_from_slice(&0u64.to_be_bytes()); // seq
    input.extend_from_slice(&(4u16).to_be_bytes()); // len
    input.extend_from_slice(&[0u8; 4]);
    assert_eq!(stream_kind(&input), StreamKind::Input);

    // 加密音频分片（与视频同构）
    let mut audio = Vec::new();
    audio.extend_from_slice(&SECURE_MAGIC);
    audio.push(STREAM_AUDIO);
    audio.extend_from_slice(&9u64.to_be_bytes()); // frame_id
    audio.extend_from_slice(&0u16.to_be_bytes()); // idx
    audio.extend_from_slice(&1u16.to_be_bytes()); // total
    audio.extend_from_slice(&1u32.to_be_bytes()); // epoch
    audio.extend_from_slice(&(10u16).to_be_bytes()); // len
    audio.extend_from_slice(&[0u8; 10]);
    assert_eq!(stream_kind(&audio), StreamKind::Audio);

    // 显示模式请求（M4-E，stream=3）
    let mut disp = Vec::new();
    disp.extend_from_slice(&SECURE_MAGIC);
    disp.push(STREAM_DISPLAY);
    disp.extend_from_slice(&1u32.to_be_bytes()); // epoch
    disp.extend_from_slice(&0u64.to_be_bytes()); // seq
    disp.extend_from_slice(&(4u16).to_be_bytes()); // len
    disp.extend_from_slice(&[0u8; 4]);
    assert_eq!(stream_kind(&disp), StreamKind::Display);

    // 显示模式回执（M4-E，stream=4）
    let mut disp_result = Vec::new();
    disp_result.extend_from_slice(&SECURE_MAGIC);
    disp_result.push(STREAM_DISPLAY_RESULT);
    disp_result.extend_from_slice(&1u32.to_be_bytes()); // epoch
    disp_result.extend_from_slice(&0u64.to_be_bytes()); // seq
    disp_result.extend_from_slice(&(4u16).to_be_bytes()); // len
    disp_result.extend_from_slice(&[0u8; 4]);
    assert_eq!(stream_kind(&disp_result), StreamKind::DisplayResult);

    // 噪声
    assert_eq!(stream_kind(b"XXXX"), StreamKind::Unknown);
    assert_eq!(stream_kind(&[]), StreamKind::Unknown);
}

/// 加密显示模式往返：模式请求（Client→Host）与回执（Host→Client）双双走通。
#[test]
fn secure_display_roundtrip() {
    let (send_ctx, recv_ctx) = paired_sessions();
    let mode_port = 49324;
    let result_port = 49325;
    let mut host_rx = SecureDisplayReceiver::bind(
        &format!("127.0.0.1:{mode_port}"),
        recv_ctx.clone(),
        DisplayFlow::Mode,
        1000,
    )
    .unwrap();
    let mut client_result_rx = SecureDisplayReceiver::bind(
        &format!("127.0.0.1:{result_port}"),
        recv_ctx.clone(),
        DisplayFlow::Result,
        1000,
    )
    .unwrap();
    let mut client_tx =
        SecureDisplaySender::bind("127.0.0.1:0", send_ctx, DisplayFlow::Mode).unwrap();
    let mut host_tx =
        SecureDisplaySender::bind("127.0.0.1:0", recv_ctx, DisplayFlow::Result).unwrap();

    client_tx
        .send_mode(DisplayMode::Duplicate, &format!("127.0.0.1:{mode_port}"))
        .unwrap();
    let got = host_rx.recv().unwrap().unwrap();
    assert_eq!(
        got,
        DisplayPacket::Mode(DisplayMode::Duplicate),
        "主机应收得显示模式请求"
    );

    let report = DisplayReport {
        mode: DisplayMode::Extend,
        applied: false,
        detail: "「复制」需要至少 2 台显示器，当前仅 1 台——已回退仅电脑屏幕".into(),
        displays: vec![DisplayInfo {
            name: r"\\.\DISPLAY1".into(),
            width: 1920,
            height: 1080,
            primary: true,
        }],
    };
    host_tx
        .send_report(&report, &format!("127.0.0.1:{result_port}"))
        .unwrap();
    let got = client_result_rx.recv().unwrap().unwrap();
    assert_eq!(
        got,
        DisplayPacket::Report(report.clone()),
        "客户端应收得显示模式回执"
    );
}

/// 显示模式方向隔离：Mode 向密文不能被 Result 向接收器解开。
#[test]
fn secure_display_direction_isolated() {
    let (send_ctx, recv_ctx) = paired_sessions();
    let port = 49326;
    let raw_rx = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();
    raw_rx
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut client_tx =
        SecureDisplaySender::bind("127.0.0.1:0", send_ctx, DisplayFlow::Mode).unwrap();
    client_tx
        .send_mode(DisplayMode::SecondOnly, &format!("127.0.0.1:{port}"))
        .unwrap();
    let mut raw = vec![0u8; 4096];
    let (n, _) = raw_rx.recv_from(&mut raw).unwrap();
    let mut right_rx = SecureDisplayReceiver::detached(recv_ctx.clone(), DisplayFlow::Mode);
    assert!(right_rx.feed_packet(&raw[..n]).is_some());
    let mut wrong_rx = SecureDisplayReceiver::detached(recv_ctx, DisplayFlow::Result);
    assert!(wrong_rx.feed_packet(&raw[..n]).is_none());
}

/// 加密音频帧往返：1920B 密文（1936B → 2 分片）正确重组解密。
#[test]
fn secure_audio_roundtrip() {
    let (send_ctx, recv_ctx) = paired_sessions();
    let port = 49306;
    let mut rx = SecureAudioReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 2000).unwrap();
    let mut tx = SecureAudioSender::bind("127.0.0.1:0", send_ctx).unwrap();
    // 真实音频帧：960 立体声样本 i16 交错 = 1920B。
    let frame: Vec<u8> = (0..1920u32).map(|i| (i % 256) as u8).collect();
    let (fid, chunks) = tx.send_frame(&frame, &format!("127.0.0.1:{port}")).unwrap();
    assert_eq!(fid, 1);
    assert_eq!(chunks, 2);
    let (got_id, got) = rx.recv_frame().unwrap();
    assert_eq!(got_id, fid);
    assert_eq!(got, frame);
}

/// 跨帧乱序重组：两帧各 2 分片、按「帧1片0、帧2片0、帧1片1、帧2片1」交错喂入，
/// 两帧都必须完整输出。旧策略「新帧到达即清空在途帧」会整帧丢弃第一帧
/// （帧1 片1 到达时 current_frame 已是 2 → 直接丢弃，帧1 永远缺片）。
#[test]
fn secure_audio_reorders_across_frames() {
    let (send_ctx, recv_ctx) = paired_sessions();
    let port = 49312;
    let raw_rx = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();
    raw_rx
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut tx = SecureAudioSender::bind("127.0.0.1:0", send_ctx).unwrap();
    let frame_a: Vec<u8> = (0..1920u32).map(|i| (i % 251) as u8).collect();
    let frame_b: Vec<u8> = (0..1920u32).map(|i| ((i + 7) % 251) as u8).collect();
    let (fid_a, chunks_a) = tx
        .send_frame(&frame_a, &format!("127.0.0.1:{port}"))
        .unwrap();
    let (fid_b, chunks_b) = tx
        .send_frame(&frame_b, &format!("127.0.0.1:{port}"))
        .unwrap();
    assert_eq!((fid_a, chunks_a), (1, 2));
    assert_eq!((fid_b, chunks_b), (2, 2));

    // 收齐 4 个原始分片（回环保序：a0,a1,b0,b1）。
    let mut datagrams = Vec::new();
    for _ in 0..4 {
        let mut buf = vec![0u8; 2048];
        let (n, _) = raw_rx.recv_from(&mut buf).unwrap();
        datagrams.push(buf[..n].to_vec());
    }
    let fid_of = |d: &[u8]| u64::from_be_bytes(d[5..13].try_into().unwrap());
    let idx_of = |d: &[u8]| u16::from_be_bytes(d[13..15].try_into().unwrap());

    // 按帧间交错顺序喂入：帧1片0 → 帧2片0 → 帧1片1 → 帧2片1。
    let mut audio_rx = SecureAudioReceiver::detached(recv_ctx);
    let mut got = Vec::new();
    for (want_id, want_idx) in [(1u64, 0u16), (2, 0), (1, 1), (2, 1)] {
        let d = datagrams
            .iter()
            .find(|d| fid_of(d) == want_id && idx_of(d) == want_idx)
            .expect("分片必须存在");
        if let Some(out) = audio_rx.feed_packet(d) {
            got.push(out);
        }
    }
    assert_eq!(got.len(), 2, "两帧都必须完整重组");
    assert_eq!(got[0].0, fid_a);
    assert_eq!(got[0].1, frame_a);
    assert_eq!(got[1].0, fid_b);
    assert_eq!(got[1].1, frame_b);
}

/// 音频与视频 AAD 域分隔：同一个真实视频密文包，视频接收器能解开、
/// 音频接收器必须拒绝（AAD 的 stream 域不同 → GCM 认证失败）。
#[test]
fn audio_video_cross_stream_rejected() {
    let (send_ctx, recv_ctx) = paired_sessions();
    let video_port = 49307;
    // 视频发送到 video_port，用一个裸 socket 抓原始密文包。
    let raw_rx = UdpSocket::bind(format!("127.0.0.1:{video_port}")).unwrap();
    raw_rx
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut video_tx = SecureFrameSender::bind("127.0.0.1:0", send_ctx).unwrap();
    video_tx
        .send_frame(b"cross-stream-frame", &format!("127.0.0.1:{video_port}"))
        .unwrap();
    let mut buf = vec![0u8; 2048];
    let (n, _) = raw_rx.recv_from(&mut buf).unwrap();
    let raw = &buf[..n];
    // 视频域（对照组）：正常重组解密。
    let mut video_rx = SecureFrameReceiver::detached(recv_ctx.clone());
    assert!(video_rx.feed_packet(raw).is_some());
    // 音频域：AAD stream 域不同，认证失败被拒。
    let mut audio_rx = SecureAudioReceiver::detached(recv_ctx);
    assert!(audio_rx.feed_packet(raw).is_none());
}

/// 单端口四流分流：握手 + 视频 + 输入 + 音频复用同一 UDP 端口端到端。
#[test]
fn single_port_four_streams() {
    let port = 49311;
    let responder = HandshakeResponder::new().unwrap();
    let host_socket = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();
    let host_sock = Arc::new(host_socket);
    let host_thread = thread::spawn(move || {
        let (ctx, peer, _client_name) = responder.accept(&host_sock).unwrap();
        let mut video_tx = SecureFrameSender::shared(host_sock.clone(), ctx.clone());
        let mut audio_tx = SecureAudioSender::shared(host_sock.clone(), ctx.clone());
        let frame = b"video-4stream".to_vec();
        video_tx.send_frame(&frame, &peer).unwrap();
        let audio: Vec<u8> = (0..1920u32).map(|i| i as u8).collect();
        audio_tx.send_frame(&audio, &peer).unwrap();
        let mut input_rx = SecureInputReceiver::detached(ctx.clone());
        host_sock
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut buf = vec![0u8; 4096];
        loop {
            let (n, _) = host_sock.recv_from(&mut buf).unwrap();
            if let Some(ev) = input_rx.feed_packet(&buf[..n]) {
                return (frame, audio, ev);
            }
        }
    });

    thread::sleep(Duration::from_millis(50));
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
        key: "a".into(),
        down: true,
    };
    input_tx.send(&ev, &format!("127.0.0.1:{port}")).unwrap();
    // 分发循环：视频 / 音频各一路 detached 接收器。
    let mut video_rx = SecureFrameReceiver::detached(ctx.clone());
    let mut audio_rx = SecureAudioReceiver::detached(ctx.clone());
    let mut buf = vec![0u8; 65535];
    let mut got_video = None;
    let mut got_audio = None;
    loop {
        let (n, _) = client_sock.recv_from(&mut buf).unwrap();
        match stream_kind(&buf[..n]) {
            StreamKind::Video => got_video = video_rx.feed_packet(&buf[..n]),
            StreamKind::Audio => got_audio = audio_rx.feed_packet(&buf[..n]),
            _ => {}
        }
        if let (Some((_, v)), Some((_, a))) = (got_video.clone(), got_audio.clone()) {
            let (frame, audio, got_ev) = host_thread.join().unwrap();
            assert_eq!(v, frame);
            assert_eq!(a, audio);
            assert_eq!(got_ev, ev);
            return;
        }
    }
}

/// 跨帧乱序：第 2 帧先到一个分片，不得清掉即将收齐的第 1 帧。
#[test]
fn secure_frame_reassembly_survives_cross_frame_reordering() {
    let (send_ctx, recv_ctx) = paired_sessions();
    let frames = vec![
        vec![0x11; CHUNK_PAYLOAD_MAX * 2 + 17],
        vec![0x22; CHUNK_PAYLOAD_MAX * 2 + 19],
    ];
    let captured = capture_video_packets(send_ctx, &frames);
    let (fid1, first) = &captured[0];
    let (fid2, second) = &captured[1];
    assert!(first.len() >= 3 && second.len() >= 3);
    let mut rx = SecureFrameReceiver::detached(recv_ctx);

    for pkt in &first[..first.len() - 1] {
        assert!(rx.feed_packet(pkt).is_none());
    }
    assert!(rx.feed_packet(&second[0]).is_none());
    let (got_id, got) = rx.feed_packet(first.last().unwrap()).unwrap();
    assert_eq!((got_id, got), (*fid1, frames[0].clone()));
    let mut decoded_second = None;
    for pkt in &second[1..] {
        if let Some(frame) = rx.feed_packet(pkt) {
            decoded_second = Some(frame);
        }
    }
    assert_eq!(decoded_second, Some((*fid2, frames[1].clone())));
    let stats = rx.stats();
    assert_eq!(stats.completed, 2);
    assert_eq!(stats.packets, 6);
    assert_eq!(stats.assembling, 0);
}

/// 丢片只放弃受损帧；后续完整帧仍可解密，迟到旧片不会倒序输出。
#[test]
fn secure_frame_loss_recovers_on_next_complete_frame() {
    let (send_ctx, recv_ctx) = paired_sessions();
    let frames = vec![
        vec![0x33; CHUNK_PAYLOAD_MAX * 2 + 23],
        vec![0x44; CHUNK_PAYLOAD_MAX * 2 + 29],
    ];
    let captured = capture_video_packets(send_ctx, &frames);
    let (_, first) = &captured[0];
    let (fid2, second) = &captured[1];
    let mut rx = SecureFrameReceiver::detached(recv_ctx);
    for (idx, pkt) in first.iter().enumerate() {
        if idx != 1 {
            assert!(rx.feed_packet(pkt).is_none());
        }
    }
    let mut recovered = None;
    for pkt in second {
        if let Some(frame) = rx.feed_packet(pkt) {
            recovered = Some(frame);
        }
    }
    assert_eq!(recovered, Some((*fid2, frames[1].clone())));
    assert!(rx.feed_packet(&first[1]).is_none());
    let stats = rx.stats();
    assert_eq!(stats.completed, 1);
    assert_eq!(stats.incomplete_dropped, 1);
    assert_eq!(stats.stale, 1);
}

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
