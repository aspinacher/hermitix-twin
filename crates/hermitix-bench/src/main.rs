//! Hermitix Twin 性能基线测量（M2-T08）。
//!
//! 跑与产品路径一致的 7 个场景，各取 N 个样本计算 P50/P95/min/max，
//! 打印控制台表格并写出 `benches/baseline.json`（回归对比基准）。
//!
//! 运行：`cargo run -p hermitix-bench`

use hermitix_audio::{convert::CaptureConverter, AudioJitterBuffer};
#[cfg(windows)]
use hermitix_capture::dxgi::DxgiCapturer;
#[cfg(windows)]
use hermitix_capture::gpu::GpuConverter;
use hermitix_capture::Capturer;
use hermitix_core::tag_payload;
use hermitix_media::auto_encoder;
#[cfg(windows)]
use hermitix_media::mf::H264Encoder;
#[cfg(windows)]
use hermitix_media::VideoEncoder;
use hermitix_session::{HandshakeInitiator, HandshakeResponder};
use hermitix_transport::secure::{
    SecureAudioReceiver, SecureAudioSender, SecureFrameReceiver, SecureFrameSender,
};
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 每场景样本数（延迟类场景）或操作次数（吞吐类场景）。
const SAMPLES: usize = 60;

/// 单样本超时保护（毫秒）：单次操作超过即计入但继续。
#[allow(dead_code)]
const SAMPLE_TIMEOUT_MS: u128 = 5_000;

/// 一个指标的统计结果。
struct Metric {
    name: &'static str,
    unit: &'static str,
    samples: Vec<f64>,
}

impl Metric {
    fn new(name: &'static str, unit: &'static str) -> Self {
        Self {
            name,
            unit,
            samples: Vec::with_capacity(SAMPLES),
        }
    }

    fn record(&mut self, ms: f64) {
        self.samples.push(ms);
    }

    fn report(&self) {
        let mut s = self.samples.clone();
        if s.is_empty() {
            println!("{:<24} {:>10} (无样本)", self.name, self.unit);
            return;
        }
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let pct = |p: f64| s[((s.len() - 1) as f64 * p) as usize];
        println!(
            "{:<24} P50 {:>8.2} {} | P95 {:>8.2} | min {:>7.2} | max {:>8.2} (n={})",
            self.name,
            pct(0.50),
            self.unit,
            pct(0.95),
            s[0],
            s[s.len() - 1],
            s.len()
        );
    }

