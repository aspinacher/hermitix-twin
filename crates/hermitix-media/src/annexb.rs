//! H.264 Annex-B 流操作（纯函数，可测）：
//! Media Foundation 输出的是 4 字节大端长度前缀（LP）NAL 序列，
//! 网络传输与 MF 解码器输入统一用 Annex-B 起始码（00 00 00 01）。
//! 另提供 SPS/PPS 抽取，供解码器在任意帧前注入参数集。

/// 4 字节大端长度前缀 → Annex-B 起始码。已是 Annex-B 则原样返回。
pub fn lp_to_annexb(data: &[u8]) -> Vec<u8> {
    if data.is_empty() {
        return Vec::new();
    }
    // 已是 Annex-B 起始码（3/4 字节）则不转换。
    if starts_with_start_code(data) {
        return data.to_vec();
    }

    let mut out = Vec::with_capacity(data.len() + data.len() / 4);
    let mut pos = 0usize;
    while pos + 4 <= data.len() {
        let len =
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if len == 0 || pos + len > data.len() {
            break;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&data[pos..pos + len]);
        pos += len;
    }
    out
}

/// 是否以 Annex-B 起始码开头。
pub fn starts_with_start_code(data: &[u8]) -> bool {
    data.len() >= 4
        && data[0] == 0
        && data[1] == 0
        && (data[2] == 1 || (data[2] == 0 && data[3] == 1))
}

/// NAL 类型（7=SPS, 8=PPS, 5=IDR, 1=非 IDR）。跳过起始码后解析首字节。
pub fn nal_type(nal: &[u8]) -> Option<u8> {
    let i = skip_start_code(nal)?;
    Some(nal[i] & 0x1F)
}

/// HEVC NAL 类型（掩码与 H.264 不同，不可混用）：nal 头第一字节
/// forbidden_zero(1) + nal_unit_type(6) + ...，类型取 bit1..6。
/// 常用值：32=VPS、33=SPS、34=PPS、19=IDR_W_RADL、1=TRAIL_R。
pub fn hevc_nal_type(nal: &[u8]) -> Option<u8> {
    let i = skip_start_code(nal)?;
    Some((nal[i] >> 1) & 0x3F)
}

/// 跳过 Annex-B 起始码（3/4 字节），返回 payload 首字节下标。
fn skip_start_code(nal: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i + 3 <= nal.len()
        && nal[i] == 0
        && nal[i + 1] == 0
        && (nal[i + 2] == 1 || (i + 4 <= nal.len() && nal[i + 2] == 0 && nal[i + 3] == 1))
    {
        i += if nal[i + 2] == 1 { 3 } else { 4 };
    }
    if i >= nal.len() {
        return None;
    }
    Some(i)
}

/// 抽取 SPS(7)/PPS(8) NAL（含各自起始码），按出现顺序拼接。
/// 用于给 MF 解码器喂帧前注入参数集。
pub fn extract_parameter_sets(annexb: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let nalus = split_nals(annexb);
    for (start, end) in nalus {
        let nal = &annexb[start..end];
        match nal_type(nal) {
            Some(7) | Some(8) => out.extend_from_slice(nal),
            _ => {}
        }
    }
    out
}

/// 抽取 HEVC VPS(32)/SPS(33)/PPS(34) NAL（含各自起始码），按出现顺序拼接。
/// HEVC 的 MF 解码器同样要求参数集常在；与 H.264 版按类型分流（掩码不同）。
pub fn extract_parameter_sets_hevc(annexb: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (start, end) in split_nals(annexb) {
        let nal = &annexb[start..end];
        match hevc_nal_type(nal) {
            Some(32) | Some(33) | Some(34) => out.extend_from_slice(nal),
            _ => {}
        }
    }
    out
}

