//! 视频解码抽象：载荷 → BGRA8（直接对应 gdk MemoryTexture 的 B8g8r8a8）。

use hermitix_core::{HermitixError, MediaKind, Result, VideoDecoderChoice};
use image::RgbaImage;

/// 视频解码器。
pub trait VideoDecoder {
    /// 解一帧载荷；返回 (width, height, BGRA8 bytes)。
    /// 解码器内部缓冲未就绪（如需等关键帧）时返回 None。
    fn decode(&mut self, data: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>>;

    /// 解码器名称（日志/UI）。
    fn name(&self) -> String;
}

/// JPEG 解码（软编回退路径）：image crate 解出 RGBA 后交换 R/B 得 BGRA。
pub struct JpegDecoder;

impl VideoDecoder for JpegDecoder {
    fn decode(&mut self, data: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>> {
        let img = image::load_from_memory(data)
            .map_err(|e| HermitixError::Decode(format!("JPEG 解码失败: {e}")))?;
        let rgba: RgbaImage = img.to_rgba8();
        let (w, h) = (rgba.width(), rgba.height());
        let mut bgra = rgba.into_raw();
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2); // RGBA → BGRA
        }
        Ok(Some((w, h, bgra)))
    }

    fn name(&self) -> String { "JPEG（image 软解）".into() }
}

/// 不支持的解码器：跨平台软解（FFmpeg/GStreamer）属 M2-T03+ 范围。
/// `reason` 承载「为何走到报错路径」的具体指引（R4：强制档位不可用/配置冲突时
/// 给出可操作的修复提示），空串 = 通用平台能力说明。
pub struct UnsupportedDecoder {
    reason: String,
}

impl UnsupportedDecoder {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

impl Default for UnsupportedDecoder {
    fn default() -> Self {
        Self::new("")
    }
}

impl VideoDecoder for UnsupportedDecoder {
    fn decode(&mut self, _data: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>> {
        let detail = if self.reason.is_empty() {
            "当前平台无此媒体类型的解码器（H.264 解码目前仅 Windows Media Foundation 路径）".to_string()
        } else {
            self.reason.clone()
        };
        Err(HermitixError::Decode(detail))
    }

    fn name(&self) -> String { "不支持".into() }
}

/// 按 MediaKind 与配置档位选择解码器（R4）：
/// - `Auto`：能力探测——H.264 优先 MF 硬解（Windows），不可用走报错路径（现状默认）。
/// - `H264Hw`：强制 MF 硬解；不可用时解码器显式报错并提示改回「自动」。
/// - `Jpeg`：仅 JPEG 软解——收到 H.264 流显式报错并提示调整配置或主机编码。
///
/// JPEG 载荷恒走软解（解码器档位只约束 H.264 路径）。
pub fn select_decoder(choice: VideoDecoderChoice, kind: MediaKind) -> Box<dyn VideoDecoder> {
    match kind {
        MediaKind::Jpeg => Box::new(JpegDecoder),
        MediaKind::H264 => {
            if choice == VideoDecoderChoice::Jpeg {
                return Box::new(UnsupportedDecoder::new(
                    "解码器配置为「仅 JPEG 软解」，无法解码 H.264 流——请在设置页把解码器改回「自动」，或在主机侧把编码器强制为 JPEG 软编",
                ));
            }
            #[cfg(windows)]
            match crate::mf::H264Decoder::new() {
                Ok(d) => { tracing::info!("使用 MF H.264 解码器"); return Box::new(d); }
                Err(e) => {
                    if choice == VideoDecoderChoice::H264Hw {
                        return Box::new(UnsupportedDecoder::new(format!(
                            "H.264 硬解不可用（Media Foundation 初始化失败: {e}）——解码器配置为强制硬解，请在设置页改回「自动」"
                        )));
                    }
                    tracing::warn!("MF H.264 解码器不可用，回退报错路径: {e}");
                }
            }
            Box::new(UnsupportedDecoder::default())
        }
        // R1 HDR（v0.7）：HEVC 流解码器属客户端回放切片；本切片先行落
        // 显式不支持路径——发送门未开时主机不会发 H265 帧，此分支仅为
        // 异常场景兜底（显式报错，不静默黑屏）。
        MediaKind::H265 => Box::new(UnsupportedDecoder::new(
            "收到 HEVC 流但当前版本未启用 HEVC 解码——请更新两端至相同版本",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_decoder_jpeg_payload_always_software() {
        // R4：JPEG 载荷恒走软解，不受解码器档位影响。
        for choice in [
            VideoDecoderChoice::Auto,
            VideoDecoderChoice::H264Hw,
            VideoDecoderChoice::Jpeg,
        ] {
            let dec = select_decoder(choice, MediaKind::Jpeg);
            assert!(dec.name().contains("JPEG"), "JPEG 载荷应恒为软解: {}", dec.name());
        }
    }

    #[test]
    fn select_decoder_jpeg_choice_rejects_h264_with_actionable_hint() {
        // R4：仅 JPEG 软解档收到 H.264 流 → 显式报错且提示可操作修复路径。
        let mut dec = select_decoder(VideoDecoderChoice::Jpeg, MediaKind::H264);
        let err = dec.decode(b"not-h264").expect_err("JPEG 软解档不应解码 H.264");
        let msg = format!("{err}");
        assert!(msg.contains("JPEG"), "报错应说明当前档位: {msg}");
        assert!(msg.contains("改回"), "报错应给出修复指引: {msg}");
    }
}