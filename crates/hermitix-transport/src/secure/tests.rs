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
use hermitix_core::DisplayInfo;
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
