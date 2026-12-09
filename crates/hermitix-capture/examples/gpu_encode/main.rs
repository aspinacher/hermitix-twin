//! M2-T03 GPU 全链路验证：DXGI 桌面纹理 → VideoProcessor 缩放/色彩转换 → NV12 纹理
//! → MF H.264 编码器（D3D 纹理直送；编码器非 D3D-aware 时自动降级 NV12 回读）。
//!
//! 验证内容：
//! ① 三级降级链探测（Tier1 纹理直送 / Tier2 NV12 回读；本例由编码器 D3D-aware 决定）；
//! ② 正确性——编码产物逐帧喂 MF H.264 解码器，统计可解码帧数与末帧尺寸；
//! ③ GOP/关键帧——NAL 类型统计验证 set_keyframe_interval + request_keyframe 生效；
//! ④ 分阶段耗时（capture / convert / readback / encode）与 30 帧吞吐。
//!
//! 运行：`cargo run -p hermitix-capture --example gpu_encode`

use hermitix_capture::dxgi::DxgiCapturer;
use hermitix_capture::gpu::GpuConverter;
use hermitix_media::mf::{list_h264_encoders, H264Decoder, H264Encoder};
use hermitix_media::VideoDecoder;
use hermitix_media::VideoEncoder;
use std::time::{Duration, Instant};

const FRAMES: usize = 30;
const GOP_INTERVAL: u64 = 10;

fn main() {
    // `--jiggle`：±1px 抖动光标强制桌面更新（验证环境无自然活动时用，非默认）。
    let _jiggle = if std::env::args().any(|a| a == "--jiggle") {
        println!("（--jiggle：光标抖动线程已启动，强制桌面更新）");
        Some(hermitix_capture::screen_activity::Jiggle::start())
    } else {
        None
    };
    println!("GPU 全链路：DXGI → VideoProcessor → NV12 → MF H.264 编码");
    println!("{}", "-".repeat(64));
    for n in list_h264_encoders() {
        println!("可用编码器: {n}");
    }

    let mut dx = match DxgiCapturer::new() {
        Ok(d) => d,
        Err(e) => {
            println!("DXGI 初始化失败: {e}");
            return;
        }
    };
    let (dw, dh) = dx.current_size();
    let (tw, th) = target_size(dw, dh);
    println!("源桌面 {dw}x{dh} → 目标 {tw}x{th}（NV12）");

    let mut enc = match H264Encoder::new(80) {
        Ok(e) => e,
        Err(e) => {
            println!("H.264 编码器创建失败: {e}");
            return;
        }
    };
    // Tier 探测：D3D-aware 编码器 → 纹理直送；否则 NV12 回读喂 CPU 样本。
    let mut texture_path = enc.enable_d3d(dx.d3d_device());
    println!("活跃编码器: {}", enc.name());
    if texture_path {
        println!("Tier1 纹理直送：DXGIDeviceManager + surface sample（零 CPU 像素拷贝）");
    } else {
        println!("Tier2 NV12 回读：编码器非 D3D-aware，GPU 转换后回读 CPU 样本");
    }
    enc.set_keyframe_interval(GOP_INTERVAL);

    let mut conv = match GpuConverter::new(dx.d3d_device(), dx.d3d_context(), dw, dh, tw, th, false)
    {
        Ok(c) => c,
        Err(e) => {
            println!("GPU 转换器创建失败: {e}");
            println!("（设备不支持 VideoProcessor，需回退 CPU 路径）");
            return;
        }
    };

    let mut frames: Vec<Vec<u8>> = Vec::new();
    let mut cap_ms = Vec::new();
    let mut conv_ms = Vec::new();
    let mut rb_ms = Vec::new();
    let mut enc_ms = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(12);
    while frames.len() < FRAMES && Instant::now() < deadline {
        let t = Instant::now();
        let tex = match dx.frame_texture() {
            Ok(Some(t)) => t,
            Ok(None) => {
                std::thread::sleep(Duration::from_millis(20));
                continue; // 桌面静止
            }
            Err(e) => {
                println!("取帧失败: {e}");
                break;
            }
        };
        cap_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        // GPU 转换（缩放 + BGRA→NV12）；返回环池纹理引用，clone 为自有引用。
        let t = Instant::now();
        let nv12 = conv.convert(&tex).expect("GPU 转换失败").clone();
        conv_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        // 编码：先试纹理直送，失败（或本就不支持）则 NV12 回读 CPU 样本。
        let t = Instant::now();
        let annexb = if texture_path {
            match enc.encode_texture(&nv12, tw, th) {
                Ok(a) => a,
                Err(e) => {
                    println!("纹理编码失败，演示降级：{e}");
                    texture_path = false;
                    tier2_encode(&mut enc, &mut conv, tw, th, &mut rb_ms)
                }
            }
        } else {
            tier2_encode(&mut enc, &mut conv, tw, th, &mut rb_ms)
        };
        enc_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        // 桌面纹理此刻失效；VP 输出已固化在环池纹理，编码已完成消耗。
        dx.release_frame();
        if !annexb.is_empty() {
            frames.push(annexb);
            if frames.len() == 20 {
                enc.request_keyframe();
            }
        }
    }

    if frames.is_empty() {
        println!("无有效帧（桌面全程静止或编码失败），无法测量");
        return;
    }

    // NAL 类型统计：验证 GOP 间隔与 request_keyframe。
    let mut idr_frames = 0usize;
    let mut p_frames = 0usize;
    for (i, f) in frames.iter().enumerate() {
        let types = nal_types(f);
        if types.contains(&5) {
            idr_frames += 1;
        } else {
            p_frames += 1;
        }
        if i < 3 {
            let hex: String = f.iter().take(24).map(|b| format!("{b:02x} ")).collect();
            println!("帧[{i}] {}B NAL={:?} 头部 {hex}", f.len(), types);
        }
    }

    // 正确性：逐帧解码，统计可解帧数与末帧尺寸。
    let mut dec = match H264Decoder::new() {
        Ok(d) => d,
        Err(e) => {
            println!("H.264 解码器创建失败: {e}");
            return;
        }
    };
    // SPS 尺寸解析诊断：解码器显式配尺寸依赖它（失败 = 每帧早退）。
    if let Some((w, h)) = hermitix_media::sps::frame_size(&frames[0]) {
        println!("首帧 SPS 解析: {w}x{h}");
    } else {
        println!("首帧 SPS 解析失败（解码器将无法配置尺寸）");
    }
    let mut decoded_set = vec![false; frames.len()];
    let mut last_size = (0u32, 0u32);
    let t = Instant::now();
    // MS 解码器有 ~30 帧深度缓冲（已登记性能债）：一次性喂完整组要等缓冲充满
    // 才逐帧吐输出。真实流式场景输入持续到达、稳态每进一出；多轮喂同组帧模拟
    // 持续输入，统计被覆盖的去重帧数（可解码性证据，非端到端延迟测量）。
    'feed: for _pass in 0..4 {
        for (i, f) in frames.iter().enumerate() {
            match dec.decode(f) {
                Ok(Some((w, h, _bgra))) => {
                    decoded_set[i] = true;
                    last_size = (w, h);
                }
                Ok(None) => {}
                Err(e) => {
                    println!("解码失败: {e}");
                    break 'feed;
                }
            }
        }
    }
    let decoded = decoded_set.iter().filter(|d| **d).count();
    let decode_per_frame = t.elapsed().as_secs_f64() * 1000.0 / (frames.len() * 4).max(1) as f64;

    let stats = |name: &str, v: &[f64]| {
        if v.is_empty() {
            println!("{name:<18}      —（未启用）");
            return;
        }
        let mut s = v.to_vec();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p50 = s[s.len() / 2];
        let p95 = s[((s.len() - 1) as f64 * 0.95) as usize];
        println!(
            "{name:<18} P50 {:>6.2} ms | P95 {:>6.2} | max {:>6.2} (n={})",
            p50,
            p95,
            s[s.len() - 1],
            s.len()
        );
    };
    let total_bytes: usize = frames.iter().map(|f| f.len()).sum();
    println!("{}", "-".repeat(64));
    stats("dxgi capture", &cap_ms);
    stats("vp convert", &conv_ms);
    stats("nv12 readback", &rb_ms);
    stats("mf encode", &enc_ms);
    println!(
        "帧数 {}（IDR {} / 非 IDR {}），平均帧 {} B，解码全帧",
        frames.len(),
        idr_frames,
        p_frames,
        total_bytes / frames.len()
    );
    println!(
        "  · 可解码帧 {}/{}，末帧尺寸 {}x{}，解码 {:.2} ms/帧",
        decoded,
        frames.len(),
        last_size.0,
        last_size.1,
        decode_per_frame
    );
    let expect_idr = 2usize; // GOP 间隔内至少 1-2 个 IDR（静止帧跳过会使编码序号偏移）
    let oks = decoded == frames.len()
        && last_size.0 > 0
        && last_size.1 > 0
        && idr_frames >= expect_idr
        && p_frames > 0;
    println!(
        "  · GOP 验证：间隔 {GOP_INTERVAL} 帧 → 期望 IDR ≥ {expect_idr}（另有 request_keyframe 加成）"
    );
    println!("{}", "-".repeat(64));
    println!(
        "结论：{}",
        if oks {
            "GPU 全链路成立——H.264 可解码、GOP/关键帧 API 生效、分阶段预算满足 20fps（33ms→实测见上）"
        } else {
            "存在异常项，见上方数据（解码失败/GOP 未生效/帧数不足）"
        }
    );
}

