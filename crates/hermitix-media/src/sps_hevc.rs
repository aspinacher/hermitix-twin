//! HEVC (H.265) SPS 帧尺寸解析（宽度/高度）。
//!
//! 用途：MF HEVC 解码器与 MS H.264 解码器同款要求输入/输出媒体类型都带显式
//! 帧尺寸才肯吐帧（只有默认类型时它无限缓冲输入、ProcessOutput 恒
//! NEED_MORE_INPUT）。HEVC 的尺寸就在 SPS 里（pic_width/height_in_luma_samples
//! + 裁剪窗口），无需 PPS——这也是与 AVC（需结合 PPS/slice 头）的差别。
//!
//! 解析范围（RFC 7798 §7.3.2.1 / ITU-T H.265）：单层（max_sub_layers_minus1=0）
//! SPS 的尺寸字段 + 裁剪窗口；遇不支持的语法（profile_tier_level 扩展约束位
//! 的 profile idc 4..11、多层子层 profile/level 载荷）返回 None——调用方按
//! 「等下一帧」处理，不阻断会话（H.264 侧同策略）。

use super::annexb;

/// 从 Annex-B 数据解析第一份 HEVC SPS 的可见帧尺寸（宽, 高）。
pub fn frame_size(annexb_data: &[u8]) -> Option<(u32, u32)> {
    let sps = first_sps_payload(annexb_data)?;
    parse_sps(&sps)
}

/// 找第一个 NAL type 33（SPS）的 RBSP payload（跳过 2 字节 NAL 头，剥仿真预防字节）。
fn first_sps_payload(data: &[u8]) -> Option<Vec<u8>> {
    for (start, end) in annexb::split_nals(data) {
        let nal = &data[start..end];
        if annexb::hevc_nal_type(nal) == Some(33) {
            // hevc_nal_type 已跳过起始码；定位真实 payload 起点。
            let mut i = 0;
            while i + 3 <= nal.len()
                && nal[i] == 0
                && nal[i + 1] == 0
                && (nal[i + 2] == 1 || (i + 4 <= nal.len() && nal[i + 2] == 0 && nal[i + 3] == 1))
            {
                i += if nal[i + 2] == 1 { 3 } else { 4 };
            }
            // NAL 头 2 字节（forbidden/type/layer/temporal_id）。
            let rbsp = &nal[i + 2..];
            return Some(strip_emulation_prevention(rbsp));
        }
    }
    None
}

