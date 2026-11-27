//! 视频编码抽象：RGBA8 → (MediaKind, 载荷字节)。
//! `auto_encoder` 做能力探测：Windows 上有 Media Foundation H.264 编码器
//! （通常含硬件加速）则优先硬件编码，否则回退 JPEG 软编。

use hermitix_core::{HermitixError, MediaKind, Result};
use image::codecs::jpeg::JpegEncoder as ImageJpegEncoder;
use image::RgbaImage;

/// 视频编码器。
pub trait VideoEncoder {
    /// 编码一帧 RGBA8（w×h×4）。
    fn encode(&mut self, rgba: &[u8], width: u32, height: u32)
        -> Result<(MediaKind, Vec<u8>)>;

    /// 编码器名称（日志/UI）。
    fn name(&self) -> String;
}

/// JPEG 编码（软编回退路径）。
pub struct JpegEncoder {
    quality: u8,
}

impl JpegEncoder {
    pub fn new(quality: u8) -> Self { Self { quality: quality.clamp(1, 100) } }
}

impl VideoEncoder for JpegEncoder {
    fn encode(&mut self, rgba: &[u8], width: u32, height: u32)
        -> Result<(MediaKind, Vec<u8>)> {
        let img = RgbaImage::from_raw(width, height, rgba.to_vec())
            .ok_or_else(|| HermitixError::InvalidArgument(
                format!("RGBA 缓冲尺寸不匹配: {width}x{height}x4 != {}", rgba.len())))?;
        let mut buf = Vec::new();
        let mut enc = ImageJpegEncoder::new_with_quality(&mut buf, self.quality);
        enc.encode_image(&img)
            .map_err(|e| HermitixError::Encode(format!("JPEG 编码失败: {e}")))?;
        Ok((MediaKind::Jpeg, buf))
    }

    fn name(&self) -> String { format!("JPEG（image 软编, q={}）", self.quality) }
}

/// 能力探测后选择编码器：MF H.264（含硬件）优先，JPEG 回退。
pub fn auto_encoder(quality: u8) -> Box<dyn VideoEncoder> {
    #[cfg(windows)]
    {
        match crate::mf::H264Encoder::new(quality) {
            Ok(enc) => {
                tracing::info!("使用 MF H.264 编码器: {}", enc.name());
                return Box::new(enc);
            }
            Err(e) => tracing::warn!("MF H.264 编码器不可用，回退 JPEG 软编: {e}"),
        }
    }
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