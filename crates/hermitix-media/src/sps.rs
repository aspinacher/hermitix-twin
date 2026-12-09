//! H.264 SPS 帧尺寸解析（宽度/高度）。
//!
//! 用途：MF H.264 解码器要求输入/输出媒体类型都带显式帧尺寸才肯吐帧
//! （只有默认类型时它会无限缓冲输入、ProcessOutput 恒 NEED_MORE_INPUT，
//! 最终 ProcessInput 报 MF_E_NOTACCEPTING——实测 Microsoft H264 Video
//! Decoder MFT 行为）。容器（MP4）里尺寸来自 avcC，裸 Annex-B 流里只能
//! 从 SPS 解析。
//!
//! 解析范围：Baseline/High profile 的帧尺寸字段（pic_width/height_in_mbs、
//! frame_mbs_only_flag），含 High profile 扩展字段与裁剪偏移；
//! 遇不支持的语法（如 scaling matrix）返回 None。

use super::annexb;

/// 从 Annex-B 数据解析第一份 SPS 的帧尺寸（宽, 高）。
pub fn frame_size(annexb_data: &[u8]) -> Option<(u32, u32)> {
    let sps = first_sps(annexb_data)?;
    parse_sps(&sps)
}

/// 找第一个 NAL type 7（SPS）的 payload。
fn first_sps(data: &[u8]) -> Option<Vec<u8>> {
    for (start, end) in annexb::split_nals(data) {
        let nal = &data[start..end];
        if annexb::nal_type(nal) == Some(7) {
            // nal_type 已跳过起始码；定位真实 payload 起点。
            let mut i = 0;
            while i + 3 <= nal.len()
                && nal[i] == 0
                && nal[i + 1] == 0
                && (nal[i + 2] == 1 || (i + 4 <= nal.len() && nal[i + 2] == 0 && nal[i + 3] == 1))
            {
                i += if nal[i + 2] == 1 { 3 } else { 4 };
            }
            return Some(nal[i..].to_vec());
        }
    }
    None
}

/// 位读取器（RBSP，读取前需完成仿真预防字节剥离）。
struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    /// 读 n 位无符号数。
    fn u(&mut self, n: usize) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            if self.bit_pos / 8 >= self.data.len() {
                return None;
            }
            let byte = self.data[self.bit_pos / 8];
            let bit = (byte >> (7 - self.bit_pos % 8)) & 1;
            v = (v << 1) | bit as u32;
            self.bit_pos += 1;
        }
        Some(v)
    }

    /// 读无指数哥伦布编码（ue(v)）。
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0usize;
        loop {
            if self.bit_pos / 8 >= self.data.len() {
                return None;
            }
            let byte = self.data[self.bit_pos / 8];
            let bit = (byte >> (7 - self.bit_pos % 8)) & 1;
            self.bit_pos += 1;
            if bit == 1 {
                break;
            }
            zeros += 1;
            if zeros > 32 {
                return None;
            }
        }
        if zeros == 0 {
            return Some(0);
        }
        let rest = self.u(zeros)?;
        Some((1u32 << zeros) - 1 + rest)
    }

    /// 读有符号指数哥伦布编码（se(v)）。
    fn se(&mut self) -> Option<i32> {
        let code = self.ue()?;
        Some(if code % 2 == 0 {
            -((code / 2) as i32)
        } else {
            code.div_ceil(2) as i32
        })
    }
}

/// 剥离仿真预防字节（0x000003 → 0x0000）。
fn unescape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if i + 2 < data.len() && data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 3 {
            out.push(0);
            out.push(0);
            i += 3;
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    out
}