    /// 序列化为 baseline.json 条目（空样本返回 null）。
    fn to_json(&self) -> serde_json::Value {
        let mut s = self.samples.clone();
        if s.is_empty() {
            return serde_json::json!({ "name": self.name, "unit": self.unit, "n": 0 });
        }
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let pct = |p: f64| s[((s.len() - 1) as f64 * p) as usize];
        serde_json::json!({
            "name": self.name,
            "unit": self.unit,
            "n": s.len(),
            "p50": round3(pct(0.50)),
            "p95": round3(pct(0.95)),
            "min": round3(s[0]),
            "max": round3(s[s.len() - 1]),
        })
    }
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn main() {
    println!("Hermitix Twin 性能基线（M2-T08）— {} 样本/场景", SAMPLES);
    println!("{}", "-".repeat(78));
    let mut metrics: Vec<Metric> = Vec::new();

    // 1) 屏幕捕获：1280x720 BGRA（DXGI 桌面复制路径）。
    let mut m = Metric::new("capture_720_bgra", "ms");
    match Capturer::new(80) {
        Ok(mut cap) => {
            for _ in 0..SAMPLES {
                let t = Instant::now();
                match cap.capture_rgba_scaled(1280) {
                    Ok(_) => m.record(t.elapsed().as_secs_f64() * 1000.0),
                    Err(e) => {
                        println!("capture 失败：{e}（采集场景跳过）");
                        m.samples.clear();
                        break;
                    }
                }
            }
        }
        Err(e) => println!("Capturer 初始化失败：{e}（采集场景跳过）"),
    }
    m.report();
    metrics.push(m);

    // 2) JPEG 编码：1280x720 BGRA → tag_payload 后的视频帧。
    let mut m = Metric::new("jpeg_encode_720", "ms");
    let rgba = synthetic_rgba(1280, 720);
    let mut enc = auto_encoder(80);
    println!("编码器: {}", enc.name());
    for _ in 0..SAMPLES {
        let t = Instant::now();
        match enc.encode(&rgba, 1280, 720) {
            Ok((kind, media)) if !media.is_empty() => {
                let _ = tag_payload(kind, &media);
                m.record(t.elapsed().as_secs_f64() * 1000.0);
            }
            _ => {
                println!("jpeg 编码无产出（场景跳过）");
                m.samples.clear();
                break;
            }
        }
    }
    m.report();
    metrics.push(m);

    // 3) 音频转换链：44.1kHz 双声道 → 48k 定长帧（100 帧吞吐折算每帧 ms）。
    let mut m = Metric::new("audio_convert_100f", "ms/100f");
    let mut conv = CaptureConverter::new(44_100, 2);
    let chunk = vec![0.25f32; 4410 * 2];
    for _ in 0..SAMPLES / 2 {
        let t = Instant::now();
        let mut frames = 0;
        for _ in 0..100 {
            frames += conv.push(&chunk).len();
        }
        m.record(t.elapsed().as_secs_f64() * 1000.0);
        assert!(frames > 0);
    }
    m.report();
    metrics.push(m);

    // 4) 抖动缓冲：1000 帧 push/pop（每帧 ms，吞吐类）。
    let mut m = Metric::new("jitter_1000_pushpop", "ms/1000f");
    for _ in 0..SAMPLES / 2 {
        let t = Instant::now();
        let mut jb = AudioJitterBuffer::with_limits(3, 40);
        let frame = vec![0i16; 960];
        for seq in 0..1000u64 {
            jb.push(seq, frame.clone());
            jb.pop();
        }
        m.record(t.elapsed().as_secs_f64() * 1000.0);
    }
    m.report();
    metrics.push(m);

    // 5) 视频帧加密分片 + 本地回环解密：10KB payload（2 分片）。
    let mut m = Metric::new("secure_video_10k_rtt", "ms");
    {
        // 直接从 session crate 的握手拿对称会话（无网络成本噪声）。
        let alice = hermitix_crypto_identity();
        let bob = hermitix_crypto_identity();
        let keys = hermitix_crypto::derive_session_keys(
            b"bench-salt-000000",
            &alice.diffie_hellman(bob.public_bytes()),
        )
        .unwrap();
        let mk = || hermitix_session::SessionContext {
            session_id: [0x5A; 4],
            epoch: 1,
            keys: keys.clone(),
            peer_pubkey: [0u8; 32],
            protocol_version: hermitix_core::PROTOCOL_VERSION,
            peer_caps: 0,
            cipher: hermitix_crypto::CipherKind::Aes256Gcm,
        };
        let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
        rx_sock
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let payload = vec![0xABu8; 10_240];
        let mut tx = SecureFrameSender::shared(Arc::new(tx_sock), mk());
        let mut rx = SecureFrameReceiver::detached(mk());
        let mut buf = vec![0u8; 65535];
        for _ in 0..SAMPLES {
            let t = Instant::now();
            tx.send_frame(&payload, &target).unwrap();
            // 10KB / 1400B ≈ 8 分片：循环收到解出或超时。
            let mut got = None;
            for _ in 0..15 {
                if let Ok((n, _)) = rx_sock.recv_from(&mut buf) {
                    if let Some(v) = rx.feed_packet(&buf[..n]) {
                        got = Some(v);
                        break;
                    }
                }
            }
            if got.is_none() {
                println!("secure_video 解包失败（场景跳过）");
                m.samples.clear();
                break;
            }
            m.record(t.elapsed().as_secs_f64() * 1000.0);
        }
    }
    m.report();
    metrics.push(m);

    // 6) 音频帧加密 + 本地回环解密：1920B（2 分片）。
    let mut m = Metric::new("secure_audio_1920b_rtt", "ms");
    {
        let alice = hermitix_crypto_identity();
        let bob = hermitix_crypto_identity();
        let keys = hermitix_crypto::derive_session_keys(
            b"bench-salt-audio1",
            &alice.diffie_hellman(bob.public_bytes()),
        )
        .unwrap();
        let mk = || hermitix_session::SessionContext {
            session_id: [0x5B; 4],
            epoch: 1,
            keys: keys.clone(),
            peer_pubkey: [0u8; 32],
            protocol_version: hermitix_core::PROTOCOL_VERSION,
            peer_caps: 0,
            cipher: hermitix_crypto::CipherKind::Aes256Gcm,
        };
        let tx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
        rx_sock
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let frame: Vec<u8> = (0..1920u32).map(|i| i as u8).collect();
        let mut tx = SecureAudioSender::shared(Arc::new(tx_sock), mk());
        let mut rx = SecureAudioReceiver::detached(mk());
        let mut buf = vec![0u8; 65535];
        for _ in 0..SAMPLES {
            let t = Instant::now();
            tx.send_frame(&frame, &target).unwrap();
            let mut got = None;
            for _ in 0..3 {
                if let Ok((n, _)) = rx_sock.recv_from(&mut buf) {
                    if let Some(v) = rx.feed_packet(&buf[..n]) {
                        got = Some(v);
                        break;
                    }
                }
            }
            if got.is_none() {
                println!("secure_audio 解包失败（场景跳过）");
                m.samples.clear();
                break;
            }
            m.record(t.elapsed().as_secs_f64() * 1000.0);
        }
    }
    m.report();
    metrics.push(m);

    // 7) 握手：真实 UDP socket X25519 + PIN 派生（每次新密钥对）。
    let mut m = Metric::new("handshake_udp", "ms");
    for _ in 0..8 {
        let port = {
            let s = UdpSocket::bind("127.0.0.1:0").unwrap();
            s.local_addr().unwrap().port()
        };
        let responder = HandshakeResponder::with_pin("135790").unwrap();
        let host = std::thread::spawn(move || {
            let sock = Arc::new(UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap());
            responder.accept(&sock).map(|(ctx, _, _)| ctx)
        });
        std::thread::sleep(Duration::from_millis(20));
        let t = Instant::now();
        let client = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let ctx = HandshakeInitiator::with_pin("135790")
            .unwrap()
            .handshake(&client, &format!("127.0.0.1:{port}"), "基线客户端")
            .unwrap();
        m.record(t.elapsed().as_secs_f64() * 1000.0);
        let host_ctx = host.join().unwrap().unwrap();
        assert_eq!(
            ctx.av_key(),
            host_ctx.av_key(),
            "握手腕限：两端密钥必须一致"
        );
    }
    m.report();
    metrics.push(m);

    // 8) DXGI 捕获：桌面纹理获取一帧耗时（GPU 路径；屏幕活动由 Jiggle 保证）。
    #[cfg(windows)]
    {
        let mut m = Metric::new("capture_dxgi_acquire", "ms");
        let jiggle = hermitix_capture::screen_activity::Jiggle::start_fast();
        match DxgiCapturer::new() {
            Ok(mut dx) => {
                let mut attempts = 0;
                while m.samples.len() < SAMPLES && attempts < SAMPLES * 4 {
                    attempts += 1;
                    let t = Instant::now();
                    match dx.frame_texture() {
                        Ok(Some(_)) => {
                            dx.release_frame();
                            m.record(t.elapsed().as_secs_f64() * 1000.0);
                        }
                        Ok(None) => {}
                        Err(e) => {
                            println!("DXGI 捕获失败: {e}（采集场景跳过）");
                            m.samples.clear();
                            break;
                        }
                    }
                }
            }
            Err(e) => println!("DXGI 初始化失败: {e}（采集场景跳过）"),
        }
        drop(jiggle);
        m.report();
        metrics.push(m);
    }

    // 9) GPU 全链路：DXGI → VideoProcessor（BGRA→NV12+缩放到 720p）→ MF H.264 编码。
    // M2-T03 之后产品 Host 的真实路径（原 GDI/CPU 路径见场景 1/2 作对照）。
    #[cfg(windows)]
    {
        let mut m = Metric::new("gpu_pipeline_720", "ms");
        let jiggle = hermitix_capture::screen_activity::Jiggle::start_fast();
        match DxgiCapturer::new() {
            Ok(mut dx) => match H264Encoder::new(80) {
                Ok(mut enc) => {
                    let _d3d = enc.enable_d3d(dx.d3d_device());
                    let tier = if enc.texture_ready() {
                        "Tier1 纹理直送"
                    } else {
                        "Tier2 NV12 回读"
                    };
                    let (dw, dh) = dx.size();
                    match GpuConverter::new(
                        dx.d3d_device(),
                        dx.d3d_context(),
                        dw,
                        dh,
                        1280,
                        720,
                        false,
                    ) {
                        Ok(mut conv) => {
                            let (cw, ch) = conv.size();
                            println!(
                                "GPU 管线: 桌面 {dw}x{dh} → {cw}x{ch} | 编码器 {} | {tier}",
                                enc.name()
                            );
                            let mut attempts = 0;
                            while m.samples.len() < SAMPLES && attempts < SAMPLES * 4 {
                                attempts += 1;
                                let t = Instant::now();
                                match gpu_pipeline_frame(&mut dx, &mut conv, &mut enc) {
                                    Ok(true) => m.record(t.elapsed().as_secs_f64() * 1000.0),
                                    Ok(false) => {}
                                    Err(e) => {
                                        println!("GPU 管线失败: {e}（场景跳过）");
                                        m.samples.clear();
                                        break;
                                    }
                                }
                            }
                        }
                        Err(e) => println!("VideoProcessor 创建失败: {e}（场景跳过）"),
                    }
                }
                Err(e) => println!("H.264 编码器创建失败: {e}（场景跳过）"),
            },
            Err(e) => println!("DXGI 初始化失败: {e}（场景跳过）"),
        }
        drop(jiggle);
        m.report();
        metrics.push(m);
    }

    // ---- 汇总 + 落盘 baseline.json ----
    println!("{}", "-".repeat(78));
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let json = serde_json::json!({
        "generated_at_unix": ts,
        "samples_per_case": SAMPLES,
        "metrics": metrics.iter().map(|m| m.to_json()).collect::<Vec<_>>(),
    });
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap() // crates/
        .parent()
        .unwrap() // workspace root
        .join("benches/baseline.json");
    if let Some(dir) = out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match std::fs::write(&out, serde_json::to_string_pretty(&json).unwrap()) {
        Ok(()) => println!("baseline 已写出: {}", out.display()),
        Err(e) => println!("baseline 写出失败: {e}"),
    }
}

/// 合成测试帧：动态图案（避免全零被编码器/硬件捷径优化）。
fn synthetic_rgba(w: usize, h: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let r = (x * 255 / w.max(1)) as u8;
            let g = (y * 255 / h.max(1)) as u8;
            let b = ((x + y) % 256) as u8;
            v.extend_from_slice(&[r, g, b, 255]);
        }
    }
    v
}

