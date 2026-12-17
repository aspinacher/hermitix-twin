//! 回环测试共享夹具（M3-T05 P1b）。
//!
//! 来源：复制自 `crates/hermitix-client/tests/common/mod.rs`（P1a 回环夹具：真握手
//! responder/initiator + RecordingSink + 合成帧）与 loopback_input.rs（主机输入回声），
//! 按 bindings 测试需要适配：
//! - **握手方向反转**：P1a 夹具是「夹具内 initiator+responder 握一次手、两侧 ctx 都
//!   拿到」；bindings 测的是 `connect()` FFI 门面——它自带客户端握手（新 socket、
//!   客户端 ctx 不外露）。故主机侧改为「等 connect 来 accept 的一次性 responder」，
//!   accept 完成后把（host ctx, client 地址）交回主线程（HostSession）。
//! - RecordingSink 改实现 **FFI 面** `hermitix_bindings::MediaSink`（拥有型 Vec<u8>/String
//!   参数版）——测 start_media 全链路（测试 sink → SinkForwarder → MediaSession 分发
//!   线程 → 回调返回测试 sink）。
//!
//! 端口纪律（已知坑）：一律 bind 127.0.0.1:0 + local_addr() 取实际端口，
//! 不用固定端口（固定端口实测过绑定失败；并行测试也互不染）。

#![allow(dead_code)]

use hermitix_core::{tag_payload, MediaKind, VideoEncoderChoice};
use hermitix_media::select_encoder;
use hermitix_session::{HandshakeResponder, SessionContext};
use std::net::UdpSocket;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// 测试统一 PIN（两侧一致 → 握手通过）。
pub const PIN: &str = "246810";

/// 事件汇收到的事件（带全量载荷，小尺寸测试帧下内存可控）。
#[derive(Debug, Clone)]
pub enum SinkEvent {
    VideoFrame {
        frame_id: u64,
        width: u32,
        height: u32,
        bgra: Vec<u8>,
    },
    VideoError {
        code: u16,
        message: String,
    },
    AudioFrame {
        seq: u64,
        pcm: Vec<u8>,
        at: std::time::Instant,
    },
    InputNack {
        seq: u32,
        reason: String,
        code: u16,
    },
    SessionLost {
        code: u16,
        message: String,
    },
}

/// FFI 面记录型事件汇：实现 `hermitix_bindings::MediaSink`（scaffolding 名字绑定的
/// callback interface trait），所有回调进 channel（Mutex 包装满足 Send+Sync 超 trait）。
pub struct FfiRecordingSink {
    tx: Mutex<Sender<SinkEvent>>,
}

impl FfiRecordingSink {
    /// 建（sink, 接收端）对。
    pub fn new() -> (Arc<Self>, Receiver<SinkEvent>) {
        let (tx, rx) = channel();
        (Arc::new(Self { tx: Mutex::new(tx) }), rx)
    }

    /// 阻塞等一帧视频（deadline 内）；超时返回 None。
    pub fn wait_video(
        rx: &Receiver<SinkEvent>,
        deadline: std::time::Instant,
    ) -> Option<(u64, u32, u32, Vec<u8>)> {
        loop {
            let timeout = deadline.saturating_duration_since(std::time::Instant::now());
            if timeout.is_zero() {
                return None;
            }
            match rx.recv_timeout(timeout) {
                Ok(SinkEvent::VideoFrame {
                    frame_id,
                    width,
                    height,
                    bgra,
                }) => return Some((frame_id, width, height, bgra)),
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    }

    /// 排空 channel 中已到达的事件（含到达时刻）。
    pub fn drain(rx: &Receiver<SinkEvent>) -> Vec<SinkEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

impl hermitix_bindings::MediaSink for FfiRecordingSink {
    fn on_video_frame(&self, frame_id: u64, width: u32, height: u32, data: Vec<u8>) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(SinkEvent::VideoFrame {
                frame_id,
                width,
                height,
                bgra: data,
            });
    }

    fn on_video_error(&self, code: u16, message: String) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(SinkEvent::VideoError { code, message });
    }

    fn on_audio_frame(&self, seq: u64, pcm: Vec<u8>) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(SinkEvent::AudioFrame {
                seq,
                pcm,
                at: std::time::Instant::now(),
            });
    }

    fn on_input_nack(&self, seq: u32, reason: String, code: u16) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(SinkEvent::InputNack { seq, reason, code });
    }

    fn on_session_lost(&self, code: u16, message: String) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(SinkEvent::SessionLost { code, message });
    }
}

/// Arc<FfiRecordingSink> 包装：start_media 按值收 Box<dyn MediaSink>，而测试要在多轮
/// start_media（stop→start 重启）间复用同一个记录 sink——本包装按引用转发，
/// 事件仍进同一个 channel。
pub struct SharedSink(pub Arc<FfiRecordingSink>);