/// 剥离 RBSP 仿真预防字节（00 00 03 xx → 00 00 xx），还原裸语法元素流。
fn strip_emulation_prevention(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0usize;
    for &b in data {
        if zeros >= 2 && b == 0x03 {
            // 仿真预防字节：丢弃，且清零计数（避免 00 00 03 03 连续误剥）。
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

/// 位读取器（HEVC SPS，RBSP）。
struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    /// 读 n 位无符号数；越界返回 None（调用方视为解析失败）。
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

    /// 读 ue(v)（0 阶 Exp-Golomb）：前导零个数 + 1 位终止位 + 同长信息位。
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0usize;
        loop {
            if zeros > 31 {
                return None;
            }
            let bit = self.u(1)?;
            if bit == 1 {
                break;
            }
            zeros += 1;
        }
        if zeros == 0 {
            return Some(0);
        }
        let suffix = self.u(zeros)?;
        Some((1u32 << zeros) - 1 + suffix)
    }

    /// 跳过 n 位。
    fn skip(&mut self, n: usize) -> Option<()> {
        for _ in 0..n {
            self.u(1)?;
        }
        Some(())
    }
}

/// 按裁剪窗口 + 色度格式推出可见尺寸所需的子采样倍率（SubWidthC, SubHeightC）。
fn chroma_subsampling(chroma_format_idc: u32) -> Option<(u32, u32)> {
    match chroma_format_idc {
        0 => Some((1, 1)), // 单色
        1 => Some((2, 2)), // 4:2:0
        2 => Some((2, 1)), // 4:2:2
        3 => Some((1, 1)), // 4:4:4
        _ => None,
    }
}

/// 解析 SPS RBSP（已剥仿真预防字节）→ 可见帧尺寸。
fn parse_sps(rbsp: &[u8]) -> Option<(u32, u32)> {
    let mut r = BitReader::new(rbsp);
    r.skip(4)?; // sps_video_parameter_set_id
    let max_sub_layers_minus1 = r.u(3)?;
    r.skip(1)?; // sps_temporal_id_nesting_flag
    skip_profile_tier_level(&mut r, max_sub_layers_minus1)?;
    r.ue()?; // sps_seq_parameter_set_id
    let chroma_format_idc = r.ue()?;
    if chroma_format_idc == 3 {
        r.skip(1)?; // separate_colour_plane_flag
    }
    let width = r.ue()?;
    let height = r.ue()?;
    if width == 0 || height == 0 {
        return None;
    }
    let conformance_window = r.u(1)?;
    let (left, right, top, bottom) = if conformance_window != 0 {
        (r.ue()?, r.ue()?, r.ue()?, r.ue()?)
    } else {
        (0, 0, 0, 0)
    };
    let (sub_w, sub_h) = chroma_subsampling(chroma_format_idc)?;
    let vis_w = width.checked_sub(
        left.saturating_mul(sub_w)
            .saturating_add(right.saturating_mul(sub_w)),
    )?;
    let vis_h = height.checked_sub(
        top.saturating_mul(sub_h)
            .saturating_add(bottom.saturating_mul(sub_h)),
    )?;
    if vis_w == 0 || vis_h == 0 {
        return None;
    }
    Some((vis_w, vis_h))
}

/// 跳过 profile_tier_level(1, max_sub_layers_minus1)（H.265 §7.3.3）。
/// 通用层固定 96 位约束结构；profile idc 4..11 的扩展约束块与多层子层
/// profile/level 载荷不在解析范围（返回 None）。
fn skip_profile_tier_level(r: &mut BitReader, max_sub_layers_minus1: u32) -> Option<()> {
    r.skip(2)?; // general_profile_space
    r.skip(1)?; // general_tier_flag
    let profile_idc = r.u(5)?;
    // profile idc 4..11（格式/屏幕内容范围扩展）的约束标志位布局不同，本解析器不支持。
    if (4..=11).contains(&profile_idc) {
        return None;
    }
    r.skip(32)?; // general_profile_compatibility_flag[32]
    r.skip(4)?; // progressive/interlaced/non_packed/frame_only
    r.skip(44)?; // 43 保留位 + general_inbld_flag
    r.skip(8)?; // general_level_idc
    if max_sub_layers_minus1 > 0 {
        // 子层 present 标志 + 尾部保留位。
        let mut any_profile = false;
        for i in 1..=max_sub_layers_minus1 {
            let profile_present = r.u(1)?;
            let level_present = r.u(1)?;
            if profile_present != 0 {
                any_profile = true;
            }
            let _ = (i, level_present);
        }
        for _ in max_sub_layers_minus1..8 {
            r.skip(2)?; // reserved_zero_2bits
        }
        if any_profile {
            // 多层 profile 载荷需按字节对齐后逐子层解析——超出本解析器范围。
            return None;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 位写入器（测试用）：合成 HEVC SPS NAL。
    struct BitWriter {
        bytes: Vec<u8>,
        bit: usize,
    }

    impl BitWriter {
        fn new() -> Self {
            Self {
                bytes: Vec::new(),
                bit: 0,
            }
        }

        fn u(&mut self, n: usize, v: u32) {
            for i in (0..n).rev() {
                // n 超过 32 位时只可能是全零段（如 44 位保留字段）：高位按 0 写。
                let bit = if i < 32 { (v >> i) & 1 } else { 0 };
                let byte_idx = self.bit / 8;
                let bit_idx = 7 - self.bit % 8;
                if byte_idx >= self.bytes.len() {
                    self.bytes.push(0);
                }
                if bit == 1 {
                    self.bytes[byte_idx] |= 1 << bit_idx;
                }
                self.bit += 1;
            }
        }

        /// 写 ue(v)（0 阶 Exp-Golomb）。
        fn ue(&mut self, v: u32) {
            let v1 = v + 1;
            let bits = 32 - v1.leading_zeros();
            self.u((bits - 1) as usize, 0); // 前导零
            self.u(bits as usize, v1); // 终止位 + 信息位
        }

        /// 补 rbsp_trailing_bits（1 + 零填充到字节边界）。
        fn finish(mut self) -> Vec<u8> {
            self.u(1, 1);
            while !self.bit.is_multiple_of(8) {
                self.u(1, 0);
            }
            self.bytes
        }
    }

    /// 合成一个 HEVC SPS NAL（Annex-B，nal type 33，Main profile 单层）。
    fn make_sps(width: u32, height: u32, crop: Option<(u32, u32, u32, u32)>) -> Vec<u8> {
        let w = BitWriter::new();
        let mut w = w;
        w.u(4, 0); // sps_video_parameter_set_id
        w.u(3, 0); // sps_max_sub_layers_minus1 = 0（单层）
        w.u(1, 1); // sps_temporal_id_nesting_flag
                   // profile_tier_level(1, 0)：
        w.u(2, 0); // general_profile_space
        w.u(1, 0); // general_tier_flag
        w.u(5, 1); // general_profile_idc = 1（Main）
        w.u(32, 0); // compatibility flags
        w.u(4, 0); // progressive/interlaced/non_packed/frame_only
        w.u(44, 0); // 43 保留位 + inbld
        w.u(8, 120); // general_level_idc
        w.ue(0); // sps_seq_parameter_set_id
        w.ue(1); // chroma_format_idc = 1（4:2:0）
        w.ue(width);
        w.ue(height);
        match crop {
            Some((l, r, t, b)) => {
                w.u(1, 1); // conformance_window_flag
                w.ue(l);
                w.ue(r);
                w.ue(t);
                w.ue(b);
            }
            None => w.u(1, 0),
        }
        let rbsp = w.finish();
        let mut nal = vec![0, 0, 0, 1];
        nal.push(0x42); // nal header: forbidden(1)=0, type(6)=33, layer_id(6)=0
        nal.push(0x01); // temporal_id_plus1 = 1
        nal.extend_from_slice(&rbsp);
        nal
    }

    #[test]
    fn hevc_sps_frame_size_plain() {
        // 1920x1080 4:2:0 无裁剪。
        let sps = make_sps(1920, 1080, None);
        assert_eq!(frame_size(&sps), Some((1920, 1080)));
    }

    #[test]
    fn hevc_sps_frame_size_with_conformance_window() {
        // 1920x1088 编码尺寸，裁剪窗口 (0,0,0,4)：底部 4×SubHeightC(2)=8 行 → 1920x1080。
        let sps = make_sps(1920, 1088, Some((0, 0, 0, 4)));
        assert_eq!(frame_size(&sps), Some((1920, 1080)));
    }

    #[test]
    fn hevc_sps_ignores_non_sps_nals() {
        // SPS 前掺 IDR（nal type 19）与非 33 类 NAL：仍应解析出尺寸。
        let mut stream = vec![0, 0, 0, 1, 0x26, 0x01, 0xAA, 0xBB]; // IDR_W_RADL
        stream.extend_from_slice(&make_sps(3840, 2160, None));
        stream.extend_from_slice(&[0, 0, 0, 1, 0x00, 0x01, 0xCC]); // TRAIL_R
        assert_eq!(frame_size(&stream), Some((3840, 2160)));
    }

    #[test]
    fn hevc_sps_returns_none_for_unsupported_profile() {
        // profile idc 4（扩展约束块）不在解析范围 → None（调用方等下一帧）。
        let mut sps = make_sps(1920, 1080, None);
        // NAL 布局：[起始码 4B][nal 头 2B][rbsp…]。rbsp[1] = profile_tier_level 首字节：
        // bit7..6 = profile_space、bit5 = tier、bit4..0 = profile_idc。
        // 原 general_profile_idc=1 → 低 5 位改 4，其余位保持。
        sps[7] = (sps[7] & 0xE0) | 4;
        assert_eq!(frame_size(&sps), None);
    }

    #[test]
    fn hevc_sps_returns_none_without_sps() {
        assert_eq!(frame_size(&[0, 0, 0, 1, 0x26, 0x01, 0xAA]), None);
        assert_eq!(frame_size(&[]), None);
    }

    #[test]
    fn strip_emulation_prevention_bytes() {
        // 00 00 03 00 序列：03 是仿真预防字节应被剥掉。
        let data = vec![0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x03, 0x01];
        assert_eq!(
            strip_emulation_prevention(&data),
            vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x01]
        );
    }
}
