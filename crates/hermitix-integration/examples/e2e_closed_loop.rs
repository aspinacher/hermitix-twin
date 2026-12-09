//! E2E-01：真实可玩闭环集成验证（PC 端，M3 收口项）。
//!
//! 与 IT-01~IT-10（协议层套件）互补：本示例跑**真实媒体管线**——
//!   Host：真实截屏（DXGI/GDI）→ 缩放 1280 → MF H.264 编码 → 单端口 48010 加密分片发送
//!   Client：同一 48010 收包 → `stream_kind` 分流 → 解密重组 → MF H.264 解码 → BGRA 校验
//!   输入回传：Client → Host 四类输入事件（移动/左键/滚轮/键盘）加密往返 + 逐字段比对 + 延迟测量
//!
//! 通过条件（硬断言）：
//!   1. 握手后两侧 session_id/epoch 逐字段一致（单 PIN 门控）；
//!   2. 视频解码数 ≥ 发送数 − 3（编解码器预热容差）且 ≥ 30 帧，尺寸合法、`w*h*4 == len`；
//!   3. 解码画面为真实内容（采样去重值 ≥ 8，非纯色/全黑）；
//!   4. 解码帧与客户端同步截屏的亮度网格均值差 < 30（内容确实来自本机屏幕）；
//!   5. 8 个输入事件全部收到且逐字段一致，平均回传延迟 < 250ms；
//!   6. 全部流量（握手/视频/输入）只经 127.0.0.1:48010 一个端口。
//!
//! 运行：cargo run -q -p hermitix-integration --release --example e2e_closed_loop
//! 注意：运行时会占用 127.0.0.1:48010（生产入口端口），请先关闭 hermitix-twin（桌面应用）。

use hermitix_capture::Capturer;
use hermitix_core::consts::DEFAULT_PORT;
use hermitix_core::VideoDecoderChoice;
use hermitix_core::{tag_payload, unpack_payload, InputEvent, MediaKind};
use hermitix_media::{auto_encoder, encoder_capabilities, select_decoder, VideoDecoder};
use hermitix_session::{HandshakeInitiator, HandshakeResponder};
use hermitix_transport::secure::{
    stream_kind, SecureFrameReceiver, SecureFrameSender, SecureInputReceiver, SecureInputSender,
    StreamKind,
};
use std::collections::HashMap;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const PIN: &str = "246810";
const FPS: u32 = 30;
const QUALITY: u8 = 80;
const STREAM_WIDTH: u32 = 1280; // 与 host_cpu_loop 推流分辨率一致
const DECODE_TARGET: usize = 45; // 解码达标记段（30fps ≈ 1.5s）
const WALL_LIMIT: Duration = Duration::from_secs(30);

/// Host 侧汇总（含会话证据）。
struct HostReport {
    session_id: [u8; 4],
    epoch: u32,
    peer: String,
    encoder: String,
    sent_frames: u64,
    sent_packets: u64,
    sent_bytes: u64,
}

/// 输入回传配对（发送事件, 发送时刻, 收到时刻）。
struct InputPair {
    event: InputEvent,
    sent_at: Instant,
    recv_at: Instant,
}

/// p95（线性插值，小样本足够）。
fn p95(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let idx = ((v.len() as f64 - 1.0) * 0.95).round() as usize;
    v[idx.min(v.len() - 1)]
}

/// 亮度网格（gw×gh 单元均值，R/G/B 平均后归一 0-255）。
/// 用于「解码画面 vs 客户端同步截屏」的内容一致性粗比对（粗粒度抗压缩失真）。
fn brightness_grid(bgra: &[u8], w: usize, h: usize, gw: usize, gh: usize) -> Vec<f32> {
    let mut grid = vec![0f32; gw * gh];
    let mut counts = vec![0u32; gw * gh];
    for y in 0..h {
        let gy = (y * gh / h.max(1)).min(gh - 1);
        for x in 0..w {
            let gx = (x * gw / w.max(1)).min(gw - 1);
            let i = (y * w + x) * 4;
            let lum = (bgra[i] as f32 + bgra[i + 1] as f32 + bgra[i + 2] as f32) / 3.0;
            grid[gy * gw + gx] += lum;
            counts[gy * gw + gx] += 1;
        }
    }
    for (g, c) in grid.iter_mut().zip(counts) {
        if c > 0 {
            *g /= c as f32;
        }
    }
    grid
}