impl hermitix_bindings::MediaSink for SharedSink {
    fn on_video_frame(&self, frame_id: u64, width: u32, height: u32, data: Vec<u8>) {
        self.0.on_video_frame(frame_id, width, height, data);
    }
    fn on_video_error(&self, code: u16, message: String) {
        self.0.on_video_error(code, message);
    }
    fn on_audio_frame(&self, seq: u64, pcm: Vec<u8>) {
        self.0.on_audio_frame(seq, pcm);
    }
    fn on_input_nack(&self, seq: u32, reason: String, code: u16) {
        self.0.on_input_nack(seq, reason, code);
    }
    fn on_session_lost(&self, code: u16, message: String) {
        self.0.on_session_lost(code, message);
    }
}

/// accept 完成后交回主线程的主机侧会话产物。
pub struct HostSession {
    /// 主机侧会话上下文（帧/输入/指令发送的密钥来源）。
    pub ctx: SessionContext,
    /// 客户端地址（accept 返回的 peer——主机→客户端发送目标）。
    pub client_addr: String,
}

/// 回环主机：绑定 :0 + 一次性握手 responder 线程（等 `connect()` 来 accept）。
/// 返回（Host socket, 监听地址, 会话接收端）——connect 完成后从接收端取 HostSession。
///
/// 与 P1a handshake_pair 的差异见模块头注（bindings 测 connect 门面，握手由门面发起）。
pub fn spawn_loopback_host() -> (Arc<UdpSocket>, String, Receiver<HostSession>) {
    // 端口在主线程绑定——不在「探测→释放→再绑」之间留窗口（loopback.rs it01 同款纪律）。
    let host_sock = UdpSocket::bind("127.0.0.1:0").expect("host bind");
    let port = host_sock.local_addr().expect("local_addr").port();
    let responder = HandshakeResponder::with_pin(PIN).expect("responder");
    let host_arc = Arc::new(host_sock);
    let (tx, rx) = channel();
    let hs = host_arc.clone();
    thread::spawn(move || match responder.accept(&hs) {
        Ok((ctx, peer, _name)) => {
            let _ = tx.send(HostSession {
                ctx,
                client_addr: peer,
            });
        }
        Err(e) => panic!("host accept 失败: {e}"),
    });
    // 给 accept 线程一点启动时间（与 P1a 夹具同款的 50ms 宽限）。
    thread::sleep(Duration::from_millis(50));
    (host_arc, format!("127.0.0.1:{port}"), rx)
}

/// 身份存储位专用临时目录（阶段 1b：connect 第三参）。tag + 进程 id 区分；
/// `load_or_create_at` 缺目录自动创建。测试不清理（temp 目录，OS 回收）。
pub fn temp_identity_dir(tag: &str) -> String {
    std::env::temp_dir()
        .join(format!(
            "hermitix-bindings-test-ident-{tag}-{}",
            std::process::id()
        ))
        .to_string_lossy()
        .into_owned()
}

/// 合成 JPEG 帧：纯色图经 JpegSw 软编（跨平台确定性，不依赖 MF 能力探测），
/// 返回 tag_payload 后的完整视频明文（kind 字节 + JPEG）。
pub fn jpeg_frame(w: u32, h: u32, r: u8, g: u8, b: u8) -> Vec<u8> {
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = r;
        px[1] = g;
        px[2] = b;
        px[3] = 255;
    }
    let mut enc = select_encoder(VideoEncoderChoice::JpegSw, 90, 0, 0).expect("JpegSw 编码器");
    let (kind, media) = enc.encode(&rgba, w, h).expect("JPEG 编码");
    assert_eq!(kind, MediaKind::Jpeg, "JpegSw 档位必须产 JPEG");
    tag_payload(MediaKind::Jpeg, &media)
}

/// BGRA 中心像素（内容断言：JPEG 软编对纯色区域误差极小，调用方留容差）。
pub fn center_pixel(bgra: &[u8], w: u32, h: u32) -> [u8; 4] {
    let idx = (((h / 2) * w + w / 2) * 4) as usize;
    [bgra[idx], bgra[idx + 1], bgra[idx + 2], bgra[idx + 3]]
}

// ---------------------------------------------------------------------------
// 主机输入回声（复制自 hermitix-client/tests/loopback_input.rs）。
// ---------------------------------------------------------------------------

use hermitix_core::InputEvent;
use hermitix_transport::secure::{stream_kind, SecureInputReceiver, StreamKind};

/// Host 收到的输入包记录：（线 epoch, 线 seq, 事件）。
#[derive(Debug, Clone)]
pub struct RecvInput {
    pub epoch: u32,
    pub seq: u64,
    pub event: InputEvent,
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
pub fn spawn_host_input(
    host_sock: Arc<UdpSocket>,
    host_ctx: SessionContext,
    limit: Duration,
) -> Receiver<RecvInput> {
    let (tx, rx) = channel();
    let _host_thread = thread::spawn(move || {
        let mut receiver = SecureInputReceiver::detached(host_ctx);
        let mut buf = vec![0u8; 4096];
        let started = std::time::Instant::now();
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
