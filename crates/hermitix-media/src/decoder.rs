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

    fn name(&self) -> String {
        "JPEG（image 软解）".into()
    }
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
            "当前平台无此媒体类型的解码器（H.264 解码目前仅 Windows Media Foundation 路径）"
                .to_string()
        } else {
            self.reason.clone()
        };
        Err(HermitixError::Decode(detail))
    }

    fn name(&self) -> String {
        "不支持".into()
    }
}

/// 按 MediaKind 与配置档位选择解码器（R4）：
/// - `Auto`：能力探测——H.264 优先 MF 硬解（Windows），不可用走报错路径（现状默认）；
///   HEVC（HDR 10bit）优先 MF Main10 解码（P010 输出），不可用显式报错指引。
/// - `H264Hw`：强制 MF 硬解；不可用时解码器显式报错并提示改回「自动」。
/// - `Jpeg`：仅 JPEG 软解——收到 H.264/HEVC 流显式报错并提示调整配置或主机编码。
///
/// JPEG 载荷恒走软解（解码器档位只约束 H.264/HEVC 路径）。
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
                Ok(d) => {
                    tracing::info!("使用 MF H.264 解码器");
                    return Box::new(d);
                }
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
        // R1 HDR（v0.7 P2-C）：HEVC（HDR 10bit）主链解码——输入 HEVC、输出 P010，
        // 经 p010 管线做 PQ→SDR 色调映射后进呈现。主机仅在五条件发送门全开时
        // 推 H265 帧；本分支对能力缺失显式报错（不静默黑屏）。
        MediaKind::H265 => {
            if choice == VideoDecoderChoice::Jpeg {
                return Box::new(UnsupportedDecoder::new(
                    "解码器配置为「仅 JPEG 软解」，无法解码 HEVC（HDR 10bit）流——请在设置页把解码器改回「自动」，或让主机在设置页关闭 HDR 推送",
                ));
            }
            #[cfg(windows)]
            {
                match crate::mf::HevcDecoder::new() {
                    Ok(d) => Box::new(d),
                    Err(e) => Box::new(UnsupportedDecoder::new(format!(
                        "HEVC（HDR 10bit）解码不可用（{e}）——请让主机在设置页关闭 HDR 推送，或为系统安装 HEVC 解码组件"
                    ))),
                }
            }
            #[cfg(not(windows))]
            Box::new(UnsupportedDecoder::new(
                "收到 HEVC（HDR 10bit）流但当前平台未启用 HEVC 解码——请让主机在设置页关闭 HDR 推送，或更新至支持 HEVC 解码的版本",
            ))
        }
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
            assert!(
                dec.name().contains("JPEG"),
                "JPEG 载荷应恒为软解: {}",
                dec.name()
            );
        }
    }

    #[test]
    fn select_decoder_jpeg_choice_rejects_h264_with_actionable_hint() {
        // R4：仅 JPEG 软解档收到 H.264 流 → 显式报错且提示可操作修复路径。
        let mut dec = select_decoder(VideoDecoderChoice::Jpeg, MediaKind::H264);
        let err = dec
            .decode(b"not-h264")
            .expect_err("JPEG 软解档不应解码 H.264");
        let msg = format!("{err}");
        assert!(msg.contains("JPEG"), "报错应说明当前档位: {msg}");
        assert!(msg.contains("改回"), "报错应给出修复指引: {msg}");
    }

    #[test]
    fn select_decoder_jpeg_choice_rejects_h265_with_actionable_hint() {
        // R1 HDR（v0.7 P2-C）：仅 JPEG 软解档收到 HEVC 流 → 显式报错，
        // 指引含「关主机 HDR 推送」这一 HDR 特有出路。
        let mut dec = select_decoder(VideoDecoderChoice::Jpeg, MediaKind::H265);
        let err = dec
            .decode(b"not-hevc")
            .expect_err("JPEG 软解档不应解码 HEVC");
        let msg = format!("{err}");
        assert!(msg.contains("HEVC"), "报错应说明类型: {msg}");
        assert!(
            msg.contains("关闭 HDR 推送"),
            "报错应给出 HDR 特有指引: {msg}"
        );
    }

    #[test]
    fn select_decoder_h265_auto_either_decodes_or_says_why() {
        // Auto 档 HEVC 二态（均合法，按本机能力分流）：
        // Windows 有 HEVC Main10(P010) 同步解码器 → 真解码器；
        // 否则显式不支持并给出可操作指引。不允许静默成功空转。
        let mut dec = select_decoder(VideoDecoderChoice::Auto, MediaKind::H265);
        let name = dec.name();
        assert!(
            name.contains("HEVC") || name == "不支持",
            "Auto 档 HEVC 应落到真解码器或显式报错路径: {name}"
        );
        if name == "不支持" {
            let err = dec.decode(b"not-hevc").expect_err("不支持解码器必须报错");
            let msg = format!("{err}");
            assert!(msg.contains("HEVC"), "报错应说明类型: {msg}");
            assert!(
                msg.contains("关闭 HDR 推送") || msg.contains("HEVC 解码组件"),
                "报错应给出修复指引: {msg}"
            );
        }
    }
}