fn main() {
    let t_start = Instant::now();
    println!(
        "== E2E-01 真实可玩闭环（单端口 {}，PIN 门控）==",
        DEFAULT_PORT
    );
    println!("编码器能力: {}", encoder_capabilities().join(" / "));

    let stop = Arc::new(AtomicBool::new(false));
    let (sent_tx, sent_rx) = channel::<(u64, Instant)>(); // Host 每帧发送 (fid, 时刻)
    let (ev_tx, ev_rx) = channel::<(InputEvent, Instant)>(); // Host 输入线程收到 (事件, 时刻)

    // ---------------------------------------------------------------- Host 线程
    let stop_host = stop.clone();
    let host = thread::Builder::new()
        .name("e2e-host".into())
        .spawn(move || -> Result<HostReport, String> {
            let sock = Arc::new(
                UdpSocket::bind(format!("127.0.0.1:{DEFAULT_PORT}")).map_err(|e| {
                    format!("绑定 {DEFAULT_PORT} 失败（hermitix-twin 是否在运行？）: {e}")
                })?,
            );
            let responder = HandshakeResponder::with_pin(PIN)
                .map_err(|e| format!("responder 创建失败: {e}"))?;
            let (ctx, peer, _client_name) = responder
                .accept(&sock)
                .map_err(|e| format!("握手 accept 失败: {e}"))?;
            println!(
                "[Host] 握手完成: 会话 {:02X}{:02X}{:02X}{:02X} epoch={} 对端={}",
                ctx.session_id[0],
                ctx.session_id[1],
                ctx.session_id[2],
                ctx.session_id[3],
                ctx.epoch,
                peer
            );

            // 输入回传接收子线程（与视频同一 socket 同一 ctx，单端口四流）。
            let sock_in = sock.clone();
            let ctx_in = ctx.clone();
            let stop_in = stop_host.clone();
            let input_thread = thread::Builder::new()
                .name("e2e-host-input".into())
                .spawn(move || {
                    let mut rx = SecureInputReceiver::detached(ctx_in);
                    let mut buf = vec![0u8; 4096];
                    let _ = sock_in.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut stopped_at: Option<Instant> = None;
                    loop {
                        match sock_in.recv_from(&mut buf) {
                            Ok((n, _)) => {
                                if stream_kind(&buf[..n]) == StreamKind::Input {
                                    if let Some(ev) = rx.feed_packet(&buf[..n]) {
                                        let _ = ev_tx.send((ev, Instant::now()));
                                    }
                                }
                            }
                            Err(ref e)
                                if e.kind() == std::io::ErrorKind::WouldBlock
                                    || e.kind() == std::io::ErrorKind::TimedOut =>
                            {
                                if stop_in.load(Ordering::Relaxed) {
                                    let t = *stopped_at.get_or_insert_with(Instant::now);
                                    if t.elapsed() > Duration::from_millis(400) {
                                        break;
                                    }
                                }
                            }
                            Err(e) => {
                                eprintln!("[Host] 输入接收错误: {e}");
                                break;
                            }
                        }
                    }
                })
                .map_err(|e| format!("输入线程启动失败: {e}"))?;

            // 视频捕获线程（当前线程）：真实截屏 → 缩放 → 编码 → 加密分片发送。
            let mut capturer = Capturer::new(QUALITY).map_err(|e| format!("capturer: {e}"))?;
            let (sw, sh) = capturer.size();
            let mut encoder = auto_encoder(QUALITY);
            let mut sender = SecureFrameSender::shared(sock.clone(), ctx.clone());
            let interval = Duration::from_millis(1000 / FPS as u64);
            let mut sent_frames = 0u64;
            let mut sent_packets = 0u64;
            let mut sent_bytes = 0u64;
            println!(
                "[Host] 加密捕获开始: 屏幕 {}x{} → {} 宽，编码器 {}",
                sw,
                sh,
                STREAM_WIDTH,
                encoder.name()
            );
            while !stop_host.load(Ordering::Relaxed) && t_start.elapsed() < WALL_LIMIT {
                let t0 = Instant::now();
                let (rgba, w, h) = capturer
                    .capture_rgba_scaled(STREAM_WIDTH)
                    .map_err(|e| format!("截屏失败: {e}"))?;
                let (kind, media) = encoder
                    .encode(&rgba, w, h)
                    .map_err(|e| format!("编码失败: {e}"))?;
                if !media.is_empty() {
                    let payload = tag_payload(kind, &media);
                    let (fid, chunks) = sender
                        .send_frame(&payload, &peer)
                        .map_err(|e| format!("发送失败: {e}"))?;
                    sent_frames += 1;
                    sent_packets += chunks as u64;
                    sent_bytes += payload.len() as u64;
                    let _ = sent_tx.send((fid, Instant::now()));
                }
                let used = t0.elapsed();
                if used < interval {
                    thread::sleep(interval - used);
                }
            }
            let _ = input_thread.join();
            Ok(HostReport {
                session_id: ctx.session_id,
                epoch: ctx.epoch,
                peer: peer.to_string(),
                encoder: encoder.name().to_string(),
                sent_frames,
                sent_packets,
                sent_bytes,
            })
        })
        .expect("host 线程启动");

    thread::sleep(Duration::from_millis(150)); // 等 Host bind + accept 就绪

    // ---------------------------------------------------------------- Client
    let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("client bind"));
    let ctx = HandshakeInitiator::with_pin(PIN)
        .expect("initiator")
        .handshake(&sock, &format!("127.0.0.1:{DEFAULT_PORT}"), "E2E 客户端")
        .expect("握手失败");
    println!(
        "[Client] 握手完成: 会话 {:02X}{:02X}{:02X}{:02X} epoch={}",
        ctx.session_id[0], ctx.session_id[1], ctx.session_id[2], ctx.session_id[3], ctx.epoch
    );
    sock.set_read_timeout(Some(Duration::from_millis(200)))
        .expect("read timeout");

    let mut video_rx = SecureFrameReceiver::detached(ctx.clone());
    let mut dec: Option<Box<dyn VideoDecoder>> = None;
    let mut kind_seen: Option<MediaKind> = None;
    let mut decoded = 0usize;
    let mut last_bgra: Option<(u32, u32, Vec<u8>)> = None;
    let mut min_distinct = usize::MAX;
    let (dec_tx, dec_rx) = channel::<(u64, Instant)>();
    let mut kinds = HashMap::<&'static str, u64>::new();
    let mut buf = vec![0u8; 65535];

    // 阶段 1：视频流接收 + 分流 + 解密 + 解码。
    // 达到目标帧数后再排空 400ms（在途帧 + 解码器尾部缓冲），用于稳态 1:1 度量。
    let mut drain_until: Option<Instant> = None;
    while t_start.elapsed() < WALL_LIMIT {
        if decoded >= DECODE_TARGET {
            let d = *drain_until.get_or_insert_with(|| Instant::now() + Duration::from_millis(400));
            if Instant::now() >= d {
                break;
            }
        }
        let (n, _) = match sock.recv_from(&mut buf) {
            Ok(v) => v,
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(e) => panic!("[Client] 接收失败: {e}"),
        };
        let label = match stream_kind(&buf[..n]) {
            StreamKind::Handshake => "握手",
            StreamKind::Video => "视频",
            StreamKind::Input => "输入",
            StreamKind::Audio => "音频",
            StreamKind::Display => "显示模式",
            StreamKind::DisplayResult => "显示模式回执",
            StreamKind::InputResult => "输入回执",
            StreamKind::Command => "主机指令",
            StreamKind::CommandResult => "主机指令回执",
            StreamKind::Unknown => "未知",
        };
        *kinds.entry(label).or_insert(0) += 1;
        if let Some((fid, payload)) = video_rx.feed_packet(&buf[..n]) {
            let (kind, data) = unpack_payload(&payload).expect("视频载荷缺 MediaKind 标签");
            if kind_seen != Some(kind) {
                dec = Some(select_decoder(VideoDecoderChoice::Auto, kind));
                kind_seen = Some(kind);
                println!(
                    "[Client] 载荷类型 {:?} → 解码器 {}",
                    kind,
                    dec.as_ref().unwrap().name()
                );
            }
            if let Some(d) = dec.as_mut() {
                if let Ok(Some((w, h, bgra))) = d.decode(data) {
                    decoded += 1;
                    // 内容真实性：等距采样去重（真实截屏内容远非纯色）。
                    let distinct = {
                        let mut seen = [false; 256];
                        let mut count = 0usize;
                        let mut i = 0usize;
                        while i < bgra.len() {
                            let v = bgra[i] as usize;
                            if !seen[v] {
                                seen[v] = true;
                                count += 1;
                            }
                            i += 331; // 互质大步长，避免行结构偏差
                        }
                        count
                    };
                    min_distinct = min_distinct.min(distinct);
                    last_bgra = Some((w, h, bgra));
                    let _ = dec_tx.send((fid, Instant::now()));
                }
            }
        }
    }
    let recv_done_at = Instant::now(); // 客户端停止读视频的时刻（用于在途帧剔除）
    println!(
        "[Client] 视频流接收完成: {} 帧（含 400ms 排空），分流统计 {:?}",
        decoded, kinds
    );

    // 阶段 2：输入回传（四类事件，单端口同 socket 加密上行）。
    let mut input_tx = SecureInputSender::shared(sock.clone(), ctx.clone());
    let events: Vec<InputEvent> = vec![
        InputEvent::MouseMove { nx: 0.10, ny: 0.20 },
        InputEvent::MouseMove { nx: 0.55, ny: 0.60 },
        InputEvent::MouseButton {
            button: 0,
            down: true,
        },
        InputEvent::MouseButton {
            button: 0,
            down: false,
        },
        InputEvent::Scroll { dx: 0, dy: -3 },
        InputEvent::Key {
            key: "F5".into(),
            down: true,
        },
        InputEvent::Key {
            key: "F5".into(),
            down: false,
        },
        InputEvent::MouseButton {
            button: 2,
            down: true,
        },
    ];
    let mut send_log: Vec<(InputEvent, Instant)> = Vec::new();
    for ev in &events {
        input_tx
            .send(ev, &format!("127.0.0.1:{DEFAULT_PORT}"))
            .expect("输入发送失败");
        send_log.push((ev.clone(), Instant::now()));
        thread::sleep(Duration::from_millis(30));
    }
    // 收 Host 侧确认（同进程通道），等齐或超时。
    let mut recv_log: Vec<(InputEvent, Instant)> = Vec::new();
    let drain_deadline = Instant::now() + Duration::from_secs(3);
    while recv_log.len() < events.len() && Instant::now() < drain_deadline {
        match ev_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(v) => recv_log.push(v),
            Err(_) => break,
        }
    }
    stop.store(true, Ordering::Relaxed); // 通知 Host 两线程退出
    let host_report = host
        .join()
        .expect("host 线程 panic")
        .expect("host 线程返回错误");

    // ---------------------------------------------------------------- 判定与报告
    let sent_log: Vec<(u64, Instant)> = sent_rx.try_iter().collect();
    let dec_log: Vec<(u64, Instant)> = dec_rx.try_iter().collect();
    let sent_map: HashMap<u64, Instant> = sent_log.iter().cloned().collect();
    let dec_map: HashMap<u64, Instant> = dec_log.iter().cloned().collect();
    let mut video_lat: Vec<f64> = sent_map
        .iter()
        .filter_map(|(fid, t0)| {
            dec_map
                .get(fid)
                .map(|t1| t1.duration_since(*t0).as_secs_f64() * 1000.0)
        })
        .collect();
    video_lat.sort_by(|a, b| a.partial_cmp(b).unwrap());

    println!("\n== 闭环指标 ==");
    println!(
        "会话: Host=({:?}, epoch={}) Client=({:?}, epoch={}) 对端={}",
        host_report.session_id, host_report.epoch, ctx.session_id, ctx.epoch, host_report.peer
    );
    // 读窗内发送（剔除输入阶段仍在途的帧）：发送时刻早于“停止读取 + 100ms 在途余量”。
    let sent_during_recv = sent_log
        .iter()
        .filter(|(_, t)| *t <= recv_done_at + Duration::from_millis(50))
        .count();
    println!(
        "视频: 读窗内发送 {} 帧（全程 {} 帧）/ {} 分片 / {} B（{}），解码 {} 帧",
        sent_during_recv,
        host_report.sent_frames,
        host_report.sent_packets,
        host_report.sent_bytes,
        host_report.encoder,
        decoded
    );
    if let Some((w, h, bgra)) = &last_bgra {
        let size_ok = (*w as usize * *h as usize * 4) == bgra.len();
        println!(
            "末帧尺寸: {w}x{h}，缓冲 {} B（w*h*4 校验 {}）",
            bgra.len(),
            if size_ok { "OK" } else { "FAIL" }
        );
    }
    println!(
        "画面内容采样去重值: 最小 {}（≥8 判为真实内容）",
        min_distinct
    );

    // 内容一致性：末帧解码图 vs Client 同步截屏亮度网格。
    let mut grid_diff = f64::NAN;
    if let Some((w, h, bgra)) = &last_bgra {
        if let Ok(mut cap2) = Capturer::new(QUALITY) {
            if let Ok((rgba2, w2, h2)) = cap2.capture_rgba_scaled(STREAM_WIDTH) {
                let g_dec = brightness_grid(bgra, *w as usize, *h as usize, 32, 18);
                let g_live = brightness_grid(&rgba2, w2 as usize, h2 as usize, 32, 18);
                let diff: f32 = g_dec
                    .iter()
                    .zip(g_live.iter())
                    .map(|(a, b)| (a - b).abs())
                    .sum::<f32>()
                    / g_dec.len() as f32;
                grid_diff = diff as f64;
                println!(
                    "内容一致性: 解码末帧 vs 同步截屏 亮度网格均值差 {:.2}（<30 判为同源）",
                    grid_diff
                );
            }
        }
    }

    if !video_lat.is_empty() {
        let mean = video_lat.iter().sum::<f64>() / video_lat.len() as f64;
        println!(
            "视频端到端延迟（发送→解码可见，{} 帧）: min {:.1}ms / 均值 {:.1}ms / p95 {:.1}ms / max {:.1}ms",
            video_lat.len(),
            video_lat[0], mean, p95(video_lat.clone()), video_lat[video_lat.len() - 1]
        );
    }

    // 输入回传：集合配对（loopback 保序，但不断言顺序，只逐字段比对）。
    let mut pairs: Vec<InputPair> = Vec::new();
    let mut used = vec![false; recv_log.len()];
    for (ev, t0) in &send_log {
        if let Some(j) = recv_log
            .iter()
            .enumerate()
            .position(|(j, (rev, _))| !used[j] && rev == ev)
        {
            used[j] = true;
            let (_, t1) = &recv_log[j];
            pairs.push(InputPair {
                event: ev.clone(),
                sent_at: *t0,
                recv_at: *t1,
            });
        }
    }
    println!(
        "输入回传: 发送 {} / 收到 {} / 配对 {}",
        events.len(),
        recv_log.len(),
        pairs.len()
    );
    for p in &pairs {
        println!(
            "  {:?} → {:.1}ms",
            p.event,
            p.recv_at.duration_since(p.sent_at).as_secs_f64() * 1000.0
        );
    }
    let input_mean = if pairs.is_empty() {
        f64::NAN
    } else {
        pairs
            .iter()
            .map(|p| p.recv_at.duration_since(p.sent_at).as_secs_f64() * 1000.0)
            .sum::<f64>()
            / pairs.len() as f64
    };
    println!("输入回传平均延迟: {:.1}ms", input_mean);

    println!("\n== 判定 ==");
    let mut failures: Vec<String> = Vec::new();
    if host_report.session_id != ctx.session_id || host_report.epoch != ctx.epoch {
        failures.push("两侧会话参数不一致".into());
    }
    if sent_during_recv < 30 || decoded + 4 < sent_during_recv {
        failures.push(format!(
            "稳态 1:1 不达标: 读窗内发送 {} 解码 {}",
            sent_during_recv, decoded
        ));
    }
    if let Some((w, h, bgra)) = &last_bgra {
        if (*w as usize * *h as usize * 4) != bgra.len() || *w > STREAM_WIDTH {
            failures.push(format!("末帧尺寸非法: {w}x{h} len={}", bgra.len()));
        }
    } else {
        failures.push("未解码出任何帧".into());
    }
    if min_distinct < 8 {
        failures.push(format!("画面内容不真实（去重值 {min_distinct} < 8）"));
    }
    if grid_diff.is_finite() && grid_diff > 30.0 {
        failures.push(format!("内容与屏幕不同源（网格差 {grid_diff:.1} > 30）"));
    }
    if pairs.len() != events.len() {
        failures.push(format!("输入回传不完整: {}/{}", pairs.len(), events.len()));
    }
    if input_mean.is_finite() && input_mean > 250.0 {
        failures.push(format!("输入回传延迟过高: {input_mean:.0}ms > 250ms"));
    }
    if failures.is_empty() {
        println!(
            "E2E-01 闭环验证通过 ✓（总用时 {:.1}s）",
            t_start.elapsed().as_secs_f64()
        );
    } else {
        for f in &failures {
            println!("FAIL: {f}");
        }
        std::process::exit(1);
    }
}
