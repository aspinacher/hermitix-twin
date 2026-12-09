//! Hermitix Twin 同机回环集成测试套件（M2-T06：IT-01 ~ IT-13）。
//!
//! 两种干净模式（均为零外部依赖的真实 UDP 回环）：
//! - 模式 A（纯协议层）：tx_sock = bind(:0)，rx_sock = bind(:0) 取端口 P，
//!   send → recv → feed_packet。无需线程、无端口竞争。
//! - 模式 B（真实握手）：Host 线程 bind P + accept + 同 socket 收发；
//!   Client bind(:0) 握手后同 socket 收发。
//!
//! 覆盖：握手一致性 / PIN 门控 / 视频分片 / 输入 / 音频 / 单端口四流 /
//!       跨会话拒绝 / 抖动缓冲 / 缺片重组 / TOFU / 重接受与保活。

use hermitix_audio::{frame_from_bytes, frame_to_bytes, AudioJitterBuffer, AUDIO_FRAME_SAMPLES};
use hermitix_core::{HermitixError, InputEvent};
use hermitix_crypto::{derive_session_keys, IdentityKeypair};
use hermitix_session::{HandshakeInitiator, HandshakeResponder, SessionContext, TrustStore};
use hermitix_transport::secure::{
    stream_kind, SecureAudioReceiver, SecureAudioSender, SecureFrameReceiver, SecureFrameSender,
    SecureInputReceiver, SecureInputSender, StreamKind,
};
use std::net::UdpSocket;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

// ---------------------------------------------------------------- 辅助

/// 建一对对称会话（不经网络，纯协议层测试用）。
fn paired_sessions() -> (SessionContext, SessionContext) {
    let alice = IdentityKeypair::generate().unwrap();
    let bob = IdentityKeypair::generate().unwrap();
    let shared_a = alice.diffie_hellman(bob.public_bytes());
    let shared_b = bob.diffie_hellman(alice.public_bytes());
    let ka = derive_session_keys(b"loopback-salt-0000", &shared_a).unwrap();
    let kb = derive_session_keys(b"loopback-salt-0000", &shared_b).unwrap();
    assert_eq!(ka.av, kb.av, "两侧 av_key 必须一致");
    assert_eq!(ka.input, kb.input, "两侧 input_key 必须一致");
    let mk = |keys| SessionContext {
        session_id: [0xAA, 0xBB, 0xCC, 0xDD],
        epoch: 7,
        keys,
        peer_pubkey: [0u8; 32],
        protocol_version: hermitix_core::PROTOCOL_VERSION,
        peer_caps: 0,
        cipher: hermitix_crypto::CipherKind::Aes256Gcm,
    };
    (mk(ka), mk(kb))
}

/// 生成一帧确定性测试音频（960 交错 i16 = 480 立体声帧 = 10ms）。
fn mic_frame(marker: i16) -> Vec<i16> {
    (0..AUDIO_FRAME_SAMPLES)
        .map(|i| (((i as i32 % 512) - 256) as i16).wrapping_add(marker))
        .collect()
}

// ---------------------------------------------------------------- IT-01

/// IT-01：真实 UDP 握手上双方会话参数逐字段一致，公钥镜像记录。
#[test]
fn it01_handshake_over_udp_matches_keys() {
    // 端口在主线程绑定并**把 socket 移入宿主线程**——不在「探测→释放→再绑」之间
    // 留窗口（旧模式在并发下会因 EADDRINUSE 间歇失败）。
    let host_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = host_sock.local_addr().unwrap().port();
    let responder = HandshakeResponder::with_pin("246810").unwrap();
    let host_pub = responder.public_key();
    let host = thread::spawn(move || {
        let sock = Arc::new(host_sock);
        responder.accept(&sock).unwrap().0 // 只需上下文
    });
    thread::sleep(Duration::from_millis(50));
    let client_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let ctx = HandshakeInitiator::with_pin("246810")
        .unwrap()
        .handshake(&client_sock, &format!("127.0.0.1:{port}"), "回环客户端")
        .unwrap();
    let host_ctx = host.join().unwrap();
    assert_eq!(ctx.session_id, host_ctx.session_id, "session_id 一致");
    assert_eq!(ctx.epoch, host_ctx.epoch, "epoch 一致");
    assert_eq!(ctx.av_key(), host_ctx.av_key(), "av_key 一致");
    assert_eq!(ctx.input_key(), host_ctx.input_key(), "input_key 一致");
    // Client 记录的 peer 公钥正是 Host 声明的公钥。
    assert_eq!(ctx.peer_pubkey, host_pub, "Client 应记录 Host 公钥");
    // Host 记录的是 Client 公钥：非零且与 Host 自身公钥不同（镜像生效）。
    assert_ne!(host_ctx.peer_pubkey, [0u8; 32], "Host 应记录对端公钥");
    assert_ne!(
        host_ctx.peer_pubkey, host_pub,
        "Host 记录的应是 Client 而非自身公钥"
    );
}

