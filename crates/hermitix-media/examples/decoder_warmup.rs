//! M3 债项实验：MS H.264 解码器启动预热（~30 帧深度缓冲）量化与缓解验证。
//!
//! 运行：cargo run -p hermitix-media --example decoder_warmup
//!
//! 测量内容（全部按**真实流式节奏**：逐帧 encode → 逐帧 decode）：
//!   1. 编码流的 NAL 成分（IDR/P/B 帧计数）——判断 B 帧重排序是否根因；
//!   2. 首个输出帧出现在第几个输入帧（预热深度 D）与墙钟首帧延迟；
//!   3. 每输入帧的产出分布（稳态是否 1:1）；
//!   4. 预喂 D-1 个虚拟 IDR 帧后，首个**真实**输入帧的产出情况（缓解验证）。
//!
//! 结论写入 docs/研发实施/性能基线.md §3 债项表。

use hermitix_core::MediaKind;
use hermitix_core::VideoDecoderChoice;
use hermitix_media::annexb::{nal_type, split_nals};
use hermitix_media::{auto_encoder, select_decoder};

/// 生成一帧动态测试图（移动亮块 + 帧号标记）。
fn make_frame(w: u32, h: u32, f: u32, rgba: &mut [u8]) {
    for row in 0..h {
        for col in 0..w {
            let i = ((row * w + col) * 4) as usize;
            let moving =
                (col as i32 - f as i32 * 12).abs() < 24 && (row as i32 - h as i32 / 2).abs() < 24;
            if moving {
                rgba[i] = 235;
                rgba[i + 1] = 64;
                rgba[i + 2] = 64;
            } else {
                rgba[i] = 16 + (f & 0x0f) as u8;
                rgba[i + 1] = 16;
                rgba[i + 2] = 48;
            }
            rgba[i + 3] = 255;
        }
    }
}

/// 统计一帧 Annex-B 的 NAL 类型（5=IDR, 1=非IDR P/B）。
fn nal_summary(annexb: &[u8]) -> (usize, usize, usize) {
    let mut idr = 0;
    let mut non_idr = 0;
    let mut other = 0;
    for (s, e) in split_nals(annexb) {
        match nal_type(&annexb[s..e]) {
            Some(5) => idr += 1,
            Some(1) => non_idr += 1,
            _ => other += 1,
        }
    }
    (idr, non_idr, other)
}

fn main() {
    let (w, h) = (320u32, 240u32); // 小分辨率：实验快，行为与大图一致（队列按帧计）。
    let total = 40u32;

    let mut enc = auto_encoder(250); // 小图低码率（u8 范围内）
    println!("编码器: {}", enc.name());
    let mut dec = select_decoder(VideoDecoderChoice::Auto, MediaKind::H264);
    println!("解码器: {}", dec.name());

    // 1) 先编码全部帧并统计 NAL。
    let mut frames: Vec<(Vec<u8>, usize, usize)> = Vec::new(); // (annexb, idr, non_idr)
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let mut idr_total = 0;
    let mut p_total = 0;
    for f in 0..total {
        make_frame(w, h, f, &mut rgba);
        let (_kind, data) = enc.encode(&rgba, w, h).expect("编码失败");
        let (idr, non_idr, _o) = nal_summary(&data);
        idr_total += idr;
        p_total += non_idr;
        frames.push((data, idr, non_idr));
    }
    println!(
        "\n1) NAL 成分：{} 帧中 IDR={} 非IDR={}（B 帧与非B 帧同为 type 1，需看产出模式判断）",
        total, idr_total, p_total
    );

    // 2) 流式逐帧喂入：测量预热深度与首帧延迟。
    println!("\n2) 流式解码（逐帧 encode→decode）：");
    let t0 = std::time::Instant::now();
    let mut first_output_at: Option<u32> = None;
    let mut outputs = 0usize;
    let mut per_input: Vec<usize> = Vec::new();
    for (f, (annexb, idr, non_idr)) in frames.iter().enumerate() {
        let produced = dec.decode(annexb).expect("decode 调用失败").is_some();
        let got = usize::from(produced);
        outputs += got;
        per_input.push(got);
        if produced && first_output_at.is_none() {
            first_output_at = Some(f as u32);
            println!(
                "   ★ 首个输出出现在输入帧 #{f}（该帧 NAL: IDR={idr} 非IDR={non_idr}），墙钟 {} ms",
                t0.elapsed().as_millis()
            );
        }
    }
    let total_elapsed = t0.elapsed().as_millis();
    println!(
        "   {} 帧输入 → {} 输出；总耗时 {} ms（含编码）；产出模式: {:?}",
        total, outputs, total_elapsed, per_input
    );

    // 3) 稳态判断：预热后的产出密度。
    if let Some(d) = first_output_at {
        let after = &per_input[d as usize..];
        let ones = after.iter().filter(|x| **x == 1).count();
        println!(
            "   预热深度 D={d}；预热后 {} 帧输入产出 {} 帧（密度 {:.0}%）",
            after.len(),
            ones,
            100.0 * ones as f64 / after.len() as f64
        );
    }

    // 4) 缓解验证：新解码器预喂 D-1 帧（复用首批帧的虚拟流），再喂真实首帧。
    println!("\n4) 缓解验证（预喂虚拟帧预热解码器）：");
    let d = first_output_at.unwrap_or(2).max(1);
    let mut dec2 = select_decoder(VideoDecoderChoice::Auto, MediaKind::H264);
    let mut warm_outputs = 0usize;
    // 预喂前 d 帧（虚拟内容：复用序列前几帧的编码数据），逐帧排空。
    for f in 0..d {
        let out = dec2
            .decode(&frames[f as usize].0)
            .expect("预热 decode 失败");
        if out.is_some() {
            warm_outputs += 1;
        }
    }
    let t1 = std::time::Instant::now();
    let warm_out = dec2.decode(&frames[0].0).expect("预热 decode 失败");
    let warm_ms = t1.elapsed().as_millis();
    println!(
        "   预喂 {d} 帧产出 {warm_outputs} 帧；再喂真实首帧 → 产出={}，{} ms",
        warm_out.is_some(),
        warm_ms
    );
    // 关键判定：真实首帧是否立即产出。
    match warm_out {
        Some((dw, dh, bgra)) => {
            println!(
                "   ★ 缓解有效：真实首帧立即产出 {dw}x{dh}（{} 字节）",
                bgra.len()
            );
        }
        None => {
            println!("   △ 首帧仍未产出（可能需要更深预热或排空策略调整）");
        }
    }

    // 5) 对比：不预热的新解码器首帧延迟（重复实验 2 的前几帧）。
    println!("\n5) 对照组（无预热的全新解码器）：");
    let mut dec3 = select_decoder(VideoDecoderChoice::Auto, MediaKind::H264);
    let t2 = std::time::Instant::now();
    let mut got = false;
    for (f, frame) in frames.iter().enumerate().take(total as usize) {
        if matches!(dec3.decode(&frame.0), Ok(Some(_))) {
            let ms = t2.elapsed().as_millis();
            println!("   首个输出出现在输入帧 #{f}，{} ms", ms);
            got = true;
            break;
        }
    }
    if !got {
        println!("   {} 帧内无任何输出", total);
    }

    println!("\n== 实验完成：结论请对照 §3/§4 记录到 docs/研发实施/性能基线.md");
}
