//! 视频编码抽象：RGBA8 → (MediaKind, 载荷字节)。
//! `auto_encoder` 做能力探测：Windows 上有 Media Foundation H.264 编码器
//! （通常含硬件加速）则优先硬件编码，否则回退 JPEG 软编。

use hermitix_core::{HermitixError, MediaKind, Result};
use image::RgbaImage;
use image::codecs::jpeg::JpegEncoder as ImageJpegEncoder;

/// 视频编码器。
pub trait VideoEncoder {
    /// 编码一帧 RGBA8（w×h×4）。
    fn encode(&mut self, rgba: &[u8], width: u32, height: u32) -> Result<(MediaKind, Vec<u8>)>;

    /// 编码器名称（日志/UI）。
    fn name(&self) -> String;

    /// GOP 关键帧间隔（帧）：1 = 每帧 IDR。H.264 生效；JPEG 逐帧独立
    /// 编码无 GOP 概念，忽略此设置。
    fn set_keyframe_interval(&mut self, _frames: u64) {}

    /// 请求下一帧强制关键帧（单次生效）：信道重同步/新观看端接入首帧用。
    /// H.264 生效（IDR）；JPEG 逐帧独立编码，无需实现。
    fn request_keyframe(&mut self) {}
}

/// JPEG 编码（软编回退路径）。
pub struct JpegEncoder {
    quality: u8,
}

impl JpegEncoder {
    pub fn new(quality: u8) -> Self {
        Self {
            quality: quality.clamp(1, 100),
        }
    }
}

impl VideoEncoder for JpegEncoder {
    fn encode(&mut self, rgba: &[u8], width: u32, height: u32) -> Result<(MediaKind, Vec<u8>)> {
        let img = RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or_else(|| {
            HermitixError::InvalidArgument(format!(
                "RGBA 缓冲尺寸不匹配: {width}x{height}x4 != {}",
                rgba.len()
            ))
        })?;
        let mut buf = Vec::new();
        let mut enc = ImageJpegEncoder::new_with_quality(&mut buf, self.quality);
        enc.encode_image(&img)
            .map_err(|e| HermitixError::Encode(format!("JPEG 编码失败: {e}")))?;
        Ok((MediaKind::Jpeg, buf))
    }

    fn name(&self) -> String {
        format!("JPEG（image 软编, q={}）", self.quality)
    }
}

/// 能力探测后选择编码器：MF H.264（含硬件）优先，JPEG 回退。
/// 保持旧默认：20 fps，码率按分辨率与质量自动估算。
pub fn auto_encoder(quality: u8) -> Box<dyn VideoEncoder> {
    auto_encoder_with_settings(quality, 20, 0)
}

/// 使用指定帧率与码率选择编码器；JPEG 回退仅使用 quality。
/// bitrate_kbps 为 0 时沿用 MF H.264 的自动码率估算。
pub fn auto_encoder_with_settings(
    quality: u8,
    fps: u32,
    bitrate_kbps: u32,
) -> Box<dyn VideoEncoder> {
    #[cfg(windows)]
    {
        match crate::mf::H264Encoder::new(quality) {
            Ok(mut enc) => {
                enc.set_fps(fps);
                enc.set_bitrate_kbps(bitrate_kbps);
                tracing::info!("使用 MF H.264 编码器: {}", enc.name());
                return Box::new(enc);
            }
            Err(e) => tracing::warn!("MF H.264 编码器不可用，回退 JPEG 软编: {e}"),
        }
    }
    #[cfg(not(windows))]
    let _ = (fps, bitrate_kbps);
    Box::new(JpegEncoder::new(quality))
}

/// 编码器能力清单（UI「编码器能力探测」展示）。
pub fn encoder_capabilities() -> Vec<String> {
    let mut caps = Vec::new();
    #[cfg(windows)]
    {
        for name in crate::mf::list_h264_encoders() {
            caps.push(name);
        }
        if caps.is_empty() {
            caps.push("未发现 H.264 编码器（Media Foundation）".into());
        }
    }
    #[cfg(not(windows))]
    let _ = &mut caps;
    caps.push("JPEG（image 软编回退）".into());
    caps
}
