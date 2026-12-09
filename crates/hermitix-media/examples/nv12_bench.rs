//! nv12 转换微基准（PC 债项 #55：CPU 标量 RGB↔NV12）。
//! 运行：cargo run --release -p hermitix-media --example nv12_bench
//!
//! 测量 1920x1080 BGRA→NV12（Host Tier3 编码前）与 NV12→BGRA（Client 解码后渲染前）
//! 两个方向的 P50/P95，对比优化前后。

use hermitix_media::nv12::{nv12_to_bgra, rgba_to_nv12};
use std::time::Instant;

fn main() {
    let (w, h) = (1920u32, 1080u32);
    let frames = 60u32;
    // 测试图：渐变 + 移动块（防常量折叠无意义，反正编译器不会跨迭代折叠）。
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for row in 0..h {
        for col in 0..w {
            let i = ((row * w + col) * 4) as usize;
            rgba[i] = (col & 0xff) as u8;
            rgba[i + 1] = (row & 0xff) as u8;
            rgba[i + 2] = ((col + row) & 0xff) as u8;
            rgba[i + 3] = 255;
        }
    }

    let mut enc_ms: Vec<f64> = Vec::new();
    let mut dec_ms: Vec<f64> = Vec::new();
    let mut nv12_keep = Vec::new();
    for f in 0..frames {
        // 每帧改一个像素，确保数据不同（模拟真实帧差异）。
        let p = ((f as usize * 977) % (w as usize * h as usize)) * 4;
        rgba[p] = rgba[p].wrapping_add(1);

        let t0 = Instant::now();
        let (y, uv, stride) = rgba_to_nv12(&rgba, w, h);
        enc_ms.push(t0.elapsed().as_secs_f64() * 1000.0);

        let t1 = Instant::now();
        let bgra = nv12_to_bgra(&y, &uv, w, h);
        dec_ms.push(t1.elapsed().as_secs_f64() * 1000.0);

        if f == 0 {
            nv12_keep = y.clone();
            println!(
                "预热：stride={stride}, y={}B, uv={}B, 输出 {}B",
                y.len(),
                uv.len(),
                bgra.len()
            );
        }
    }

    let pct = |v: &[f64], p: f64| -> f64 {
        let mut s = v.to_vec();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        s[((s.len() as f64 - 1.0) * p) as usize]
    };
    println!(
        "BGRA→NV12（{}x{}，{frames} 帧）：P50 {:.2}ms / P95 {:.2}ms / min {:.2}ms",
        w,
        h,
        pct(&enc_ms, 0.5),
        pct(&enc_ms, 0.95),
        enc_ms.iter().cloned().fold(f64::INFINITY, f64::min)
    );
    println!(
        "NV12→BGRA（{}x{}，{frames} 帧）：P50 {:.2}ms / P95 {:.2}ms / min {:.2}ms",
        w,
        h,
        pct(&dec_ms, 0.5),
        pct(&dec_ms, 0.95),
        dec_ms.iter().cloned().fold(f64::INFINITY, f64::min)
    );

    // 校验和：确认转换非全零（优化前后的对比基线需要固定数据）。
    let sum: u64 = nv12_keep.iter().step_by(4099).map(|&b| b as u64).sum();
    println!("Y 平面校验和（稀疏抽样）: {sum}");
}
