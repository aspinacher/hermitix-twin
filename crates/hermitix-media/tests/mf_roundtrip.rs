//! MF H.264 编码→解码回环回归测试（M2-T02/M2-T03 共用）。
//!
//! 用合成渐变帧走完整 MF 管线：H264Encoder → Annex-B → H264Decoder → BGRA.
//! 覆盖两类回归：① 编码侧 SPS/PPS 产出（Annex-B 可切 NAL、含类型 7/8/5）；
//! ② 解码侧 SPS 尺寸解析 + 媒体类型协商（MS 解码器深度缓冲的排空路径）。
//! GPU 纹理路径由 hermitix-capture 的 gpu_encode 示例单独验证。
#![cfg(windows)]

use hermitix_media::mf::{H264Decoder, H264Encoder};
use hermitix_media::{VideoDecoder, VideoEncoder};

#[test]
fn mf_h264_encode_decode_roundtrip() {
    let (w, h) = (320u32, 240u32);
    // 合成渐变帧（有信号；NV12 转换与编码都需要真实内容）。
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            rgba[i] = (x * 255 / w) as u8;
            rgba[i + 1] = (y * 255 / h) as u8;
            rgba[i + 2] = 0x80;
            rgba[i + 3] = 255;
        }
    }

    let mut enc = H264Encoder::new(80).unwrap_or_else(|e| panic!("编码器不可用: {e}"));
    enc.set_fps(30);
    enc.set_bitrate_kbps(2_000);
    let mut dec = H264Decoder::new().unwrap_or_else(|e| panic!("解码器不可用: {e}"));
    eprintln!("编码器: {}", enc.name());
    eprintln!("解码器: {}", dec.name());

    let mut saw_sps = false;
    let mut saw_idr = false;
    let mut decoded = None;
    for i in 0..10 {
        let (kind, data) = enc
            .encode(&rgba, w, h)
            .unwrap_or_else(|e| panic!("第 {i} 帧编码失败: {e}"));
        assert_eq!(kind, hermitix_core::MediaKind::H264, "MF H.264 码流标签");
        if data.is_empty() {
            eprintln!("第 {i} 帧无输出（缓冲中）");
            continue;
        }
        // NAL 结构抽查：SPS(7)/IDR(5) 应出现。
        let types = nal_types(&data);
        if types.iter().any(|t| *t == 7) {
            saw_sps = true;
        }
        if types.iter().any(|t| *t == 5) {
            saw_idr = true;
        }
        // 解码：MS 解码器有深度缓冲，多轮喂帧触发吐帧。
        for attempt in 0..4 {
            match dec.decode(&data) {
                Ok(Some((dw, dh, bgra))) => {
                    eprintln!(
                        "第 {i} 帧解码成功（attempt {attempt}）: {dw}x{dh}, {}B",
                        bgra.len()
                    );
                    decoded = Some((dw, dh));
                    break;
                }
                Ok(None) => {}
                Err(e) => panic!("第 {i} 帧解码失败: {e}"),
            }
        }
    }
    eprintln!("SPS={saw_sps} IDR={saw_idr} decoded={decoded:?}");
    assert!(saw_sps, "首个 IDR 帧应携带 SPS（解码器尺寸解析依赖它）");
    assert!(saw_idr, "首帧应为 IDR（帧号 0 恒关键帧）");
    let (dw, dh) = decoded.expect("10 帧合成内容应至少解出一帧");
    assert_eq!((dw, dh), (w & !1, h & !1), "解码尺寸应与输入一致");

    // 编码器按 Runtime 路径重建；同一个 H264Decoder 必须由新 SPS 触发内部恢复。
    drop(enc);
    let mut enc = H264Encoder::new(75).unwrap_or_else(|e| panic!("热更新编码器不可用: {e}"));
    enc.set_fps(15);
    enc.set_bitrate_kbps(2_000);
    let (new_w, new_h) = (640u32, 360u32);
    let mut resized_rgba = vec![0u8; (new_w * new_h * 4) as usize];
    for px in resized_rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&[0x40, 0xa0, 0xe0, 0xff]);
    }
    let mut decoded_resized = false;
    for i in 0..20 {
        let (_, data) = enc
            .encode(&resized_rgba, new_w, new_h)
            .unwrap_or_else(|e| panic!("热更新后第 {i} 帧编码失败: {e}"));
        if data.is_empty() {
            continue;
        }
        let parsed_size =
            hermitix_media::sps::frame_size(&hermitix_media::annexb::lp_to_annexb(&data));
        if let Some(size) = parsed_size {
            assert_eq!(size, (new_w, new_h), "热更新后 SPS 尺寸（第 {i} 帧）");
        }
        eprintln!(
            "热更新第 {i} 帧：{}B，编码器尺寸 {:?}，SPS {parsed_size:?}，NAL {:?}",
            data.len(),
            enc.size(),
            nal_types(&data),
        );
        match dec.decode(&data) {
            Ok(Some((dw, dh, bgra))) => {
                assert_eq!((dw, dh), (new_w, new_h), "热更新后的解码尺寸");
                assert_eq!(bgra.len(), (new_w * new_h * 4) as usize);
                decoded_resized = true;
                eprintln!("同一解码器热切换 {w}x{h} → {new_w}x{new_h} 成功（第 {i} 帧）");
                break;
            }
            Ok(None) => {}
            Err(e) => panic!("热更新后第 {i} 帧解码失败: {e}"),
        }
    }
    assert!(decoded_resized, "分辨率变化后 20 帧内应恢复解码输出");
}

/// Annex-B 起始码扫描 → NAL 单元类型列表（1=P、5=IDR、7=SPS、8=PPS、9=AUD）。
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
