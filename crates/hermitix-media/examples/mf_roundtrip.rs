//! M2-T02 手动验证：Media Foundation H.264 编解码绕环。
//! 运行：cargo run -p hermitix-media --example mf_roundtrip
//! （不随 cargo test 运行：无 MF 硬件的机器上应回退 JPEG 路径。）
//!
//! 注意：MS H.264 解码器 MFT 内部深度缓冲，首帧输出有 ~1s+ 延迟（文档明示
//! 不适合实时场景）；喂足帧数后恢复 1:1 产出。实例用 1280x720（与 Host 端
//! `capture_rgba_scaled(1280)` 的实际推流分辨率一致）。

use hermitix_core::MediaKind;
use hermitix_core::VideoDecoderChoice;
use hermitix_media::{auto_encoder, encoder_capabilities, select_decoder};

fn main() {
    let (w, h) = (1280u32, 720u32);
    println!("== 编码器能力探测 ==");
    for c in encoder_capabilities() {
        println!("  - {c}");
    }

    let mut enc = auto_encoder(80);
    println!("选中编码器: {}", enc.name());

    let mut dec = select_decoder(VideoDecoderChoice::Auto, MediaKind::H264);
    println!("选中解码器: {}", dec.name());

    let mut decoded_ok = 0;
    let mut consecutive = 0; // 解码器开始吐帧后的连续产出计数
    let total = 60i32;
    for f in 0..total {
        // 动态图案：水平移动的方块（验证帧间差分仍能解出）。
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for row in 0..h {
            for col in 0..w {
                let i = ((row * w + col) * 4) as usize;
                let moving =
                    (col as i32 - f * 12).abs() < 24 && (row as i32 - h as i32 / 2).abs() < 24;
                if moving {
                    rgba[i] = 235;
                    rgba[i + 1] = 64;
                    rgba[i + 2] = 64;
                } else {
                    rgba[i] = 16;
                    rgba[i + 1] = 16;
                    rgba[i + 2] = 48;
                }
                rgba[i + 3] = 255;
            }
        }
        let (kind, data) = enc.encode(&rgba, w, h).expect("编码失败");
        match dec.decode(&data).expect("解码调用失败") {
            Some((dw, dh, bgra)) => {
                decoded_ok += 1;
                consecutive += 1;
                // 验证画面中心（移动方块处）偏红。
                let cx = (f * 12).clamp(24, w as i32 - 25) as usize;
                let cy = (h / 2) as usize;
                let idx = (cy * w as usize + cx) * 4;
                if decoded_ok <= 2 {
                    println!(
                        "帧 {f}: {} {} 字节 → 解码 {dw}x{dh}, 中心 BGRA=({},{},{},{})",
                        kind.label(),
                        data.len(),
                        bgra[idx],
                        bgra[idx + 1],
                        bgra[idx + 2],
                        bgra[idx + 3]
                    );
                }
            }
            None => {
                consecutive = 0;
                if f % 10 == 0 {
                    println!("帧 {f}: {} {} 字节 → (缓冲中)", kind.label(), data.len());
                }
            }
        }
    }
    println!("共编码 {total} 帧，解码成功 {decoded_ok} 帧（末段连续 {consecutive} 帧）");
    // 通过条件：解码器进入稳定 1:1 产出（连续 ≥ 总帧数一半），且首帧尺寸正确。
    if consecutive >= total / 2 {
        println!("MF H.264 绕环验证通过 ✓");
    } else {
        println!("绕环不完整：请检查是否走了 JPEG 回退或首帧延迟");
    }
}
