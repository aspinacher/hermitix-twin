//! 回环测试共享夹具（hermitix-integration/tests/loopback.rs 模式）：
//! - 真实握手对（Host responder + Client initiator，localhost UDP，port 0 绑零）；
//! - 记录型事件汇 RecordingSink（channel 按序收事件，主线程断言）；
//! - 合成帧构造：JPEG（JpegSw 软编，跨平台确定性）/ 音频（定长 i16 图案）。
//!
//! 端口纪律（已知坑）：一律 bind 127.0.0.1:0 + local_addr() 取实际端口，
//! 不用固定端口（49231 实测过绑定失败；并行测试也互不染）。
//!
//! allow(dead_code)：共享夹具被每个测试二进制各自编译，单一二进制只会用到
//! 其中一部分——未用部分是夹具形态的必然，不是死代码信号。

#![allow(dead_code)]

use hermitix_audio::{frame_to_bytes, AUDIO_FRAME_SAMPLES};
use hermitix_client::sink::MediaSink;
use hermitix_core::{tag_payload, MediaKind, VideoEncoderChoice};
use hermitix_media::select_encoder;
use hermitix_session::{HandshakeInitiator, HandshakeResponder, SessionContext};
use std::net::UdpSocket;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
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

/// 记录型事件汇：所有回调进 channel（附到达时刻，节拍断言用）。
pub struct RecordingSink {
    tx: Sender<SinkEvent>,
}

impl RecordingSink {
    /// 建（sink, 接收端）对。
    pub fn new() -> (Arc<Self>, Receiver<SinkEvent>) {
        let (tx, rx) = channel();
        (Arc::new(Self { tx }), rx)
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

impl MediaSink for RecordingSink {
    fn on_video_frame(&self, frame_id: u64, width: u32, height: u32, bgra: &[u8]) {
        let _ = self.tx.send(SinkEvent::VideoFrame {
            frame_id,
            width,
            height,
            bgra: bgra.to_vec(),
        });
    }

    fn on_video_error(&self, code: u16, message: &str) {
        let _ = self.tx.send(SinkEvent::VideoError {
            code,
            message: message.to_string(),
        });
    }

    fn on_audio_frame(&self, seq: u64, pcm: &[u8]) {
        let _ = self.tx.send(SinkEvent::AudioFrame {
            seq,
            pcm: pcm.to_vec(),
            at: std::time::Instant::now(),
        });
    }

    fn on_input_nack(&self, seq: u32, reason: &str, code: u16) {
        let _ = self.tx.send(SinkEvent::InputNack {
            seq,
            reason: reason.to_string(),
            code,
        });
    }

    fn on_session_lost(&self, code: u16, message: &str) {
        let _ = self.tx.send(SinkEvent::SessionLost {
            code,
            message: message.to_string(),
        });
    }
}

/// 真实握手回环对：Host 绑 :0 accept，Client 绑 :0 握手。
/// 返回（Host socket, Host ctx, Client socket, Client ctx, Host 地址）。
/// Host 线程在 accept 完成后即退出（后续收发由调用方驱动 host socket）。
pub fn handshake_pair() -> (
    Arc<UdpSocket>,
    SessionContext,
    Arc<UdpSocket>,
    SessionContext,
    String,
) {
    // 端口在主线程绑定并把 socket 移入宿主线程——不在「探测→释放→再绑」
    // 之间留窗口（loopback.rs it01 同款纪律）。
    let host_sock = UdpSocket::bind("127.0.0.1:0").expect("host bind");
    let port = host_sock.local_addr().expect("local_addr").port();
    let responder = HandshakeResponder::with_pin(PIN).expect("responder");
    let host_arc = Arc::new(host_sock);
    let hs = host_arc.clone();
    let host_handle = thread::spawn(move || {
        responder
            .accept(&hs)
            .map(|(ctx, _peer, _name)| ctx)
            .expect("host accept")
    });
    thread::sleep(Duration::from_millis(50));
    let client_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("client bind"));
    let ctx = HandshakeInitiator::with_pin(PIN)
        .expect("initiator")
        .handshake(&client_sock, &format!("127.0.0.1:{port}"), "回环客户端")
        .expect("握手失败");
    let host_ctx = host_handle.join().expect("host 线程 panic");
    (
        host_arc,
        host_ctx,
        client_sock,
        ctx,
        format!("127.0.0.1:{port}"),
    )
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

/// 合成大尺寸渐变 JPEG 帧（多分片重组用：载荷远超 1400B 单片上限）。
pub fn jpeg_frame_multichunk(w: u32, h: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
        px[0] = (i % 256) as u8;
        px[1] = ((i / 7) % 256) as u8;
        px[2] = ((i / 53) % 256) as u8;
        px[3] = 255;
    }
    let mut enc = select_encoder(VideoEncoderChoice::JpegSw, 95, 0, 0).expect("JpegSw 编码器");
    let (kind, media) = enc.encode(&rgba, w, h).expect("JPEG 编码");
    assert_eq!(kind, MediaKind::Jpeg, "JpegSw 档位必须产 JPEG");
    assert!(
        media.len() > hermitix_core::CHUNK_PAYLOAD_MAX,
        "测试帧必须跨多分片（实际 {} B）",
        media.len()
    );
    tag_payload(kind, &media)
}

/// 合成音频帧：与 loopback.rs mic_frame 同图案的定长 10ms PCM（1920B LE）。
/// marker 作为整体偏移叠加（每帧图案可区分，内容断言用）。
pub fn audio_frame_bytes(marker: i16) -> Vec<u8> {
    let samples: Vec<i16> = (0..AUDIO_FRAME_SAMPLES)
        .map(|i| (((i as i32 % 512) - 256) as i16).wrapping_add(marker))
        .collect();
    frame_to_bytes(&samples)
}

/// BGRA 中心像素（内容断言：JPEG 软编对纯色区域误差极小，调用方留容差）。
pub fn center_pixel(bgra: &[u8], w: u32, h: u32) -> [u8; 4] {
    let idx = (((h / 2) * w + w / 2) * 4) as usize;
    [bgra[idx], bgra[idx + 1], bgra[idx + 2], bgra[idx + 3]]
}

/// 等距采样去重值计数（e2e_closed_loop 同款：真实内容远非纯色）。
pub fn distinct_values(bgra: &[u8]) -> usize {
    let mut seen = [false; 256];
    let mut count = 0usize;
    let mut i = 0usize;
    while i < bgra.len() {
        let v = bgra[i] as usize;
        if !seen[v] {
            seen[v] = true;
            count += 1;
        }
        i += 331;
    }
    count
}
