//! NV12 ↔ RGBA/BGRA 颜色转换（BT.601 有限范围，标准整型公式）。
//! Media Foundation 的 H.264 编解码器通常以 NV12 为输入/输出格式。
//!
//! 实现说明（PC 债项 #55，2026-11-27）：原单层循环带 `row%2/col%2` 分支与逐像素
//! 分支判断，阻碍自动向量化且每像素重复求模。现拆为「Y 平面行主序线性循环」与
//! 「UV 隔行循环」两层，内层无分支、无求模，供 LLVM 自动向量化；公式与 clamp 区间
//! 与原标量实现逐位一致（单测含往返与极值断言，另有 dense sweep 对比测试）。

/// RGBA8（R,G,B,A 逐像素）→ NV12（Y 平面 + 半分辨率交错 UV 平面）。
/// 返回 (y_plane, uv_plane, stride=width)。
/// UV 交错布局遵循 NV12 标准：uv[2i]=U，uv[2i+1]=V。
pub fn rgba_to_nv12(rgba: &[u8], width: u32, height: u32) -> (Vec<u8>, Vec<u8>, usize) {
    let w = width as usize;
    let h = height as usize;
    let stride = w;
    let mut y = vec![0u8; w * h];
    let uv_w = w.div_ceil(2);
    let uv_h = h.div_ceil(2);
    let mut uv = vec![0u8; uv_w * 2 * uv_h];

    // Y 平面：行主序线性循环（自动向量化友好）。
    for (row_out, row) in y.chunks_exact_mut(stride).enumerate() {
        let src = &rgba[row_out * w * 4..row_out * w * 4 + w * 4];
        for (out, px) in row.iter_mut().zip(src.as_chunks::<4>().0) {
            let r = px[0] as i32;
            let g = px[1] as i32;
            let b = px[2] as i32;
            let yv = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
            *out = yv.clamp(16, 235) as u8;
        }
    }

    // UV 平面：仅偶数行/偶数列（每 2x2 块取左上像素）。
    for uv_row in 0..uv_h {
        let row = uv_row * 2;
        let src = &rgba[row * w * 4..row * w * 4 + w * 4];
        let out = &mut uv[uv_row * uv_w * 2..uv_row * uv_w * 2 + uv_w * 2];
        for (i, px) in src.as_chunks::<4>().0.iter().step_by(2).enumerate() {
            let r = px[0] as i32;
            let g = px[1] as i32;
            let b = px[2] as i32;
            let uu = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
            let vv = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
            out[i * 2] = uu.clamp(16, 240) as u8;
            out[i * 2 + 1] = vv.clamp(16, 240) as u8;
        }
    }
    (y, uv, stride)
}

/// NV12 → BGRA8（`gdk::MemoryFormat::B8g8r8a8`，每像素 4 字节，alpha=255）。
///
/// x86_64 走 SSE2（madd 整数矩阵，逐位等价标量公式，见 `nv12_bgra_row_sse2`），
/// 其他架构与尾部像素走标量参考实现。
pub fn nv12_to_bgra(y: &[u8], uv: &[u8], width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut out = vec![0u8; w * h * 4];

    let uv_w = w.div_ceil(2);
    for row in 0..h {
        let y_row = &y[row * w..row * w + w];
        let uv_row = &uv[(row / 2) * uv_w * 2..(row / 2) * uv_w * 2 + uv_w * 2];
        let out_row = &mut out[row * w * 4..row * w * 4 + w * 4];
        // SSE2 路径推进 col；其他架构从 0 起步（标量参考全覆盖）。
        // 按 cfg 分开初始化，避免 x86_64 上「赋初值即被覆盖」的死存储警告。
        #[cfg(all(target_arch = "x86_64", not(miri)))]
        let col = unsafe { nv12_bgra_row_sse2(y_row, uv_row, out_row) };
        #[cfg(not(all(target_arch = "x86_64", not(miri))))]
        let col = 0usize;
        // 尾部/其他架构：标量参考。
        for col in col..w {
            let uu = uv_row[col / 2 * 2] as i32 - 128; // U
            let vv = uv_row[col / 2 * 2 + 1] as i32 - 128; // V
            let c = (y_row[col] as i32 - 16).max(0);
            let r = (298 * c + 409 * vv + 128) >> 8;
            let g = (298 * c - 100 * uu - 208 * vv + 128) >> 8;
            let b = (298 * c + 516 * uu + 128) >> 8;
            let o = &mut out_row[col * 4..col * 4 + 4];
            o[0] = b.clamp(0, 255) as u8;
            o[1] = g.clamp(0, 255) as u8;
            o[2] = r.clamp(0, 255) as u8;
            o[3] = 255;
        }
    }
    out
}