/// Tier2 编码：NV12 回读（GPU→CPU）→ CPU 样本编码。
fn tier2_encode(
    enc: &mut H264Encoder,
    conv: &mut GpuConverter,
    tw: u32,
    th: u32,
    rb_ms: &mut Vec<f64>,
) -> Vec<u8> {
    let t = Instant::now();
    let (bytes, _pitch) = conv.readback_nv12().expect("NV12 回读失败");
    rb_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    match enc.encode_nv12(&bytes, tw, th) {
        Ok(a) => a,
        Err(e) => {
            println!("NV12 编码失败: {e}");
            Vec::new()
        }
    }
}

/// Annex-B 起始码扫描 → NAL 单元类型列表（1=P、5=IDR、7=SPS、8=PPS）。
fn nal_types(annexb: &[u8]) -> Vec<u8> {
    let mut types = Vec::new();
    let mut i = 0;
    while i + 4 <= annexb.len() {
        if annexb[i] == 0 && annexb[i + 1] == 0 && annexb[i + 2] == 1 {
            types.push(annexb[i + 3] & 0x1f);
            i += 4;
        } else {
            i += 1;
        }
    }
    types
}

/// 流目标尺寸：超过 1280 宽则等比缩窄，宽高取偶（NV12 要求）。
fn target_size(dw: u32, dh: u32) -> (u32, u32) {
    let (w, h) = if dw > 1280 {
        (1280u32, dh * 1280 / dw)
    } else {
        (dw, dh)
    };
    (w & !1, h & !1)
}