/// bench 内的密钥对快捷构造（避免直接依赖 IdentityKeypair 名）。
fn hermitix_crypto_identity() -> hermitix_crypto::IdentityKeypair {
    hermitix_crypto::IdentityKeypair::generate().unwrap()
}

/// GPU 全链路一帧（M2-T03 产品 Host 路径）：DXGI 取桌面纹理 → VideoProcessor
/// 缩放+色彩转换 → MF H.264 编码。返回 false = 超时无新帧（不计样本）。
#[cfg(windows)]
fn gpu_pipeline_frame(
    dx: &mut DxgiCapturer,
    conv: &mut GpuConverter,
    enc: &mut H264Encoder,
) -> hermitix_core::Result<bool> {
    let Some(tex) = dx.frame_texture()? else {
        return Ok(false);
    };
    if enc.texture_ready() {
        // Tier1：NV12 纹理直送 D3D-aware 编码器（零 CPU 像素拷贝）。
        let nv12 = conv.convert(&tex)?;
        enc.encode_texture(nv12, 1280, 720)?;
    } else {
        // Tier2：GPU 转换后回读 NV12 CPU 样本（软件编码器中间层）。
        let _ = conv.convert(&tex)?;
        let (nv12, _pitch) = conv.readback_nv12()?;
        enc.encode_nv12(&nv12, 1280, 720)?;
    }
    dx.release_frame();
    Ok(true)
}