// ---------------------------------------------------------------- IT-02

/// IT-02a：PIN 不一致 → **握手期即被校验往返拒绝**（PinMismatch），半可用会话不再出现。
/// （2026-11-28 语义升级：旧版为「握手完成但首帧 AEAD 失败」，评审 B-1 修复后本用例同步。）
#[test]
fn it02_pin_mismatch_blocks_secure_channel() {
    // 端口在主线程绑定并**把 socket 移入宿主线程**——不在「探测→释放→再绑」之间
    // 留窗口（旧模式在并发下会因 EADDRINUSE 间歇失败）。
    let host_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = host_sock.local_addr().unwrap().port();
    let responder = HandshakeResponder::with_pin("111111").unwrap();
    let host = thread::spawn(move || {
        let sock = Arc::new(host_sock);
        // 主机侧同样必须收到 PinMismatch（不会进入串流状态）。
        let err = responder
            .accept(&sock)
            .err()
            .expect("主机侧必须拒绝错误 PIN");
        assert!(
            format!("{err}").contains("配对码不一致"),
            "主机侧错误应为 PIN 语义: {err}"
        );
    });
    thread::sleep(Duration::from_millis(50));
    let client_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let err = HandshakeInitiator::with_pin("222222") // 错误 PIN
        .unwrap()
        .handshake(&client_sock, &format!("127.0.0.1:{port}"), "回环客户端")
        .err()
        .expect("错误 PIN 必须在握手期失败");
    assert!(
        format!("{err}").contains("配对码不一致"),
        "客户端错误应为 PIN 语义: {err}"
    );
    host.join().unwrap();
}

/// IT-02b：PIN 一致 → 加密通道可用（对照组，证明 02a 的失败确由 PIN 引起）。
#[test]
fn it02b_pin_match_opens_secure_channel() {
    // 端口在主线程绑定并**把 socket 移入宿主线程**——不在「探测→释放→再绑」之间
    // 留窗口（旧模式在并发下会因 EADDRINUSE 间歇失败）。
    let host_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = host_sock.local_addr().unwrap().port();
    let responder = HandshakeResponder::with_pin("111111").unwrap();
    let host = thread::spawn(move || {
        let sock = Arc::new(host_sock);
        let (ctx, peer, _client_name) = responder.accept(&sock).unwrap();
        let mut tx = SecureFrameSender::shared(sock.clone(), ctx);
        tx.send_frame(b"secret-frame".as_slice(), &peer).unwrap();
        sock
    });
    thread::sleep(Duration::from_millis(50));
    let client_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let ctx = HandshakeInitiator::with_pin("111111")
        .unwrap()
        .handshake(&client_sock, &format!("127.0.0.1:{port}"), "回环客户端")
        .unwrap();
    let _ = host.join().unwrap();
    client_sock
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut rx = SecureFrameReceiver::detached(ctx);
    let mut buf = vec![0u8; 65535];
    let (n, _) = client_sock.recv_from(&mut buf).unwrap();
    let (_fid, data) = rx.feed_packet(&buf[..n]).expect("PIN 一致 → AEAD 必须解出");
    assert_eq!(data, b"secret-frame", "同 PIN 通道载荷一致");
}

// ---------------------------------------------------------------- IT-03

