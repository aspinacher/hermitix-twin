//! 媒体管线（M2-T02）：捕获帧的编码与解码抽象。
//!
//! 编码：`VideoEncoder` 把 RGBA8 原始帧编成 `(MediaKind, Vec<u8>)`；
//! `select_encoder` 按配置档位选择——`Auto` 做能力探测（Windows 上有 Media
//! Foundation H.264 编码器（含硬件加速）则优先硬件编码，否则回退 JPEG 软编），
//! 强制档见 `VideoEncoderChoice`。
//! 解码：`VideoDecoder` 把载荷解成 BGRA8（直接对应 gdk MemoryTexture 的
//! `B8g8r8a8` 格式，UI 无需再做颜色转换）；`select_decoder` 按档位选择。
//!
//! 纯函数（`nv12`、`annexb`）不依赖平台 API，均有单元测试。

pub mod annexb;
pub mod decoder;
pub mod encoder;
pub mod nv12;
pub mod p010;
pub mod sps;
pub mod sps_hevc;

#[cfg(windows)]
pub mod mf;

pub use decoder::{select_decoder, UnsupportedDecoder, VideoDecoder};
pub use encoder::{auto_encoder, encoder_capabilities, select_encoder, VideoEncoder};

/// HEVC Main10（HDR 10bit）回放链是否可用（R1 v0.7 P2-C：客户端 HELLO 能力位依据）。
/// Windows = MF 枚举到「输入 HEVC × 输出 P010」的同步解码器；其他平台恒 false
/// （跨平台软解属 M2-T03+ 范围，届时改为真实能力探测）。探测零副作用
/// （只枚举不激活），每连接一次成本可忽略。
pub fn hevc_decode_available() -> bool {
    #[cfg(windows)]
    {
        mf::hevc_decoder_available()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod com_no_panic_guard {
    /// **COM 调用失败绝不 panic** 的源码级守护（2026-12-11 增设）。
    ///
    /// 为什么值得守：媒体线程一旦 panic，**整条串流就断**（采集/编码/解码都在这些
    /// 线程里 —— 用户看到的就是画面卡死）。COM 方法返回 HRESULT，失败是**常态**
    /// （设备丢失 / 格式不支持 / 显存不足）→ 必须走「显式失败分支」。
    ///
    /// 口径：扫本 crate 生产码（排除 tests）→ `.unwrap()` / `.expect(` 必须为 0；
    /// `if ... .is_err()` 这类显式分支必须 >= 1（证明我们真的在判，不是把错全吞了）。
    ///
    /// 现状基线（2026-12-11 实测）：unwrap/expect = 0，显式失败分支 = 67。
    #[test]
    fn com_calls_never_panic_on_hresult_failure() {
        const SOURCES: [(&str, &str); 4] = [
            ("mf/common.rs", include_str!("mf/common.rs")),
            ("mf/h264.rs", include_str!("mf/h264.rs")),
            ("mf/hevc_enc.rs", include_str!("mf/hevc_enc.rs")),
            ("mf/hevc_dec.rs", include_str!("mf/hevc_dec.rs")),
        ];
        let mut panics: Vec<String> = Vec::new();
        let mut explicit_checks = 0usize;
        for (name, src) in SOURCES {
            // 截到 mod tests 之前（测试代码里 panic 是**应该**的）。
            let prod = match src.find("mod tests") {
                Some(i) => &src[..i],
                None => src,
            };
            for (n, line) in prod.lines().enumerate() {
                let t = line.trim();
                if t.contains(".unwrap()") || t.contains(".expect(") {
                    panics.push(format!("{name}:{}  {t}", n + 1));
                }
                if t.starts_with("if ") && (t.contains(".is_err()") || t.contains("Err(")) {
                    explicit_checks += 1;
                }
            }
        }
        assert!(
            panics.is_empty(),
            "COM 失败不得 panic（媒体线程一 panic 串流就断）：{panics:?}"
        );
        assert!(
            explicit_checks >= 1,
            "至少要有一处显式失败分支（否则不是「不 panic」而是「把错全吞」✗）"
        );
    }
}
