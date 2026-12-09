//! P010（HEVC Main10，BT.2020 有限范围 PQ）→ BGRA8：HDR 10bit 流的 SDR 呈现链。
//!
//! 管线（每像素）：
//! 1. 解包 10bit 采样（16bit 容器右移 6 位），有限范围归一化；
//! 2. YCbCr(BT.2020, limited) → RGB(BT.2020, PQ  gamma)；
//! 3. ST.2084 PQ EOTF → 线性光（归一化：1.0 = 10000 尼特）；
//! 4. Reinhard 色调映射（白点归一 203 尼特——BT.2408 HDR→SDR 参考白）；
//! 5. BT.2020 → BT.709 色域矩阵（线性光域）；
//! 6. sRGB OETF → BGRA8（`gdk::MemoryFormat::B8g8r8a8`）。
//!
//! 布局：Y 平面 h 行、行距 `y_stride` 字节（每行 w 个 u16 LE 采样）；
//! UV 平面 h/2 行、行距 `uv_stride` 字节（每行 ceil(w/2) 对 u16，U 前 V 后）。
//! MF 样本两平面通常同行字节步距（由 MF_MT_DEFAULT_STRIDE 给出，对齐到 64/128）；
//! 紧凑排布（stride = w*2）由软解 MFT 直接产出。
//!
//! 实现说明（PC 债项登记）：本模块为标量 f32 管线（与 `nv12` 的标量参考同级）。
//! 10bit + 浮点管线的 SSE/AVX 化留待性能债批次处理；当前 1080p60 量级
//! 每帧约 2M 像素的纯函数开销在实时链路上需实测后决定是否启用。

/// 10bit 有限范围 Y 的下限与跨度（16..235 的 10bit 等效：×4）。
const Y_LOW: f32 = 64.0;
const Y_SPAN: f32 = 876.0;
/// 10bit 有限范围色度的下限与跨度（16..240 的 10bit 等效：×4）。
const C_LOW: f32 = 64.0;
const C_SPAN: f32 = 896.0;

/// ST.2084 PQ EOTF 常数（m1/m2/c1/c2/c3）。
const PQ_M1: f32 = 2610.0 / 16384.0;
const PQ_M2: f32 = 2523.0 / 4096.0 * 128.0;
const PQ_C1: f32 = 3424.0 / 4096.0;
const PQ_C2: f32 = 2413.0 / 4096.0 * 32.0;
const PQ_C3: f32 = 2392.0 / 4096.0 * 32.0;

/// SDR 参考白（尼特）：BT.2408 HDR→SDR 转换参考白点，用作色调映射归一基准。
const SDR_WHITE_NITS: f32 = 203.0;
/// PQ 归一化基准（尼特）：PQ 的 1.0 对应 10000 尼特。
const PQ_PEAK_NITS: f32 = 10_000.0;

/// PQ 编码值（0..1）→ 线性光（0..1，1.0 = 10000 尼特）。
/// 输入 ≤0 直接 0（避开负数 powf 的未定义行为）。
pub fn pq_eotf_normalized(c: f32) -> f32 {
    if c <= 0.0 {
        return 0.0;
    }
    let e = c.powf(1.0 / PQ_M2);
    let num = (e - PQ_C1).max(0.0);
    let den = (PQ_C2 - PQ_C3 * e).max(f32::MIN_POSITIVE);
    let nits = PQ_PEAK_NITS * (num / den).powf(1.0 / PQ_M1);
    nits / PQ_PEAK_NITS
}

/// Reinhard 色调映射（白点归一）：输入线性光（1.0 = 10000 尼特）→
/// SDR 显示线性光（1.0 = 203 尼特参考白）。曲线 2v/(1+v)（v = x/W）：
/// 白点精确映射到 1.0；高光按 1/(1+v) 平滑压缩趋近 2.0（由调用方 clamp）。
pub fn tone_map_reinhard(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let v = x / (SDR_WHITE_NITS / PQ_PEAK_NITS);
    2.0 * v / (1.0 + v)
}

