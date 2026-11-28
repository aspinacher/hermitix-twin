//! 屏幕捕获与 JPEG 编码。
//! Windows 用 WGC/GDI，Linux 用 X11/Wayland portal，macOS 用 ScreenCaptureKit
//! （由 `screenshots` crate 屏蔽平台差异）。

#[cfg(windows)]
pub mod dxgi;
#[cfg(windows)]
pub mod gpu;

pub mod screen_activity;

use hermitix_core::{HermitixError, Result};
use image::codecs::jpeg::JpegEncoder;
use screenshots::Screen;
use std::time::Instant;

/// 屏幕捕获器。
pub struct Capturer {
    screen: Screen,
    quality: u8,
    last_capture: Option<Instant>,
}

impl Capturer {
    /// 创建捕获器，默认选第一块屏幕。
    pub fn new(quality: u8) -> Result<Self> {
        let screens =
            Screen::all().map_err(|e| HermitixError::Capture(format!("枚举屏幕失败: {e}")))?;
        let screen = screens
            .into_iter()
            .next()
            .ok_or_else(|| HermitixError::Capture("未找到可用显示器".into()))?;
        Ok(Self {
            screen,
            quality,
            last_capture: None,
        })
    }

    /// 捕获一帧并编码为 JPEG 字节。
    pub fn capture_jpeg(&mut self) -> Result<Vec<u8>> {
        let rgba = self
            .screen
            .capture()
            .map_err(|e| HermitixError::Capture(format!("截屏失败: {e}")))?;
        let now = Instant::now();
        if let Some(last) = self.last_capture {
            tracing::debug!(
                interval_ms = now.duration_since(last).as_millis(),
                "捕获间隔"
            );
        }
        self.last_capture = Some(now);

        let mut buf = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut buf, self.quality);
        enc.encode_image(&rgba)
            .map_err(|e| HermitixError::Encode(format!("JPEG 编码失败: {e}")))?;
        Ok(buf)
    }

    /// 当前屏幕尺寸。
    pub fn size(&self) -> (u32, u32) {
        (
            self.screen.display_info.width,
            self.screen.display_info.height,
        )
    }

    /// 捕获并缩放（原型：降低分辨率以减少带宽）。
    pub fn capture_jpeg_scaled(&mut self, max_width: u32) -> Result<Vec<u8>> {
        let rgba = self
            .screen
            .capture()
            .map_err(|e| HermitixError::Capture(format!("截屏失败: {e}")))?;
        let (w, h) = (rgba.width(), rgba.height());
        let img = image::DynamicImage::ImageRgba8(rgba);
        let target = if w > max_width {
            let nh = h * max_width / w;
            img.resize(max_width, nh, image::imageops::FilterType::Nearest)
        } else {
            img
        };
        let rgba = target.to_rgba8();
        let mut buf = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut buf, self.quality);
        enc.encode_image(&rgba)
            .map_err(|e| HermitixError::Encode(format!("缩放编码失败: {e}")))?;
        Ok(buf)
    }

    /// 捕获原始 RGBA8 帧（供自定义分辨率和媒体编码使用）。
    pub fn capture_rgba(&mut self) -> Result<(Vec<u8>, u32, u32)> {
        let rgba = self
            .screen
            .capture()
            .map_err(|e| HermitixError::Capture(format!("截屏失败: {e}")))?;
        let (w, h) = (rgba.width(), rgba.height());
        Ok((rgba.into_raw(), w, h))
    }

    /// 捕获并缩放为 RGBA8 原始字节（供 hermitix-media 编码器使用）。
    /// 返回 (rgba_bytes, width, height)。
    pub fn capture_rgba_scaled(&mut self, max_width: u32) -> Result<(Vec<u8>, u32, u32)> {
        let (bytes, w, h) = self.capture_rgba()?;
        let rgba = image::RgbaImage::from_raw(w, h, bytes)
            .ok_or_else(|| HermitixError::Capture("捕获 RGBA 缓冲尺寸异常".into()))?;
        let img = image::DynamicImage::ImageRgba8(rgba);
        let target = if w > max_width {
            let nh = h * max_width / w;
            img.resize(max_width, nh, image::imageops::FilterType::Nearest)
        } else {
            img
        };
        let out = target.to_rgba8();
        let (w, h) = (out.width(), out.height());
        Ok((out.into_raw(), w, h))
    }
}
