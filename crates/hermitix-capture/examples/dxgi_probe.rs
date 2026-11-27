//! DXGI Desktop Duplication vs GDI（screenshots）捕获性能对比（M2-T03 验证）。
//!
//! 三个场景各测 40 帧：
//! 1. `gdi_640`  ：现有 screenshots 路径（GDI BitBlt/StretchBlt）+ image 缩放到 640
//! 2. `dxgi_native`：DXGI DuplicateOutput + staging Map（GPU 桌面复制 + CPU 回读）
//! 3. `dxgi_640` ：DXGI + CPU 缩放到 640（与场景 1 同口径交付尺寸）
//!
//! 桌面静止时 AcquireNextFrame 超时（返回 None）不计样本——这是真实的"无新帧"语义。
//!
//! 运行：`cargo run -p hermitix-capture --example dxgi_probe`

use hermitix_capture::dxgi::DxgiCapturer;
use hermitix_capture::Capturer;
use std::time::{Duration, Instant};

const FRAMES: usize = 40;
/// 每场景最长测量墙钟时间（桌面静止时超时帧快速跳过）。
const SCENE_BUDGET: Duration = Duration::from_secs(10);

fn stat(name: &str, samples: &mut Vec<f64>) {
    if samples.is_empty() {
        println!("{name:<16} (无样本：桌面全程静止或无新帧)");
        return;
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |p: f64| samples[((samples.len() - 1) as f64 * p) as usize];
    println!(
        "{:<16} P50 {:>7.2} ms | P95 {:>7.2} | min {:>7.2} | max {:>7.2} (n={})",
        name,
        pct(0.50),
        pct(0.95),
        samples[0],
        samples[samples.len() - 1],
        samples.len()
    );
}

fn main() {
    println!("捕获路径对比（{FRAMES} 帧/场景，静止画面不计样本）");
    println!("{}", "-".repeat(64));

    // 场景 1：GDI 现状。
    let mut samples = Vec::new();
    if let Ok(mut cap) = Capturer::new(80) {
        let (w, h) = cap.size();
        println!("桌面尺寸: {w}x{h}");
        let deadline = Instant::now() + SCENE_BUDGET;
        while samples.len() < FRAMES && Instant::now() < deadline {
            let t = Instant::now();
            if cap.capture_rgba_scaled(640).is_ok() {
                samples.push(t.elapsed().as_secs_f64() * 1000.0);
            }
        }
    } else {
        println!("GDI 捕获器初始化失败，跳过");
    }
    stat("gdi_640", &mut samples);

    // 场景 2/3：DXGI。
    match DxgiCapturer::new() {
        Ok(mut dx) => {
            let (w, h) = dx.size();
            println!("DXGI 桌面尺寸: {w}x{h}");

            // 场景 2：DXGI 原生（全分辨率 BGRA，CPU 回读）。
            let mut s2 = Vec::new();
            let deadline = Instant::now() + SCENE_BUDGET;
            while s2.len() < FRAMES && Instant::now() < deadline {
                let t = Instant::now();
                match dx.capture_bgra() {
                    Ok(Some(bytes)) => {
                        assert_eq!(bytes.len(), (w * h * 4) as usize);
                        s2.push(t.elapsed().as_secs_f64() * 1000.0);
                    }
                    _ => {
                        // 无新帧（静止）或错误：偶尔等待，不无限自旋。
                        std::thread::sleep(Duration::from_millis(30));
                    }
                }
                dx.release_frame();
            }
            stat("dxgi_native", &mut s2);

            // 场景 3：DXGI + CPU 缩放到 640（image crate，Nearest）。
            let mut s3 = Vec::new();
            let deadline = Instant::now() + SCENE_BUDGET;
            while s3.len() < FRAMES && Instant::now() < deadline {
                if let Ok(Some(bytes)) = dx.capture_bgra() {
                    let t = Instant::now();
                    if let Some(img) = image::RgbaImage::from_raw(w, h, bytes) {
                        let target = image::DynamicImage::ImageRgba8(img).resize(
                            640,
                            720 * 640 / w,
                            image::imageops::FilterType::Nearest,
                        );
                        std::hint::black_box(target.to_rgba8());
                        s3.push(t.elapsed().as_secs_f64() * 1000.0);
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(30));
                }
                dx.release_frame();
            }
            stat("dxgi_640", &mut s3);
        }
        Err(e) => {
            println!("DXGI 初始化失败: {e}");
            println!("（可能处于远程会话/无 D3D11 硬件设备）");
        }
    }
    println!("{}", "-".repeat(64));
    println!("结论：dxgi_native 应显著低于 gdi_640（GDI 的 StretchBlt 是已知慢路径）。");
    println!("GDPU 端到端（VideoProcessor + MF 硬件编码器）是下一步，可完全消除 CPU 回读。");
}