/// 解析 SPS RBSP（NAL 头之后的 payload）→ (width, height)。
fn parse_sps(nal: &[u8]) -> Option<(u32, u32)> {
    if nal.len() < 2 {
        return None;
    }
    let rbsp = unescape(&nal[1..]); // 跳过 1 字节 NAL 头
    let mut r = BitReader::new(&rbsp);

    let profile_idc = r.u(8)?;
    let _constraints = r.u(8)?;
    let _level_idc = r.u(8)?;
    let _sps_id = r.ue()?;

    // High profile 系列还有一串扩展字段；Baseline 直接跳过。
    let mut chroma_format_idc = 1u32; // 默认 4:2:0
    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma_format_idc = r.ue()?;
        if chroma_format_idc == 3 {
            let _sep = r.u(1)?;
        }
        let _bit_depth_luma = r.ue()?;
        let _bit_depth_chroma = r.ue()?;
        let _qpprime = r.u(1)?;
        let scaling_matrix_present = r.u(1)?;
        if scaling_matrix_present == 1 {
            // scaling list 语法复杂，暂不支持（我们的编码器不走此路径）。
            return None;
        }
    }
    let _log2_max_frame_num = r.ue()?;
    let poc_type = r.ue()?;
    match poc_type {
        0 => {
            let _ = r.ue()?;
        }
        1 => {
            let _ = r.u(1)?;
            let _ = r.se()?;
            let _ = r.se()?;
            let n = r.ue()?;
            for _ in 0..n {
                let _ = r.se()?;
            }
        }
        _ => {}
    }
    let _max_num_ref = r.ue()?;
    let _gaps = r.u(1)?;

    let width_mbs = r.ue()? + 1;
    let height_map_units = r.ue()? + 1;
    let frame_mbs_only = r.u(1)?;
    if frame_mbs_only == 0 {
        let _mbaft = r.u(1)?;
    }
    let _direct_8x8 = r.u(1)?;

    let frame_cropping = r.u(1)?;
    let (crop_l, crop_r, crop_t, crop_b) = if frame_cropping == 1 {
        (r.ue()?, r.ue()?, r.ue()?, r.ue()?)
    } else {
        (0, 0, 0, 0)
    };

    // 宽度：MB 网格 × 16，减左右裁剪（4:2:0 水平裁剪单位为 2 像素）。
    let sub_width_c = if chroma_format_idc == 0 { 1 } else { 2 };
    let width = (width_mbs * 16).saturating_sub((crop_l + crop_r) * sub_width_c);
    // 高度：frame_mbs_only=1 时按帧 MB×16；为 0 时按 map unit×2×16（MBAFF）。
    let height_units = (2 - frame_mbs_only) * height_map_units;
    let sub_height_c = if chroma_format_idc == 0 { 1 } else { 2 };
    let height =
        (height_units * 16).saturating_sub((crop_t + crop_b) * sub_height_c * (2 - frame_mbs_only));

    Some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真实样本：Windows H264 Encoder MFT 输出的 320x240 Baseline 首帧
    /// （含 AUD + SPS + PPS；SPS 内含 00 00 03 仿真预防字节）。
    const FRAME_320X240: &[u8] = &[
        0x00, 0x00, 0x00, 0x01, 0x09, 0x10, 0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x28, 0x95,
        0xa0, 0x50, 0x7e, 0x84, 0x00, 0x00, 0x03, 0x00, 0x04, 0x00, 0x00, 0x03, 0x00, 0xa0, 0x36,
        0x82, 0x21, 0x1a, 0x80, 0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x38, 0x80,
    ];

    /// 真实样本：1280x720（同编码器，SPS NAL 从 0xa0 后开始分叉）。
    const FRAME_1280X720: &[u8] = &[
        0x00, 0x00, 0x00, 0x01, 0x09, 0x10, 0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x28, 0x95,
        0xa0, 0x14, 0x01, 0x6e, 0x84, 0x00, 0x00, 0x03, 0x00, 0x04, 0x00, 0x00, 0x03, 0x00, 0xa0,
        0x36, 0x82, 0x21, 0x1a, 0x80, 0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80,
    ];

    /// 真实样本：640x480。
    const FRAME_640X480: &[u8] = &[
        0x00, 0x00, 0x00, 0x01, 0x09, 0x10, 0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x28, 0x95,
        0xa0, 0x28, 0x0f, 0x68, 0x40, 0x00, 0x00, 0x03, 0x00, 0x40, 0x00, 0x00, 0x0a, 0x03, 0x68,
        0x22, 0x11, 0xa8, 0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x38, 0x80,
    ];

    #[test]
    fn parses_real_sps_320x240() {
        assert_eq!(frame_size(FRAME_320X240), Some((320, 240)));
    }

    #[test]
    fn parses_real_sps_1280x720() {
        assert_eq!(frame_size(FRAME_1280X720), Some((1280, 720)));
    }

    #[test]
    fn parses_real_sps_640x480() {
        assert_eq!(frame_size(FRAME_640X480), Some((640, 480)));
    }

    #[test]
    fn returns_none_without_sps() {
        let data: Vec<u8> = vec![0, 0, 0, 1, 0x65, 0x88, 0x84]; // 仅 IDR slice
        assert_eq!(frame_size(&data), None);
    }

    #[test]
    fn handles_emulation_prevention_bytes() {
        // 带仿真预防字节的流（三个样本均含）；验证剥离逻辑不破坏解析。
        let sps_only: Vec<u8> = FRAME_320X240[6..36].to_vec();
        let stream: Vec<u8> = [&[0u8, 0, 0, 1][..], &sps_only[..]].concat();
        assert_eq!(frame_size(&stream), Some((320, 240)));
    }
}