/// IT-03：视频大帧（2500B > 单分片上限 1400B → 2 分片）加密往返重组。
#[test]
fn it03_secure_video_two_fragments_roundtrip() {
    let (a, b) = paired_sessions();
    let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let payload: Vec<u8> = (0..2500u32).map(|i| (i * 7 % 251) as u8).collect();
    let mut tx = SecureFrameSender::shared(Arc::new(tx_sock), a);
    tx.send_frame(&payload, &target).unwrap();
    let mut rx = SecureFrameReceiver::detached(b);
    let mut buf = vec![0u8; 65535];
    // 收齐两片：第一片不应产出，第二片到齐后重组。
    let mut got = None;
    for _ in 0..2 {
        let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
        if let Some(v) = rx.feed_packet(&buf[..n]) {
            got = Some(v);
        }
    }
    let (fid, data) = got.expect("两片到齐必须重组出帧");
    assert_eq!(data, payload, "重组载荷必须逐字节一致");
    let _ = fid; // frame_id 为会话内单调计数，此处不断言具体值
}

// ---------------------------------------------------------------- IT-04

/// IT-04：输入事件五类（移动/按键/滚轮/键盘/保活）加密往返。
#[test]
fn it04_input_events_roundtrip() {
    let (host_ctx, client_ctx) = paired_sessions();
    let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let events = [
        InputEvent::MouseMove { nx: 0.25, ny: 0.75 },
        InputEvent::MouseButton {
            button: 0,
            down: true,
        },
        InputEvent::MouseButton {
            button: 2,
            down: false,
        },
        InputEvent::Scroll { dx: 0, dy: -3 },
        InputEvent::Key {
            key: "F5".into(),
            down: true,
        },
        InputEvent::Keepalive,
    ];
    let mut tx = SecureInputSender::shared(Arc::new(tx_sock), client_ctx);
    let mut rx = SecureInputReceiver::detached(host_ctx);
    let mut buf = vec![0u8; 65535];
    for ev in &events {
        tx.send(ev, &target).unwrap();
        let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
        let got = rx.feed_packet(&buf[..n]).expect("输入包必须解出");
        assert_eq!(&got, ev, "事件往返必须逐字段一致: {ev:?}");
    }
}

// ---------------------------------------------------------------- IT-05

