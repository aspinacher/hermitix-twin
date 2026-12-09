//! DXGI 采集内容真伪探针（开发诊断用，不入产品路径）。
//!
//! 用途：在 RDP/远程会话现场回答「DXGI Desktop Duplication 拿到的帧是不是
//! 无效纯色」——该失效形态**不报错**：AcquireNextFrame 正常返回、staging
//! 回读正常，但内容是单一颜色（现场症状：推流画面纯色背景、无任何错误日志）。
//! 同一现场用 GDI（screenshots）路径做对照：GDI 在 RDP 会话通常可拿到真实桌面。
//!
//! 用法：`cargo run -p hermitix-capture --example content_probe`
//!       桌面静止时设 `HT_PROBE_JIGGLE=1` 让光标抖动，强制 DXGI 持续产帧。

#![cfg(windows)]

use hermitix_capture::dxgi::DxgiCapturer;
use hermitix_capture::Capturer;
use std::collections::BTreeSet;
use std::time::Duration;

/// 稀疏采样统计（每 997 字节一个采样点，足够分辨纯色/有内容）。
fn stats(buf: &[u8]) -> (u8, u8, usize, f64, usize) {
    let mut min = 255u8;
    let mut max = 0u8;
    let mut sum = 0u64;
    let mut n = 0u64;
    let mut distinct = BTreeSet::new();
    let mut nonzero = 0usize;
    let mut i = 0usize;
    while i < buf.len() {
        let v = buf[i];
        min = min.min(v);
        max = max.max(v);
        sum += v as u64;
        n += 1;
        distinct.insert(v);
        if v != 0 {
            nonzero += 1;
        }
        i += 997;
    }
    let mean = if n > 0 { sum as f64 / n as f64 } else { 0.0 };
    (min, max, distinct.len(), mean, nonzero)
}

fn main() {
    println!("== DXGI 采集内容真伪探针 ==");
    println!("（当前会话类型由 hermitix-twin winsession 探测；RDP 现场直接看 DXGI/GDI 对照）");

    let jiggle = if std::env::var("HT_PROBE_JIGGLE").is_ok() {
        println!("(HT_PROBE_JIGGLE=1：光标抖动线程已启动，桌面保持活动)");
        Some(hermitix_capture::screen_activity::Jiggle::start())
    } else {
        println!("提示：桌面静止时 DXGI 可能不返回新帧；设 HT_PROBE_JIGGLE=1 可强制产帧");
        None
    };

    // ---- DXGI 路径（产品 GPU 管线的同一采集源）----
    let mut dup = match DxgiCapturer::new() {
        Ok(d) => d,
        Err(e) => {
            println!("DXGI 初始化失败: {e}");
            return;
        }
    };
    println!("DXGI 桌面尺寸: {:?}", dup.size());
    let mut got = 0;
    let mut solid = 0u32;
    let mut last = None;
    for _ in 0..60 {
        match dup.capture_bgra() {
            Ok(Some(buf)) => {
                got += 1;
                let s = stats(&buf);
                last = Some(s);
                println!(
                    "DXGI 帧 #{got}: {} 字节 | min={} max={} distinct={} mean={:.1} nonzero={}",
                    buf.len(),
                    s.0,
                    s.1,
                    s.2,
                    s.3,
                    s.4
                );
                if s.2 <= 2 {
                    solid += 1;
                }
            }
            Ok(None) => {}
            Err(e) => {
                println!("DXGI 采集错误: {e}");
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(33));
    }
    drop(jiggle);
    println!("DXGI 汇总: {got} 帧到达, 其中纯色(distinct<=2) {solid} 帧");

    // ---- GDI 路径（产品 CPU 管线的同一采集源）----
    match Capturer::new(72) {
        Ok(mut cap) => {
            for i in 0..5 {
                match cap.capture_rgba() {
                    Ok((buf, w, h)) => {
                        let s = stats(&buf);
                        println!(
                            "GDI  帧 #{}: {w}x{h}, {} 字节 | min={} max={} distinct={} mean={:.1} nonzero={}",
                            i + 1,
                            buf.len(),
                            s.0,
                            s.1,
                            s.2,
                            s.3,
                            s.4
                        );
                    }
                    Err(e) => println!("GDI 采集错误: {e}"),
                }
                std::thread::sleep(Duration::from_millis(33));
            }
        }
        Err(e) => println!("GDI 初始化失败: {e}"),
    }

    // ---- 结论 ----
    println!();
    match last {
        Some((_, _, d, _, _)) if d <= 2 => {
            println!("结论：DXGI 输出为纯色帧（distinct={d}）——GPU 管线会把无效画面推给客户端。");
            println!("      这是 RDP/远程会话 DXGI Desktop Duplication 的已知失效形态：无错误码、帧正常到达。");
            println!("      修复方向：RDP 会话自动切换 CPU(GDI) 采集（CPU 路径在 RDP 下可拿到真实桌面）。");
        }
        Some((_, _, d, _, _)) => {
            println!(
                "结论：DXGI 输出有实际内容（distinct={d}）——客户端纯色问题在编码/传输/渲染链路。"
            );
        }
        None => println!("结论：DXGI 全程无帧（桌面静止或失败）——结合 GDI 结果判断。"),
    }
}
