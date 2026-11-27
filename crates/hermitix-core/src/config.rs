//! 本地配置：设备名、端口、角色、画质偏好。

use crate::{Result, RoleMode};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// 应用配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub device_name: String,
    pub port: u16,
    pub role: RoleMode,
    pub fps: u32,
    pub jpeg_quality: u8,
    /// 音频通道开关（Host 采集系统混音 / Client 播放）。
    #[serde(default = "default_audio_enabled")]
    pub audio_enabled: bool,
    /// 播放音量（线性 0.0–1.0，超出钳位）。
    #[serde(default = "default_audio_volume")]
    pub audio_volume: f32,
    /// 客户端自动发现局域网主机（每 3 秒）。
    #[serde(default = "default_auto_discover")]
    pub auto_discover: bool,
    /// 单实例模式：重复启动时聚焦已开窗口并退出新进程（设置页可关，便于测试多开）。
    #[serde(default = "default_single_instance")]
    pub single_instance: bool,
    /// 客户端音频起播缓冲（毫秒，10 的倍数；容量=4×）。默认 30ms（3 帧）。
    #[serde(default = "default_jitter_ms")]
    pub jitter_ms: u32,
}

fn default_audio_enabled() -> bool { true }
fn default_audio_volume() -> f32 { 0.8 }
fn default_auto_discover() -> bool { true }
fn default_single_instance() -> bool { true }
fn default_jitter_ms() -> u32 { 30 }

impl Default for Config {
    fn default() -> Self {
        Self {
            device_name: format!("hermitix-{}", std::process::id()),
            port: crate::consts::DEFAULT_PORT,
            role: RoleMode::Dual,
            fps: crate::consts::DEFAULT_FPS,
            jpeg_quality: crate::consts::DEFAULT_JPEG_QUALITY,
            audio_enabled: default_audio_enabled(),
            audio_volume: default_audio_volume(),
            auto_discover: default_auto_discover(),
            single_instance: default_single_instance(),
            jitter_ms: default_jitter_ms(),
        }
    }
}

impl Config {
    /// 默认配置文件路径：`~/.config/hermitix-twin/config.json`。
    pub fn path() -> PathBuf {
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_else(|_| ".".to_string());
        PathBuf::from(home).join(".config").join("hermitix-twin").join("config.json")
    }

    /// 读取配置；文件不存在或损坏时安全回退默认值。
    pub fn load() -> Self {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    /// 保存配置。
    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| crate::HermitixError::Config(e.to_string()))?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| crate::HermitixError::Config(e.to_string()))?;
        std::fs::write(&path, text).map_err(|e| crate::HermitixError::Config(e.to_string()))
    }
}
