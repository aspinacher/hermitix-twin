//! H.264 Annex-B 流操作（纯函数，可测）：
//! Media Foundation 输出的是 4 字节大端长度前缀（LP）NAL 序列，
//! 网络传输与 MF 解码器输入统一用 Annex-B 起始码（00 00 00 01）。
//! 另提供 SPS/PPS 抽取，供解码器在任意帧前注入参数集。

/// 4 字节大端长度前缀 → Annex-B 起始码。已是 Annex-B 则原样返回。
pub fn lp_to_annexb(data: &[u8]) -> Vec<u8> {
    if data.is_empty() { return Vec::new(); }
    // 已是 Annex-B 起始码（3/4 字节）则不转换。
    if starts_with_start_code(data) { return data.to_vec(); }

    let mut out = Vec::with_capacity(data.len() + data.len() / 4);
    let mut pos = 0usize;
    while pos + 4 <= data.len() {
        let len = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if len == 0 || pos + len > data.len() { break; }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&data[pos..pos + len]);
        pos += len;
    }
    out
}

/// 是否以 Annex-B 起始码开头。
pub fn starts_with_start_code(data: &[u8]) -> bool {
    data.len() >= 4 && data[0] == 0 && data[1] == 0
        && (data[2] == 1 || (data[2] == 0 && data[3] == 1))
}

/// NAL 类型（7=SPS, 8=PPS, 5=IDR, 1=非 IDR）。跳过起始码后解析首字节。
pub fn nal_type(nal: &[u8]) -> Option<u8> {
    let mut i = 0;
    while i + 3 <= nal.len() && nal[i] == 0 && nal[i + 1] == 0 && (nal[i + 2] == 1 || (i + 4 <= nal.len() && nal[i + 2] == 0 && nal[i + 3] == 1)) {
        i += if nal[i + 2] == 1 { 3 } else { 4 };
    }
    let b = *nal.get(i)?;
    Some(b & 0x1F)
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

/// 按起始码切分 Annex-B 流，返回每个 NAL（含起始码）的 [start, end) 区间。
pub fn split_nals(data: &[u8]) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut i = 0usize;
    let mut cur_start: Option<usize> = None;
    while i + 3 <= data.len() {
        let is_sc4 = data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 0 && data[i + 3] == 1;
        let is_sc3 = !is_sc4 && data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1;
        if is_sc4 || is_sc3 {
            if let Some(s) = cur_start.take() { ranges.push((s, i)); }
            cur_start = Some(i);
            i += if is_sc4 { 4 } else { 3 };
        } else {
            i += 1;
        }
    }
    if let Some(s) = cur_start { ranges.push((s, data.len())); }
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
            .chain(vec![0, 0, 1, 0x65, 0x99])  // IDR 帧
            .chain(vec![0, 0, 1, 0x68, 0xce])  // PPS
            .collect();
        let ps = extract_parameter_sets(&annexb);
        let ranges = split_nals(&ps);
        assert_eq!(ranges.len(), 2);
        assert_eq!(nal_type(&ps[ranges[0].0..ranges[0].1]), Some(7));
        assert_eq!(nal_type(&ps[ranges[1].0..ranges[1].1]), Some(8));
    }
}