/// 单行 NV12 → BGRA 的 SSE2 内核：每轮处理 4 像素（2 个 UV 对）。
///
/// 与标量公式逐位等价的推导（全为精确整数运算）：
/// - `madd_epi16([C,V],[298,409])` = 298*C + 409*V（V 已按像素对广播）
/// - `madd_epi16([C,V],[298,-208])` + `madd_epi16([C,U],[0,-100])` = G 的分子
/// - `madd_epi16([C,U],[298,516])` = B 的分子
/// - `_mm_srai_epi32`（算术右移）与 Rust `i32 >> 8` 语义一致；
/// - `packssdw`+`packus_epi16` 的饱和行为等价于 `clamp(0,255)`（|值| < 32768）。
///
/// 返回已处理的列数（4 的倍数）。
#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "sse2")]
unsafe fn nv12_bgra_row_sse2(y_row: &[u8], uv_row: &[u8], out_row: &mut [u8]) -> usize {
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let w = y_row.len();
    let mut col = 0usize;
    // 系数常量（madd 的 pair 系数：[C 系数, 对手系数] 以 i16 对装载）。
    let c_128 = _mm_set1_epi32(128); // 分子 +128
    let c_16 = _mm_set1_epi16(16); // Y → C 的偏移
    let c_uv_off = _mm_set1_epi16(128); // U/V → 有符号的 -128 偏移
    let zeros = _mm_setzero_si128();

    // 处理 4 像素/轮：需要 4 字节 Y + 4 字节 UV + 16 字节输出。
    while col + 4 <= w {
        // Y → C = max(Y-16, 0)：u16 饱和减。
        let y4 = _mm_cvtsi32_si128(i32::from_le_bytes([
            y_row[col],
            y_row[col + 1],
            y_row[col + 2],
            y_row[col + 3],
        ]));
        let y16 = _mm_unpacklo_epi8(y4, zeros); // i16×4
        let c_vec = _mm_subs_epu16(y16, c_16); // i16×4，每像素 C

        // UV：4 字节 [u0,v0,u1,v1] → V 广播 [v0,v0,v1,v1]、U 广播 [u0,u0,u1,u1]。
        let uv4 = _mm_cvtsi32_si128(i32::from_le_bytes([
            uv_row[col / 2 * 2],
            uv_row[col / 2 * 2 + 1],
            uv_row[col / 2 * 2 + 2],
            uv_row[col / 2 * 2 + 3],
        ]));
        let uv16 = _mm_unpacklo_epi8(uv4, zeros); // [u0,v0,u1,v1]
                                                  // 立即数直接给字面量（_MM_SHUFFLE 在 stable stdarch 不可用）：
                                                  // U lane 序 (0,0,2,2) = 0xA0；V lane 序 (1,1,3,3) = 0xF5。
        let u_rep = _mm_shufflelo_epi16(uv16, 0xA0);
        let v_rep = _mm_shufflelo_epi16(uv16, 0xF5);
        // V/U 为 (byte - 128)：直接对 i16 广播向量减 128。
        let v_rep = _mm_sub_epi16(v_rep, c_uv_off);
        let u_rep = _mm_sub_epi16(u_rep, c_uv_off);

        // [C,V] 与 [C,U] 交错对（madd 的 pair 语义）。
        let cv = _mm_unpacklo_epi16(c_vec, v_rep); // [C0,V0, C1,V0, C2,V1, C3,V1]
        let cu = _mm_unpacklo_epi16(c_vec, u_rep); // [C0,U0, C1,U0, C2,U1, C3,U1]

        // R = (298C + 409V + 128) >> 8
        let r = _mm_add_epi32(
            _mm_madd_epi16(cv, _mm_setr_epi16(298, 409, 298, 409, 298, 409, 298, 409)),
            c_128,
        );
        let r = _mm_srai_epi32(r, 8);
        // G = (298C - 208V - 100U + 128) >> 8
        let g1 = _mm_madd_epi16(
            cv,
            _mm_setr_epi16(298, -208, 298, -208, 298, -208, 298, -208),
        );
        let g2 = _mm_madd_epi16(cu, _mm_setr_epi16(0, -100, 0, -100, 0, -100, 0, -100));
        let g = _mm_srai_epi32(_mm_add_epi32(_mm_add_epi32(g1, g2), c_128), 8);
        // B = (298C + 516U + 128) >> 8
        let b = _mm_srai_epi32(
            _mm_add_epi32(
                _mm_madd_epi16(cu, _mm_setr_epi16(298, 516, 298, 516, 298, 516, 298, 516)),
                c_128,
            ),
            8,
        );

        // 饱和度 → u8：i32→i16 饱和 + i16→u8 饱和（等价 clamp(0,255)）。
        let r16 = _mm_packs_epi32(r, r);
        let g16 = _mm_packs_epi32(g, g);
        let b16 = _mm_packs_epi32(b, b);
        let r8 = _mm_packus_epi16(r16, r16); // 低 4 字节 = R0..R3
        let g8 = _mm_packus_epi16(g16, g16);
        let b8 = _mm_packus_epi16(b16, b16);
        let one = _mm_set1_epi8(255u8 as i8);

        // 交回 BGRA：unpacklo_epi8/16 得 [B,G,R,255]×4。
        let bg = _mm_unpacklo_epi8(b8, g8); // [B0,G0,B1,G1,B2,G2,B3,G3]
        let ra = _mm_unpacklo_epi8(r8, one); // [R0,255,R1,255,...]
        let pixel4 = _mm_unpacklo_epi16(bg, ra); // [B0,G0,R0,255, B1,G1,R1,255, B2,G2,R2,255, B3,G3,R3,255]
        let dst = out_row.as_mut_ptr().add(col * 4) as *mut __m128i;
        _mm_storeu_si128(dst, pixel4);

        col += 4;
    }
    col
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RGBA → NV12 → BGRA 往返：纯色应近似还原（BT.601 往返误差 < 6）。
    #[test]
    fn rgba_nv12_bgra_roundtrip() {
        // 2x2 纯红、绿、蓝、灰四像素。
        let rgba: Vec<u8> = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 128, 128, 128, 255,
        ];
        let (y, uv, stride) = rgba_to_nv12(&rgba, 2, 2);
        assert_eq!(stride, 2);
        assert_eq!(y.len(), 4);
        assert_eq!(uv.len(), 2);
        let bgra = nv12_to_bgra(&y, &uv, 2, 2);
        assert_eq!(bgra.len(), 16);
        // 左上红 → BGRA 顺序：B 低、R 高。
        assert!(bgra[2] > 249, "红色分量应高, got {}", bgra[2]);
        assert!(bgra[0] < 6, "蓝色分量应低, got {}", bgra[0]);
    }

    /// 标准 NV12 字节序必须为 U,V；纯红的 U≈90、V≈240 不能反解。
    #[test]
    fn nv12_standard_uv_order_red() {
        let y = vec![81u8; 4];
        let uv = vec![90u8, 240u8];
        let bgra = nv12_to_bgra(&y, &uv, 2, 2);
        assert!(bgra[2] > 200, "R={}", bgra[2]);
        assert!(bgra[0] < 80, "B={}", bgra[0]);
        assert!(bgra[1] < 80, "G={}", bgra[1]);
    }

    /// NV12 → BGRA：中性灰（Y=235, U=V=128）应接近白。
    #[test]
    fn nv12_gray_passthrough() {
        let y = vec![235u8; 4];
        let uv = vec![128u8, 128u8];
        let bgra = nv12_to_bgra(&y, &uv, 2, 2);
        for i in 0..4 {
            assert!((bgra[i * 4] as i32 - 255).abs() <= 4, "B={}", bgra[i * 4]);
            assert!((bgra[i * 4 + 1] as i32 - 255).abs() <= 4);
            assert!((bgra[i * 4 + 2] as i32 - 255).abs() <= 4);
            assert_eq!(bgra[i * 4 + 3], 255);
        }
    }

    /// NV12 → BGRA：纯白（Y=255）与纯黑（Y=16）极值。
    #[test]
    fn nv12_extremes() {
        let y = vec![255u8, 16u8, 255, 16];
        let uv = vec![128u8, 128u8];
        let bgra = nv12_to_bgra(&y, &uv, 2, 2);
        // 白
        assert_eq!(bgra[0], 255);
        // 黑
        assert_eq!(bgra[4], 0);
    }

    /// 密集扫描：候选实现必须与参考标量公式逐位一致（防未来"优化"改输出）。
    /// 覆盖随机像素 + 边界值 + 奇宽高 + 全色相。
    #[test]
    fn nv12_matches_reference_scalar_dense() {
        // xorshift 伪随机（无第三方依赖）。
        let mut s: u64 = 0x9E3779B97F4A7C15;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for (w, h) in [
            (2u32, 2u32),
            (7, 5),
            (16, 16),
            (33, 17),
            (64, 65),
            (1, 1),
            (5, 3),
        ] {
            let n = (w * h * 4) as usize;
            let mut rgba = vec![0u8; n];
            for px in rgba.iter_mut() {
                // 混合随机与边界值（0/255 各半概率）。
                let v = next();
                *px = if v & 1 == 0 {
                    0
                } else if v & 2 == 0 {
                    255
                } else {
                    (v >> 8) as u8
                };
            }
            let (y, uv, stride) = rgba_to_nv12(&rgba, w, h);
            assert_eq!(stride, w as usize);
            assert_eq!(y.len(), (w * h) as usize);
            let uv_w = w.div_ceil(2) as usize;
            assert_eq!(uv.len(), uv_w * 2 * h.div_ceil(2) as usize);

            // 参考标量（逐位复算）。
            let (rw, rh) = (w as usize, h as usize);
            for row in 0..rh {
                for col in 0..rw {
                    let i = (row * rw + col) * 4;
                    let r = rgba[i] as i32;
                    let g = rgba[i + 1] as i32;
                    let b = rgba[i + 2] as i32;
                    let yv = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
                    assert_eq!(
                        y[row * rw + col],
                        yv.clamp(16, 235) as u8,
                        "Y@({row},{col})"
                    );
                    if row % 2 == 0 && col % 2 == 0 {
                        let uu = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
                        let vv = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
                        let base = (row / 2) * uv_w * 2 + col / 2 * 2;
                        assert_eq!(uv[base], uu.clamp(16, 240) as u8, "U@({row},{col})");
                        assert_eq!(uv[base + 1], vv.clamp(16, 240) as u8, "V@({row},{col})");
                    }
                }
            }

            // 往返参考（BGRA 方向同样逐位复算）。
            let bgra = nv12_to_bgra(&y, &uv, w, h);
            for row in 0..rh {
                for col in 0..rw {
                    let yv = y[row * rw + col] as i32;
                    let uv_base = (row / 2) * uv_w * 2 + (col / 2) * 2;
                    let uu = uv[uv_base] as i32 - 128;
                    let vv = uv[uv_base + 1] as i32 - 128;
                    let c = (yv - 16).max(0);
                    let r = (298 * c + 409 * vv + 128) >> 8;
                    let g = (298 * c - 100 * uu - 208 * vv + 128) >> 8;
                    let b = (298 * c + 516 * uu + 128) >> 8;
                    let i = (row * rw + col) * 4;
                    assert_eq!(bgra[i], b.clamp(0, 255) as u8, "B@({row},{col})");
                    assert_eq!(bgra[i + 1], g.clamp(0, 255) as u8, "G@({row},{col})");
                    assert_eq!(bgra[i + 2], r.clamp(0, 255) as u8, "R@({row},{col})");
                    assert_eq!(bgra[i + 3], 255);
                }
            }
        }
    }
}
