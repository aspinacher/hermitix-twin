//! 纯色问题现场取证探针（临时）：枚举适配器 → DXGI 逐帧试采 vs GDI(Capturer)
//! 逐帧试采，报告每帧是否纯色、尺寸与首字节，用于定位「无错误码失效」的采集层。
//! 用法：cargo run -p hermitix-capture --example pure_probe

use hermitix_capture::dxgi::{enumerate_adapters, DxgiCapturer};
use hermitix_capture::gpu::GpuConverter;
use hermitix_capture::Capturer;

fn uniform(buf: &[u8]) -> bool {
    if buf.is_empty() {
        return false;
    }
    let first = buf[0];
    let mut second: Option<u8> = None;
    let mut i = 1024usize;
    while i < buf.len() {
        let v = buf[i];
        if v != first {
            match second {
                None => second = Some(v),
                Some(s) if s != v => return false,
                _ => {}
            }
        }
        i += 4096;
    }
    true
}

fn sample_mean(buf: &[u8]) -> f64 {
    if buf.is_empty() {
        return 0.0;
    }
    buf.iter().map(|b| *b as u64).sum::<u64>() as f64 / buf.len() as f64
}

fn main() {
    let adapters = enumerate_adapters();
    for a in &adapters {
        println!(
            "ADAPTER #{} {:?} vram={} out={} primary={} virtual={}",
            a.index,
            a.name,
            a.dedicated_video_memory,
            a.has_desktop_output,
            a.owns_primary_output,
            a.is_virtual_suspect
        );
    }
    for a in &adapters {
        if !a.has_desktop_output {
            continue;
        }
        match DxgiCapturer::new_with_adapter_output(a.index, 0, false) {
            Ok(mut cap) => {
                let size = cap.size();
                let mut line = Vec::new();
                for _ in 0..8 {
                    match cap.capture_bgra() {
                        Ok(Some(bgra)) => {
                            line.push(if uniform(&bgra) { "U" } else { "k" });
                            cap.release_frame();
                        }
                        _ => {
                            line.push(".");
                            cap.release_frame();
                        }
                    }
                }
                println!(
                    "DXGI #{} {:?} {}x{} frames: {}",
                    a.index,
                    a.name,
                    size.0,
                    size.1,
                    line.join("")
                );
            }
            Err(e) => println!("DXGI #{} FAILED: {e}", a.index),
        }
    }
    for monitor in 0..3u32 {
        match Capturer::new_for(72, monitor) {
            Ok(mut cap) => {
                let (w, h) = cap.size();
                let mut line = Vec::new();
                for _ in 0..8 {
                    match cap.capture_rgba() {
                        Ok((rgba, w, h)) => {
                            line.push(if uniform(&rgba) { "U" } else { "k" });
                            let _ = (w, h);
                        }
                        Err(_) => line.push("."),
                    }
                    std::thread::sleep(std::time::Duration::from_millis(120));
                }
                println!("GDI monitor #{monitor} {w}x{h} frames: {}", line.join(""));
            }
            Err(e) => println!("GDI monitor #{monitor} FAILED: {e}"),
        }
    }
    println!("monitors: {:?}", hermitix_capture::enumerate_monitors());

    // —— Tier2 复刻探针（runtime::host_gpu_loop 的预览/编码同路径）——
    // DXGI 桌面纹理 → VideoProcessor(BGRA→NV12+缩放) → readback_nv12 → nv12_to_bgra。
    // 对比：原始 BGRA（capture_bgra）与 Tier2 链输出，揭示 VP/回读层是否产出有效画面。
    match DxgiCapturer::new_with_adapter_output(0, 0, false) {
        Ok(mut cap) => {
            let (dw, dh) = cap.size();
            let tw = 1280u32;
            let th = dh * tw / dw;
            let mut conv =
                match GpuConverter::new(cap.d3d_device(), cap.d3d_context(), dw, dh, tw, th, false)
                {
                    Ok(c) => c,
                    Err(e) => {
                        println!("TIER2: GpuConverter 创建失败: {e}");
                        return;
                    }
                };
            let mut line_src = Vec::new();
            let mut line_t2 = Vec::new();
            let mut means = Vec::new();
            for _ in 0..8 {
                let src = cap.frame_texture();
                let src = match src {
                    Ok(Some(t)) => t,
                    _ => {
                        cap.release_frame();
                        line_src.push(".");
                        line_t2.push(".");
                        continue;
                    }
                };
                let nv12 = match conv.convert(&src) {
                    Ok(t) => t.clone(),
                    Err(e) => {
                        cap.release_frame();
                        line_src.push("!");
                        line_t2.push("!");
                        println!("TIER2: convert 失败: {e}");
                        continue;
                    }
                };
                let _ = nv12;
                cap.release_frame();
                // 原始 BGRA 对照（独立 Acquire）。
                let raw_uniform = match cap.capture_bgra() {
                    Ok(Some(bgra)) => {
                        let u = uniform(&bgra);
                        cap.release_frame();
                        u
                    }
                    _ => {
                        cap.release_frame();
                        true
                    }
                };
                // Tier2：NV12 回读 → BGRA。
                match conv.readback_nv12() {
                    Ok((bytes, _pitch)) => {
                        let y_len = (tw * th) as usize;
                        let bgra = hermitix_media::nv12::nv12_to_bgra(
                            &bytes[..y_len],
                            &bytes[y_len..y_len + y_len / 2],
                            tw,
                            th,
                        );
                        let u = uniform(&bgra);
                        line_src.push(if raw_uniform { "U" } else { "k" });
                        line_t2.push(if u { "U" } else { "k" });
                        means.push(sample_mean(&bgra));
                    }
                    Err(e) => {
                        line_src.push(if raw_uniform { "U" } else { "k" });
                        line_t2.push("!");
                        println!("TIER2: readback_nv12 失败: {e}");
                    }
                }
            }
            println!("TIER2 {tw}x{th} src(原始BGRA): {}", line_src.join(""));
            println!("TIER2 {tw}x{th} t2 (VP→NV12→BGRA): {}", line_t2.join(""));
            if !means.is_empty() {
                println!(
                    "TIER2 BGRA 均值: {}",
                    means
                        .iter()
                        .map(|m| format!("{m:.1}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
        }
        Err(e) => println!("TIER2: DXGI 初始化失败: {e}"),
    }
}