/// 按起始码切分 Annex-B 流，返回每个 NAL（含起始码）的 [start, end) 区间。
pub fn split_nals(data: &[u8]) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut i = 0usize;
    let mut cur_start: Option<usize> = None;
    while i + 3 <= data.len() {
        let is_sc4 = data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 0 && data[i + 3] == 1;
        let is_sc3 = !is_sc4 && data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1;
        if is_sc4 || is_sc3 {
            if let Some(s) = cur_start.take() {
                ranges.push((s, i));
            }
            cur_start = Some(i);
            i += if is_sc4 { 4 } else { 3 };
        } else {
            i += 1;
        }
    }
    if let Some(s) = cur_start {
        ranges.push((s, data.len()));
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LP → Annex-B：4B 大端长度前缀全部转为 00 00 00 01 起始码，内容不变。
    #[test]
    fn lp_to_annexb_converts_length_prefixes() {
        let nals: Vec<Vec<u8>> = vec![
            vec![0x67, 0x42, 0x00, 0x1e],
            vec![0x68, 0xce, 0x3c, 0x80],
            vec![0x65, 0x11, 0x22, 0x33, 0x44],
        ];
        let mut lp = Vec::new();
        for n in &nals {
            lp.extend_from_slice(&(n.len() as u32).to_be_bytes());
            lp.extend_from_slice(n);
        }
        let annexb = lp_to_annexb(&lp);
        assert!(starts_with_start_code(&annexb));
        let ranges = split_nals(&annexb);
        assert_eq!(ranges.len(), 3);
        assert_eq!(nal_type(&annexb[ranges[0].0..ranges[0].1]), Some(7));
        assert_eq!(nal_type(&annexb[ranges[1].0..ranges[1].1]), Some(8));
        assert_eq!(nal_type(&annexb[ranges[2].0..ranges[2].1]), Some(5));
        // 内容逐 NAL 一致。
        for (i, n) in nals.iter().enumerate() {
            let got = &annexb[ranges[i].0..ranges[i].1];
            assert_eq!(got.len(), n.len() + 4);
            assert_eq!(&got[4..], n.as_slice());
        }
    }

    /// 已是 Annex-B 的流原样返回（不破坏）。
    #[test]
    fn lp_to_annexb_passthrough() {
        let data = vec![0, 0, 0, 1, 0x67, 0x42, 0, 0, 1, 0x65, 0x88];
        assert_eq!(lp_to_annexb(&data), data);
    }

    /// SPS/PPS 抽取：只保留类型 7/8 的 NAL。
    #[test]
    fn extracts_sps_and_pps() {
        let annexb: Vec<u8> = vec![0, 0, 0, 1, 0x67, 0x42]
            .into_iter()
            .chain(vec![0, 0, 1, 0x65, 0x99]) // IDR 帧
            .chain(vec![0, 0, 1, 0x68, 0xce]) // PPS
            .collect();
        let ps = extract_parameter_sets(&annexb);
        let ranges = split_nals(&ps);
        assert_eq!(ranges.len(), 2);
        assert_eq!(nal_type(&ps[ranges[0].0..ranges[0].1]), Some(7));
        assert_eq!(nal_type(&ps[ranges[1].0..ranges[1].1]), Some(8));
    }

    /// HEVC NAL 类型掩码：32=VPS、33=SPS、34=PPS；与 H.264 的 0x1F 掩码不可混用。
    #[test]
    fn hevc_nal_type_masks_six_bits() {
        // 0x42 >> 1 = 0x21 = 33（SPS）；若误用 0x1F 掩码会得 2。
        let sps = vec![0, 0, 0, 1, 0x42, 0x01, 0xAA];
        assert_eq!(hevc_nal_type(&sps), Some(33));
        assert_ne!(nal_type(&sps), Some(33), "H.264 掩码不得用于 HEVC NAL");
        let vps = vec![0, 0, 0, 1, 0x40, 0x01, 0xAA]; // 0x40 >> 1 = 32
        assert_eq!(hevc_nal_type(&vps), Some(32));
        let pps = vec![0, 0, 1, 0x44, 0x01, 0xAA]; // 0x44 >> 1 = 34
        assert_eq!(hevc_nal_type(&pps), Some(34));
        let idr = vec![0, 0, 0, 1, 0x26, 0x01, 0xAA]; // 0x26 >> 1 = 19
        assert_eq!(hevc_nal_type(&idr), Some(19));
    }

    /// HEVC 参数集抽取：只保留类型 32/33/34 的 NAL，IDR/TRAIL 被剔除。
    #[test]
    fn extracts_hevc_parameter_sets() {
        let stream: Vec<u8> = vec![0, 0, 0, 1, 0x40, 0x01, 0x11] // VPS
            .into_iter()
            .chain(vec![0, 0, 0, 1, 0x42, 0x01, 0x22]) // SPS
            .chain(vec![0, 0, 0, 1, 0x44, 0x01, 0x33]) // PPS
            .chain(vec![0, 0, 0, 1, 0x26, 0x01, 0x44]) // IDR_W_RADL
            .collect();
        let ps = extract_parameter_sets_hevc(&stream);
        let ranges = split_nals(&ps);
        assert_eq!(ranges.len(), 3);
        assert_eq!(hevc_nal_type(&ps[ranges[0].0..ranges[0].1]), Some(32));
        assert_eq!(hevc_nal_type(&ps[ranges[1].0..ranges[1].1]), Some(33));
        assert_eq!(hevc_nal_type(&ps[ranges[2].0..ranges[2].1]), Some(34));
    }
}