/// sRGB OETF（线性光 → sRGB 编码值，0..1）。
pub fn srgb_oetf(l: f32) -> f32 {
    let l = l.clamp(0.0, 1.0);
    if l <= 0.0031308 {
        12.92 * l
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

/// 从 u16 LE 读一个采样并右移 6 位取 10bit 有效位（P010 容器低 6 位为零）。
#[inline]
fn sample10(plane: &[u8], idx: usize) -> u16 {
    let raw = u16::from_le_bytes([plane[idx * 2], plane[idx * 2 + 1]]);
    raw >> 6
}

/// P010 两平面数据 → BGRA8（尺寸 w×h×4）。
/// `y`/`uv` 为整平面切片（MF 样本按 Y/UV 连续排布），步距分别为 y_stride/uv_stride。
pub fn p010_to_bgra(
    y: &[u8],
    uv: &[u8],
    w: u32,
    h: u32,
    y_stride: usize,
    uv_stride: usize,
) -> Vec<u8> {
    let w = w as usize;
    let h = h as usize;
    let mut out = vec![0u8; w * h * 4];
    let uv_cols = w.div_ceil(2);
    for row in 0..h {
        let y_row = &y[row * y_stride..row * y_stride + w * 2];
        let uv_row = &uv[(row / 2) * uv_stride..(row / 2) * uv_stride + uv_cols * 4];
        let out_row = &mut out[row * w * 4..row * w * 4 + w * 4];
        for col in 0..w {
            // 有限范围归一化：Y ∈ [0,1]，Cb/Cr ∈ [-0.5, 0.5]。
            let cy = (sample10(y_row, col) as f32 - Y_LOW) / Y_SPAN;
            let cu = (sample10(uv_row, col / 2 * 2) as f32 - C_LOW) / C_SPAN - 0.5;
            let cv = (sample10(uv_row, col / 2 * 2 + 1) as f32 - C_LOW) / C_SPAN - 0.5;
            // BT.2020 limited YUV → RGB（PQ gamma 域）。
            let r_pq = cy + 1.4746 * cv;
            let g_pq = cy - 0.1645 * cu - 0.5714 * cv;
            let b_pq = cy + 1.8814 * cu;
            // PQ EOTF → 线性光 → 色调映射 → SDR 线性光。
            let r_lin = tone_map_reinhard(pq_eotf_normalized(r_pq));
            let g_lin = tone_map_reinhard(pq_eotf_normalized(g_pq));
            let b_lin = tone_map_reinhard(pq_eotf_normalized(b_pq));
            // BT.2020 → BT.709 色域矩阵（线性光域）。
            let r709 = (1.6605 * r_lin - 0.5876 * g_lin - 0.0728 * b_lin).clamp(0.0, 1.0);
            let g709 = (-0.1246 * r_lin + 1.1329 * g_lin - 0.0083 * b_lin).clamp(0.0, 1.0);
            let b709 = (-0.0182 * r_lin - 0.1006 * g_lin + 1.1187 * b_lin).clamp(0.0, 1.0);
            // sRGB OETF → 8bit BGRA。
            let o = &mut out_row[col * 4..col * 4 + 4];
            o[0] = (srgb_oetf(b709) * 255.0).round() as u8;
            o[1] = (srgb_oetf(g709) * 255.0).round() as u8;
            o[2] = (srgb_oetf(r709) * 255.0).round() as u8;
            o[3] = 255;
        }
    }
    out
}

/// 按「整段样本数据 + 统一字节步距」切分平面并转换（mf 层样本读取入口）。
/// `stride` 为两平面共同的字节步距；0 或小于 w*2 时按紧凑排布（w*2）。
pub fn p010_data_to_bgra(data: &[u8], w: u32, h: u32, stride: usize) -> Vec<u8> {
    let w = w as usize;
    let h = h as usize;
    // 统一步距须同时容纳 Y 行（2w 字节）与 UV 行（ceil(w/2)*4 字节；奇宽时更宽）。
    let min_stride = (w * 2).max(w.div_ceil(2) * 4);
    let stride = if stride >= min_stride {
        stride
    } else {
        min_stride
    };
    let y_len = h * stride;
    let uv_len = h.div_ceil(2) * stride;
    if data.len() < y_len + uv_len {
        return Vec::new();
    }
    p010_to_bgra(
        &data[..y_len],
        &data[y_len..y_len + uv_len],
        w as u32,
        h as u32,
        stride,
        stride,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 写一个 P010 采样：10bit 值左移 6 位进 16bit 容器高位（低 6 位为零）。
    fn put10(buf: &mut [u8], at: usize, v10: u16) {
        let bytes = (v10 << 6).to_le_bytes();
        buf[at * 2..at * 2 + 2].copy_from_slice(&bytes);
    }

    /// PQ EOTF 端点与单调性（ST.2084 定义值抽检）。
    #[test]
    fn pq_eotf_endpoints_and_monotonic() {
        assert_eq!(pq_eotf_normalized(0.0), 0.0);
        assert!(
            (pq_eotf_normalized(1.0) - 1.0).abs() < 1e-4,
            "满值须映射到 10000 尼特"
        );
        // ST.2084 已知点：0.508（≈203 尼特附近数量级）应落在 0.01..0.03 区间。
        let mid = pq_eotf_normalized(0.508);
        assert!((0.005..0.05).contains(&mid), "中灰 PQ 值线性光异常: {mid}");
        // 单调不减。
        let mut prev = 0.0;
        for i in 0..=100 {
            let v = pq_eotf_normalized(i as f32 / 100.0);
            assert!(v >= prev, "PQ EOTF 非单调 @ {i}");
            prev = v;
        }
    }

    /// 色调映射：白点归一、端点、单调、高光压缩可 clamp。
    #[test]
    fn tone_map_white_normalization_and_monotonic() {
        assert_eq!(tone_map_reinhard(0.0), 0.0);
        let white = 203.0 / 10_000.0;
        assert!(
            (tone_map_reinhard(white) - 1.0).abs() < 1e-3,
            "203 尼特须映射到 SDR 白"
        );
        let mut prev = 0.0;
        for i in 0..=100 {
            let v = tone_map_reinhard(i as f32 / 100.0);
            assert!(v >= prev, "色调映射非单调 @ {i}");
            prev = v;
        }
        // 10000 尼特（4 倍参考白以上）应被压缩到 >1（调用方 clamp）。
        assert!(tone_map_reinhard(1.0) > 1.0, "高光应被压缩而非直通");
    }

    /// sRGB OETF 端点。
    #[test]
    fn srgb_oetf_endpoints() {
        assert_eq!(srgb_oetf(0.0), 0.0);
        assert!((srgb_oetf(1.0) - 1.0).abs() < 1e-6);
        // 线性 0.2 → sRGB 约 0.48（经验值 ±0.02）。
        assert!((srgb_oetf(0.2) - 0.4845).abs() < 0.02);
    }

    /// 合成紧凑排布 P010：黑（64/中性色度）→ 0，白（940/中性色度）→ 255，alpha 恒 255。
    #[test]
    fn p010_to_bgra_black_white_and_alpha() {
        let w = 2u32;
        let h = 2u32;
        let stride = (w * 2) as usize;
        let mut y = vec![0u8; stride * h as usize];
        let mut uv = vec![0u8; stride * (h as usize / 2)];
        // 黑：Y 下限 + 色度中性（10bit 512）。
        for i in 0..(w as usize * h as usize) {
            put10(&mut y, i, 64);
        }
        put10(&mut uv, 0, 512); // 色度中性（10bit）
        put10(&mut uv, 1, 512); // 色度中性
        let bgra = p010_to_bgra(&y, &uv, w, h, stride, stride);
        assert_eq!(bgra.len(), 16);
        for i in 0..4 {
            assert_eq!(bgra[i * 4], 0, "黑：B");
            assert_eq!(bgra[i * 4 + 1], 0, "黑：G");
            assert_eq!(bgra[i * 4 + 2], 0, "黑：R");
            assert_eq!(bgra[i * 4 + 3], 255, "alpha");
        }
        // 白：Y 满值 + 色度中性。
        for i in 0..(w as usize * h as usize) {
            put10(&mut y, i, 940);
        }
        let bgra = p010_to_bgra(&y, &uv, w, h, stride, stride);
        for i in 0..4 {
            assert!(bgra[i * 4] > 250, "白：B={}", bgra[i * 4]);
            assert!(bgra[i * 4 + 1] > 250, "白：G={}", bgra[i * 4 + 1]);
            assert!(bgra[i * 4 + 2] > 250, "白：R={}", bgra[i * 4 + 2]);
        }
    }

    /// 同一像素数据在紧凑与填充步距下输出必须一致（MF 软解紧凑、硬解对齐）。
    #[test]
    fn p010_to_bgra_stride_padding_equivalent() {
        let w = 3u32;
        let h = 2u32;
        // 紧凑：Y 行宽 = 2w = 6；奇宽下 UV 行宽 = ceil(w/2)*4 = 8（两平面步距可不同）。
        let y_tight = (w * 2) as usize;
        let uv_tight = (w.div_ceil(2) * 4) as usize;
        let y_pad = y_tight + 128;
        let uv_pad = uv_tight + 128;
        let mut y_t = vec![0u8; y_tight * h as usize];
        let mut uv_t = vec![0u8; uv_tight * (h as usize / 2)];
        for row in 0..h as usize {
            for c in 0..w as usize {
                put10(&mut y_t, row * w as usize + c, 500);
            }
        }
        put10(&mut uv_t, 0, 380);
        put10(&mut uv_t, 1, 700);
        let a = p010_to_bgra(&y_t, &uv_t, w, h, y_tight, uv_tight);
        // 填充：每行补零到对应步距。
        let mut y_p = vec![0u8; y_pad * h as usize];
        let mut uv_p = vec![0u8; uv_pad * (h as usize / 2)];
        for row in 0..h as usize {
            y_p[row * y_pad..row * y_pad + y_tight]
                .copy_from_slice(&y_t[row * y_tight..row * y_tight + y_tight]);
        }
        uv_p[..uv_tight].copy_from_slice(&uv_t);
        let b = p010_to_bgra(&y_p, &uv_p, w, h, y_pad, uv_pad);
        assert_eq!(a, b, "步距填充不得改变像素输出");
    }

    /// 色调方向：强红信号（Cr 高、Cb 低、Y 中上）须解出 R 显著高于 B。
    #[test]
    fn p010_to_bgra_red_tint_direction() {
        let w = 2u32;
        let h = 2u32;
        let stride = (w * 2) as usize;
        let mut y = vec![0u8; stride * h as usize];
        let mut uv = vec![0u8; stride];
        for i in 0..(w as usize * h as usize) {
            put10(&mut y, i, 700);
        }
        put10(&mut uv, 0, 64); // Cb 最低（偏红）
        put10(&mut uv, 1, 512); // Cr 中性
        let bgra = p010_to_bgra(&y, &uv, w, h, stride, stride);
        assert!(
            bgra[2] > bgra[0],
            "红信号应 R>B: R={} B={}",
            bgra[2],
            bgra[0]
        );
    }

    /// 亮度单调：色度中性时，Y 从最小到最大输出灰度须单调不减且终点近白。
    #[test]
    fn p010_to_bgra_luminance_monotonic() {
        let w = 1u32;
        let h = 1u32;
        let stride = (w * 2) as usize;
        let mut prev = 0u8;
        for &yv in &[64u16, 200, 400, 600, 800, 940] {
            let mut y = vec![0u8; stride];
            put10(&mut y, 0, yv);
            let mut uv = vec![0u8; 2 * 2];
            put10(&mut uv, 0, 512); // 色度中性（10bit）
            put10(&mut uv, 1, 512); // 色度中性
            let bgra = p010_to_bgra(&y, &uv, w, h, stride, stride);
            assert_eq!(bgra[0], bgra[1], "中性色度应 R=G=B");
            assert_eq!(bgra[1], bgra[2], "中性色度应 G=B");
            assert!(bgra[1] >= prev, "灰度非单调 @ Y={yv}: {} < {prev}", bgra[1]);
            prev = bgra[1];
        }
        assert_eq!(prev, 255, "Y 满值应近白");
    }

    /// 数据长度不足时显式返回空（上层报错，不产出半帧）。
    #[test]
    fn p010_data_to_bgra_short_buffer_returns_empty() {
        assert!(p010_data_to_bgra(&[0u8; 8], 64, 64, 0).is_empty());
    }
}
