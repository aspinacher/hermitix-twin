//! 视频编码抽象：RGBA8 → (MediaKind, 载荷字节)。
//! `auto_encoder` 做能力探测：Windows 上有 Media Foundation H.264 编码器
//! （通常含硬件加速）则优先硬件编码，否则回退 JPEG 软编。

use hermitix_core::{HermitixError, MediaKind, Result, VideoEncoderChoice};
use image::codecs::jpeg::JpegEncoder as ImageJpegEncoder;
use image::RgbaImage;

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

/// 能力探测后选择编码器（R4）：MF H.264（含硬件）优先，JPEG 回退。
/// 保持旧默认：20 fps，码率按分辨率与质量自动估算。
pub fn auto_encoder(quality: u8) -> Box<dyn VideoEncoder> {
    select_encoder(VideoEncoderChoice::Auto, quality, 20, 0)
        .unwrap_or_else(|_| Box::new(JpegEncoder::new(quality)))
}

/// 按配置档位选择编码器（R4）：
/// - `Auto`：现探测-回退链（MF H.264 可用则硬编，否则 JPEG 软编）；恒返回 Ok。
/// - `H264Hw`：强制 MF H.264；初始化失败返回 Err（上层提示一次并回落 JPEG）。
/// - `JpegSw`：强制 JPEG 软编（fps/码率对 JPEG 无意义，仅 quality 生效）。
///
/// bitrate_kbps 为 0 时沿用 MF H.264 的自动码率估算。
pub fn select_encoder(
    choice: VideoEncoderChoice,
    quality: u8,
    fps: u32,
    bitrate_kbps: u32,
) -> Result<Box<dyn VideoEncoder>> {
    if choice == VideoEncoderChoice::JpegSw {
        return Ok(Box::new(JpegEncoder::new(quality)));
    }
    #[cfg(windows)]
    match crate::mf::H264Encoder::new(quality) {
        Ok(mut enc) => {
            enc.set_fps(fps);
            enc.set_bitrate_kbps(bitrate_kbps);
            tracing::info!("使用 MF H.264 编码器: {}", enc.name());
            return Ok(Box::new(enc));
        }
        Err(e) => {
            if choice == VideoEncoderChoice::H264Hw {
                return Err(HermitixError::Encode(format!(
                    "H.264 硬编不可用（Media Foundation 初始化失败: {e}）"
                )));
            }
            tracing::warn!("MF H.264 编码器不可用，回退 JPEG 软编: {e}");
        }
    }
    #[cfg(not(windows))]
    let _ = (fps, bitrate_kbps);
    Ok(Box::new(JpegEncoder::new(quality)))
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
        // R1 P1（v0.7）：HEVC Main10 编码链可用性（HDR 10bit 的编码侧前提，
        // 异步 MFT 也计入；采集/协议/解码侧接入属 P2）。
        caps.push(format!(
            "HEVC Main10（HDR）: {}",
            if crate::mf::hevc_main10_available() {
                "可用"
            } else {
                "不可用"
            }
        ));
    }
    #[cfg(not(windows))]
    let _ = &mut caps;
    caps.push("JPEG（image 软编回退）".into());
    caps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_encoder_jpeg_sw_forces_jpeg() {
        // R4：JpegSw 档恒为 JPEG 软编（不探测 MF），quality 透传。
        let enc = select_encoder(VideoEncoderChoice::JpegSw, 42, 60, 8000)
            .expect("JpegSw 档不依赖平台能力，不应失败");
        assert!(
            enc.name().contains("42"),
            "quality 应透传到编码器名: {}",
            enc.name()
        );
    }

    #[test]
    /// 守护：Auto 档须恒可产出编码器（MF 不可用即回落 JPEG，不得 Ok 缺失）。
    /// 守护：Auto 档须恒可产出编码器（MF 不可用即回落 JPEG，不得 Ok 缺失）。
    fn select_encoder_auto_never_fails() {
        // R4：Auto 档保留探测-回退链——MF 不可用即回落 JPEG，恒 Ok。
        let enc =
            select_encoder(VideoEncoderChoice::Auto, 80, 30, 0).expect("Auto 档恒可产出编码器");
        let name = enc.name();
        assert!(
            name.contains("JPEG") || name.contains("H.264"),
            "Auto 档应产出 JPEG 或 H.264 编码器: {name}"
        );
    }

    #[test]
    fn select_encoder_h264_hw_is_explicit_about_failure() {
        // R4：H264Hw 档强制硬编——可用则产出 H.264，不可用则 Err 带明确原因
        //（上层据此提示一次并回落 JPEG）。两种结局都合法，断言只验语义不自相矛盾。
        match select_encoder(VideoEncoderChoice::H264Hw, 80, 30, 0) {
            Ok(enc) => assert!(
                enc.name().contains("H.264"),
                "H264Hw 成功时应产出 H.264 编码器: {}",
                enc.name()
            ),
            Err(e) => assert!(
                format!("{e}").contains("不可用"),
                "H264Hw 失败时应给出明确不可用原因: {e}"
            ),
        }
    }
}