/// IT-05：音频帧（960 交错 i16 = 1920B）加密往返 + 格式契约。
#[test]
fn it05_audio_frame_roundtrip_and_format_contract() {
    let (host_ctx, client_ctx) = paired_sessions();
    let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let frame = mic_frame(1000);
    // 格式契约：960 样本 ↔ 1920B（小端，无头）。
    let bytes = frame_to_bytes(&frame);
    assert_eq!(bytes.len(), 1920, "960 样本 i16 = 1920B");
    assert_eq!(frame_from_bytes(&bytes), frame, "bytes↔samples 必须可逆");
    let mut tx = SecureAudioSender::shared(Arc::new(tx_sock), host_ctx);
    tx.send_frame(&bytes, &target).unwrap();
    let mut rx = SecureAudioReceiver::detached(client_ctx);
    let mut buf = vec![0u8; 65535];
    // 1920B 超过单包上限 → 分 2 片，收齐到解出为止（同视频分片协议）。
    let mut got = None;
    for _ in 0..3 {
        match rx_sock.recv_from(&mut buf) {
            Ok((n, _)) => {
                if let Some(v) = rx.feed_packet(&buf[..n]) {
                    got = Some(v);
                    break;
                }
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(e) => panic!("接收音频分片失败: {e}"),
        }
    }
    let (_seq, got) = got.expect("两片到齐必须解出音频帧");
    assert_eq!(got.len(), 1920, "AEAD 解出明文 = 960 样本 i16");
    assert_eq!(frame_from_bytes(&got), frame, "音频样本必须逐点一致");
}

// ---------------------------------------------------------------- IT-06

/// IT-06：单端口四流端到端——握手/视频/输入/音频走同一 socket 同一端口。
#[test]
fn it06_single_port_four_streams_e2e() {
    // 端口在主线程绑定并**把 socket 移入宿主线程**——不在「探测→释放→再绑」之间
    // 留窗口（旧模式在并发下会因 EADDRINUSE 间歇失败）。
    let host_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = host_sock.local_addr().unwrap().port();
    let responder = HandshakeResponder::new().unwrap();
    let host = thread::spawn(move || {
        let sock = Arc::new(host_sock);
        let (ctx, peer, _client_name) = responder.accept(&sock).unwrap();
        let mut video_tx = SecureFrameSender::shared(sock.clone(), ctx.clone());
        let mut audio_tx = SecureAudioSender::shared(sock.clone(), ctx.clone());
        let frame = b"video-4stream".to_vec();
        video_tx.send_frame(&frame, &peer).unwrap();
        let audio_frame = mic_frame(7);
        audio_tx
            .send_frame(&frame_to_bytes(&audio_frame), &peer)
            .unwrap();
        // Host 收输入回传（同一 socket）。
        let mut input_rx = SecureInputReceiver::detached(ctx);
        sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut buf = vec![0u8; 4096];
        loop {
            let (n, _) = sock.recv_from(&mut buf).unwrap();
            if let Some(ev) = input_rx.feed_packet(&buf[..n]) {
                return (frame, audio_frame, ev);
            }
        }
    });
    thread::sleep(Duration::from_millis(50));
    let client = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let ctx = HandshakeInitiator::new()
        .unwrap()
        .handshake(&client, &format!("127.0.0.1:{port}"), "回环客户端")
        .unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut input_tx = SecureInputSender::shared(client.clone(), ctx.clone());
    let ev = InputEvent::Key {
        key: "a".into(),
        down: true,
    };
    input_tx.send(&ev, &format!("127.0.0.1:{port}")).unwrap();
    // 分发循环：按 stream_kind 路由到两路 detached 接收器。
    let mut video_rx = SecureFrameReceiver::detached(ctx.clone());
    let mut audio_rx = SecureAudioReceiver::detached(ctx);
    let mut buf = vec![0u8; 65535];
    let mut got_video = None;
    let mut got_audio = None;
    let mut classified = 0;
    loop {
        let (n, _) = client.recv_from(&mut buf).unwrap();
        match stream_kind(&buf[..n]) {
            StreamKind::Video => got_video = video_rx.feed_packet(&buf[..n]),
            StreamKind::Audio => got_audio = audio_rx.feed_packet(&buf[..n]),
            _ => {}
        }
        classified += 1;
        if let (Some((_, v)), Some((_, a))) = (got_video.clone(), got_audio.clone()) {
            let (host_frame, host_audio, host_ev) = host.join().unwrap();
            assert_eq!(v, host_frame, "视频流载荷一致");
            assert_eq!(frame_from_bytes(&a), host_audio, "音频流样本一致");
            assert_eq!(host_ev, ev, "输入流事件一致");
            assert!(classified >= 3, "四流共端口：握手外的三类包都被分类");
            return;
        }
    }
}

// ---------------------------------------------------------------- IT-07

/// IT-07：跨会话密钥解包拒绝（另一握手派生的接收器喂入必失败）。
#[test]
fn it07_foreign_session_key_rejected() {
    // A/B 两个独立会话（不同 salt → 不同密钥）。
    let alice = IdentityKeypair::generate().unwrap();
    let bob = IdentityKeypair::generate().unwrap();
    let keys_a = derive_session_keys(
        b"salt-A----------",
        &alice.diffie_hellman(bob.public_bytes()),
    )
    .unwrap();
    let keys_b = derive_session_keys(
        b"salt-B----------",
        &alice.diffie_hellman(bob.public_bytes()),
    )
    .unwrap();
    let ctx_a = SessionContext {
        session_id: [1; 4],
        epoch: 1,
        keys: keys_a,
        peer_pubkey: [0u8; 32],
        protocol_version: hermitix_core::PROTOCOL_VERSION,
        peer_caps: 0,
        cipher: hermitix_crypto::CipherKind::Aes256Gcm,
    };
    let ctx_b = SessionContext {
        session_id: [2; 4],
        epoch: 1,
        keys: keys_b,
        peer_pubkey: [0u8; 32],
        protocol_version: hermitix_core::PROTOCOL_VERSION,
        peer_caps: 0,
        cipher: hermitix_crypto::CipherKind::Aes256Gcm,
    };
    assert_ne!(ctx_a.av_key(), ctx_b.av_key(), "不同 salt → 不同 av_key");
    let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let payload: Vec<u8> = (0..100u32).map(|i| i as u8).collect();
    let mut tx = SecureFrameSender::shared(Arc::new(tx_sock), ctx_a.clone());
    tx.send_frame(&payload, &target).unwrap();
    let mut foreign = SecureFrameReceiver::detached(ctx_b);
    let mut buf = vec![0u8; 65535];
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    let pkt = buf[..n].to_vec();
    assert!(
        foreign.feed_packet(&pkt).is_none(),
        "外会话密钥必须认证失败"
    );
    // 对照组：用 A 自己的接收器解同一包——成功（证明失败确由密钥不同引起）。
    let mut own = SecureFrameReceiver::detached(ctx_a);
    let v = own.feed_packet(&pkt).expect("同会话必须解出");
    assert_eq!(v.1, payload, "同会话重组载荷一致");
}

// ---------------------------------------------------------------- IT-08

/// IT-08：抖动缓冲平滑——预填充门控、连续播放、欠载补静音、晚到丢弃、统计。
#[test]
fn it08_jitter_buffer_smooths_playback() {
    let mut jb = AudioJitterBuffer::with_limits(3, 40);
    // 预填充门控：未满 3 帧不起播。
    jb.push(0, mic_frame(1));
    jb.push(1, mic_frame(2));
    assert!(!jb.is_playing());
    assert!(jb.pop().is_none(), "预填充未满不得起播");
    jb.push(2, mic_frame(3));
    let f0 = jb.pop().expect("预填充满 → 起播");
    assert_eq!(f0, mic_frame(1), "起播帧为 seq 0（内容标记为 1）");
    assert_eq!(jb.pop(), Some(mic_frame(2)));
    assert_eq!(jb.pop(), Some(mic_frame(3)));
    assert_eq!(jb.level_ms(), 0);
    // 欠载：无新包也按 10ms 节奏吐静音帧（补静音保持时钟）。
    let under = jb.pop().expect("欠载须补静音帧");
    assert!(under.iter().all(|&s| s == 0), "欠载帧必须全静音");
    // 晚到丢弃：回填已播放区间更早的 seq 应被丢弃。
    jb.push(9, mic_frame(9));
    jb.push(10, mic_frame(10));
    jb.push(11, mic_frame(11));
    let _ = jb.pop(); // 吐 seq 9
    jb.push(2, mic_frame(2)); // 晚到（next_seq 已远大于 2）
    jb.push(1, mic_frame(1));
    let stats = jb.stats();
    assert!(stats.late_dropped >= 1, "晚到帧必须计入统计");
    assert!(stats.underruns >= 1, "欠载必须计入统计");
    assert_eq!(
        stats.pushed, 6,
        "成功入队计次（0,1,2,9,10,11；两个晚到帧不计）"
    );
    // 队列容量上限：连续灌入超过容量时最早帧被挤出（不无限增长）。
    let mut jb2 = AudioJitterBuffer::with_limits(2, 40);
    for i in 0..200u64 {
        jb2.push(i, mic_frame(0));
    }
    assert!(jb2.level_ms() <= 40 * 10, "水位不得超过容量帧数");
}

// ---------------------------------------------------------------- IT-09

/// IT-09：分片协议——缺片不输出；逐片到达后重组（含第二帧 seq 递进）。
#[test]
fn it09_fragment_reassembly_requires_all_chunks() {
    let (a, b) = paired_sessions();
    let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let big: Vec<u8> = (0..4200u32).map(|i| (i * 13 % 253) as u8).collect(); // ≥3 分片
    let small: Vec<u8> = b"tiny-frame".to_vec();
    let mut tx = SecureFrameSender::shared(Arc::new(tx_sock), a);
    tx.send_frame(&big, &target).unwrap();
    tx.send_frame(&small, &target).unwrap();
    let mut rx = SecureFrameReceiver::detached(b);
    let mut buf = vec![0u8; 65535];
    let mut outputs = Vec::new();
    // 收包至超时：loopback 不保证严格保序，缺片期间 feed 不得提前产出，
    // 全部到齐（3 大 + 1 小，多收一片余量）后两帧都必须重组。
    for _ in 0..5 {
        if outputs.len() == 2 {
            break; // 两帧都重组完成，不再等待
        }
        match rx_sock.recv_from(&mut buf) {
            Ok((n, _)) => {
                if let Some(v) = rx.feed_packet(&buf[..n]) {
                    outputs.push(v.1);
                }
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(e) => panic!("接收分片失败: {e}"),
        }
    }
    assert_eq!(outputs.len(), 2, "两帧都必须重组（中间缺片不得提前产出）");
    assert_eq!(outputs[0], big, "大帧重组逐字节一致");
    assert_eq!(outputs[1], small, "小帧紧随其后重组");
}

// ---------------------------------------------------------------- IT-10

/// IT-10：信任状态机（New/Trusted）+ 指纹确定性 + 真实握手指据。
///
/// v0.4.3 互信机制起：库键即指纹——「同库不同公钥」结构性不可达，
/// 不再有 Changed 变体（旧 TOFU「指纹变更硬失败」的判定被移除：
/// 不同指纹就是不同设备 = New，必须完整 PIN 配对；见
/// docs/研发实施/设备互信机制设计.md §4.4）。
#[test]
fn it10_trust_tofu_with_real_handshake() {
    // 内存构造（不落盘用户信任库）：
    //   check 无记录 → New；指纹匹配 → Trusted。
    let trusted_pub = [0x11u8; 32];
    let other_pub = [0x22u8; 32];
    let fp_trusted = TrustStore::fingerprint(&trusted_pub);
    let store: TrustStore = serde_json::from_str(&format!(
        r#"{{"devices":{{"{fp_trusted}":{{"fingerprint":"{fp_trusted}","name":"客厅主机","first_seen":0}}}}}}"#
    ))
    .unwrap();
    assert_eq!(
        store.check(&trusted_pub),
        hermitix_session::TrustCheck::Trusted,
        "同公钥必须校验通过"
    );
    assert_eq!(
        store.check(&other_pub),
        hermitix_session::TrustCheck::New,
        "不同公钥即不同设备：New（需完整 PIN 配对，取代旧 Changed）"
    );
    // 指纹确定性：同一公钥多次计算一致；不同公钥几乎不可能碰撞。
    assert_eq!(TrustStore::fingerprint(&trusted_pub), fp_trusted);
    assert_ne!(fp_trusted, TrustStore::fingerprint(&other_pub));

    // 真实握手证据：Client 记录的 Host 公钥经握手端到端落到校验通过。
    // 端口在主线程绑定并**把 socket 移入宿主线程**——不在「探测→释放→再绑」之间
    // 留窗口（旧模式在并发下会因 EADDRINUSE 间歇失败）。
    let host_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = host_sock.local_addr().unwrap().port();
    let responder = HandshakeResponder::new().unwrap();
    let host_pub = responder.public_key();
    let host = thread::spawn(move || {
        let sock = Arc::new(host_sock);
        let (ctx, _peer, _client_name) = responder.accept(&sock).unwrap();
        ctx
    });
    thread::sleep(Duration::from_millis(50));
    let client_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let ctx = HandshakeInitiator::new()
        .unwrap()
        .handshake(&client_sock, &format!("127.0.0.1:{port}"), "回环客户端")
        .unwrap();
    let _host_ctx = host.join().unwrap();
    assert_eq!(
        store.check(&ctx.peer_pubkey),
        hermitix_session::TrustCheck::New,
        "内存库里没有这把真实公钥：New（首配须走完整 PIN 流程）"
    );
    // 把真实公钥写入内存库后必须 Trusted（等价 mark_mutual 内存效果，不落盘）。
    let fp_real = TrustStore::fingerprint(&ctx.peer_pubkey);
    let store2: TrustStore = serde_json::from_str(&format!(
        r#"{{"devices":{{"{fp_real}":{{"fingerprint":"{fp_real}","name":"客厅主机","first_seen":0}}}}}}"#
    ))
    .unwrap();
    assert_eq!(
        store2.check(&ctx.peer_pubkey),
        hermitix_session::TrustCheck::Trusted,
        "建立信任后同公钥必须通过"
    );
    // 指纹本身来自真实公钥，非零。
    assert_ne!(ctx.peer_pubkey, [0u8; 32]);
    let _ = host_pub;
}
// ---------------------------------------------------------------- IT-11

/// IT-11：主机重接受——同一 socket 上先后两个客户端会话。
/// ① 客户端 A 连接成功后断开；② 向主机 socket 注入残留包（旧会话密文尾巴）；
/// ③ 客户端 B 再连接——必须成功（主机容错 accept 不被残留包卡死）。
#[test]
fn it11_host_reaccepts_sequential_sessions() {
    // 端口在主线程绑定并**把 socket 移入宿主线程**——不在「探测→释放→再绑」之间
    // 留窗口（旧模式在并发下会因 EADDRINUSE 间歇失败）。
    let host_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = host_sock.local_addr().unwrap().port();
    let responder = HandshakeResponder::with_pin("111111").unwrap();
    let host = thread::spawn(move || {
        let sock = Arc::new(host_sock);
        sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut names = Vec::new();
        loop {
            match responder.accept(&sock) {
                Ok((ctx, _peer, name)) => {
                    names.push((hex(&ctx.session_id), name));
                    if names.len() == 2 {
                        break names;
                    }
                }
                Err(HermitixError::Protocol(m)) if m.contains("非法 HELLO") => {
                    continue; // 残留包：容忍（重接受循环的核心语义）
                }
                Err(e) => panic!("accept 意外失败: {e}"),
            }
        }
    });
    thread::sleep(Duration::from_millis(50));

    // 客户端 A：连接成功后立即弃用 socket（模拟断开）。
    let sock_a = UdpSocket::bind("127.0.0.1:0").unwrap();
    let _ctx_a = HandshakeInitiator::with_pin("111111")
        .unwrap()
        .handshake(&sock_a, &format!("127.0.0.1:{port}"), "客户端A")
        .unwrap();

    // 残留包：用 A 的旧会话发一个输入帧尾巴到主机 socket（模拟旧密文尾巴）。
    // 主机 accept 读到它必须判「非法 HELLO」并继续等。
    let garbage = [b'X'; 40];
    let _ = sock_a.send_to(&garbage, format!("127.0.0.1:{port}"));

    // 客户端 B：必须能正常建立第二会话。
    let sock_b = UdpSocket::bind("127.0.0.1:0").unwrap();
    let ctx_b = HandshakeInitiator::with_pin("111111")
        .unwrap()
        .handshake(&sock_b, &format!("127.0.0.1:{port}"), "客户端B")
        .unwrap();

    let names = host.join().unwrap();
    assert_eq!(names.len(), 2);
    assert_eq!(names[0].1, "客户端A");
    assert_eq!(names[1].1, "客户端B");
    assert_ne!(names[0].0, hex(&ctx_b.session_id), "两次会话 ID 必须不同");
}

/// IT-12：accept 尊重调用方读超时，常驻 Host 可周期性响应停止标志。
#[test]
fn it12_accept_honors_socket_read_timeout() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_millis(40)))
        .unwrap();
    let responder = HandshakeResponder::new().unwrap();
    let started = std::time::Instant::now();
    let err = responder
        .accept(&socket)
        .err()
        .expect("无 HELLO 时必须按 socket 超时返回");
    assert!(matches!(err, HermitixError::Network(_)), "实际错误: {err}");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "accept 不得覆盖调用方超时并永久阻塞"
    );
}

/// IT-13：旧会话的 Keepalive 密文不能通过新会话认证；当前会话心跳正常往返。
#[test]
fn it13_stale_session_keepalive_rejected() {
    let (_old_host, old_client) = paired_sessions();
    let (new_host, new_client) = paired_sessions();
    let old_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let new_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx_sock
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
    let mut rx = SecureInputReceiver::detached(new_host);
    let mut buf = [0u8; 1024];

    let mut old_tx = SecureInputSender::shared(old_sock, old_client);
    old_tx.send(&InputEvent::Keepalive, &target).unwrap();
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    assert!(
        rx.feed_packet(&buf[..n]).is_none(),
        "旧会话 Keepalive 不得被新会话接受或用于续期"
    );

    let mut new_tx = SecureInputSender::shared(new_sock, new_client);
    new_tx.send(&InputEvent::Keepalive, &target).unwrap();
    let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
    assert_eq!(
        rx.feed_packet(&buf[..n]),
        Some(InputEvent::Keepalive),
        "当前会话 Keepalive 必须正常解密"
    );
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
