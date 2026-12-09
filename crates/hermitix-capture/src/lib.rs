//! 屏幕捕获与 JPEG 编码。
//! Windows 用 WGC/GDI，Linux 用 X11/Wayland portal，macOS 用 ScreenCaptureKit
//! （由 `screenshots` crate 屏蔽平台差异）。

#[cfg(windows)]
pub mod dxgi;
#[cfg(windows)]
pub mod gpu;

pub mod power;
pub mod screen_activity;

use hermitix_core::{HermitixError, Result};
use image::codecs::jpeg::JpegEncoder;
use screenshots::Screen;
use std::time::Instant;

/// 显示器信息（枚举序 + 逻辑分辨率 + 虚拟桌面坐标）。
/// x/y 为虚拟桌面坐标（主屏可能非原点；副屏在左/上时为负）——主机侧输入
/// 注入把归一化坐标映射回采集显示器矩形时必需（v0.7.1 鼠标漂移修复）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorInfo {
    /// 枚举序索引（设置页 `capture_monitor` 即此值；0 = 第一块，通常为主显示器）。
    pub index: u32,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// 枚举全部显示器（`screenshots` 全平台抽象；无显示器返回 Err）。
/// 顺序在进程内保持一致，与设置页下拉项一一对应。
pub fn enumerate_monitors() -> Result<Vec<MonitorInfo>> {
    let screens =
        Screen::all().map_err(|e| HermitixError::Capture(format!("枚举显示器失败: {e}")))?;
    Ok(screens
        .iter()
        .enumerate()
        .map(|(index, screen)| MonitorInfo {
            index: index as u32,
            x: screen.display_info.x,
            y: screen.display_info.y,
            width: screen.display_info.width,
            height: screen.display_info.height,
        })
        .collect())
}

/// 按枚举序索引取显示器在虚拟桌面中的矩形 (x, y, width, height)。
/// 索引越界（显示器减少/顺序变化）回退第一块——与 `Capturer::new_for`
/// 的回退语义一致，主机侧输入映射与采集源永远指同一块屏。枚举失败返回 None
/// （调用方降级：注入器退回主显示器注入路径）。
pub fn monitor_rect(monitor_index: u32) -> Option<(i32, i32, u32, u32)> {
    let monitors = enumerate_monitors().ok()?;
    if monitors.is_empty() {
        return None;
    }
    let m = monitors
        .get(monitor_index as usize)
        .or_else(|| monitors.first())?;
    Some((m.x, m.y, m.width, m.height))
}

/// 屏幕捕获器。
pub struct Capturer {
    screen: Screen,
    quality: u8,
    last_capture: Option<Instant>,
}

impl Capturer {
    /// 创建捕获器，默认选第一块屏幕。
    pub fn new(quality: u8) -> Result<Self> {
        Self::new_for(quality, 0)
    }

    /// 按枚举序索引创建捕获器；索引越界（显示器减少/顺序变化）回退第一块，
    /// 与 DXGI 输出索引共用同一语义，保证主机侧推流源可持久化在配置里。
    pub fn new_for(quality: u8, monitor_index: u32) -> Result<Self> {
        let mut screens =
            Screen::all().map_err(|e| HermitixError::Capture(format!("枚举屏幕失败: {e}")))?;
        let count = screens.len();
        if count == 0 {
            return Err(HermitixError::Capture("未找到可用显示器".into()));
        }
        let index = (monitor_index as usize).min(count - 1);
        if index != count - 1 {
            screens.swap(index, count - 1);
        }
        let screen = screens
            .pop()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerate_monitors_reports_at_least_one_screen() {
        let monitors = enumerate_monitors().expect("桌面环境应能枚举显示器");
        assert!(!monitors.is_empty(), "显示器列表为空");
        assert_eq!(monitors[0].index, 0);
        // 索引连续且分辨率均为正。
        for (position, monitor) in monitors.iter().enumerate() {
            assert_eq!(monitor.index as usize, position);
            assert!(
                monitor.width > 0 && monitor.height > 0,
                "无效分辨率 {monitor:?}"
            );
        }
    }

    #[test]
    fn monitor_rect_matches_enumeration_and_falls_back() {
        // v0.7.1 鼠标漂移修复：monitor_rect 与枚举结果一致，越界回退第一块。
        let monitors = enumerate_monitors().expect("桌面环境应能枚举显示器");
        let (x, y, w, h) = monitor_rect(0).expect("应可取到首屏矩形");
        let first = &monitors[0];
        assert_eq!((x, y, w, h), (first.x, first.y, first.width, first.height));
        let fallback = monitor_rect(u32::MAX).expect("越界索引应回退第一块");
        assert_eq!(fallback, (first.x, first.y, first.width, first.height));
    }

    #[test]
    fn new_for_falls_back_to_first_screen_on_out_of_range_index() {
        let monitors = enumerate_monitors().expect("桌面环境应能枚举显示器");
        // 越界索引回退第一块（顺序与尺寸一致）。
        let fallback = Capturer::new_for(72, u32::MAX).expect("越界索引应回退第一块");
        assert_eq!(fallback.size(), (monitors[0].width, monitors[0].height));
        // 索引 0 显式构造与 new() 行为一致。
        let first = Capturer::new(72).expect("默认构造应选第一块");
        assert_eq!(first.size(), fallback.size());
        // 合法索引构造成功（单屏环境下等价于第一块）。
        let chosen = Capturer::new_for(72, monitors.len() as u32 - 1);
        assert!(chosen.is_ok(), "合法索引构造失败");
    }
}
