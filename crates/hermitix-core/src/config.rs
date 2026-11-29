//! 本地配置：设备名、端口、角色、画质偏好。

use crate::{Result, RoleMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// 主机视频采集后端。GPU 失败时运行时始终可回退 CPU 主动抓屏。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CaptureBackend {
    /// 可靠基线：CPU 主动采集 + CPU 图像转换/渲染。
    #[default]
    Cpu,
    /// 指定显卡执行 DXGI 采集/转换；初始化或持续产帧失败自动回退 CPU。
    Gpu,
}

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
    /// 视频采集后端，默认 CPU 兼容路径。
    #[serde(default)]
    pub capture_backend: CaptureBackend,
    /// DXGI 显卡索引；仅在 GPU 后端启用时使用。
    #[serde(default)]
    pub gpu_adapter: u32,
    /// 捕获的显示器索引（`hermitix_capture::enumerate_monitors` 枚举序；
    /// 0 = 第一块，通常为主显示器）。主机推流源，越界时运行时回退第一块。
    #[serde(default)]
    pub capture_monitor: u32,
    /// 输出宽度；1280 沿用旧版行为，0 表示原生尺寸。
    #[serde(default = "default_stream_width")]
    pub stream_width: u32,
    /// 输出高度；0 表示按宽度等比缩放，非 0 时输出精确宽×高。
    #[serde(default)]
    pub stream_height: u32,
    /// H.264 码率（kbps）；0 表示按分辨率与画质自动估算。
    #[serde(default)]
    pub bitrate_kbps: u32,
    /// 关闭主窗口时隐藏到任务栏而非退出；菜单「退出」始终真正退出。
    #[serde(default = "default_minimize_on_close")]
    pub minimize_on_close: bool,
    /// 最小化形态：true = 隐藏窗口并驻留通知区域托盘图标（左键恢复/右键菜单），
    /// false = 普通最小化到任务栏。仅在 minimize_on_close 生效时有意义。
    #[serde(default = "default_minimize_to_tray")]
    pub minimize_to_tray: bool,
    /// 日志面板展开高度（像素）：拖动主窗口底部分隔条手工调整后持久化于此，
    /// 下次展开按该高度恢复。范围 180–640，越界由 UI 钳制。
    #[serde(default = "default_log_panel_height")]
    pub log_panel_height: u32,
    /// 日志区域可见性：false = 完全隐藏（默认；☰ 菜单「显示日志区域」打开），
    /// true = 显示底部状态栏 + 可拖拽高度的日志面板（☰ 菜单「隐藏日志区域」收起）。
    /// 与 v0.3.0 及以前「折叠成一条状态栏」的形态不同：关闭态不留任何底部残条。
    #[serde(default = "default_log_area_visible")]
    pub log_area_visible: bool,
    /// 客户端按键映射：本地规范键名 → 远端规范键名。
    /// Ctrl/Alt/Shift/Win 仍作为独立事件回传，因此可与映射键组成快捷键。
    #[serde(default)]
    pub keymap: BTreeMap<String, String>,
    /// 自动更新检查周期（小时）；0 = 仅手动检查（见《自动更新方案.md》）。
    #[serde(default = "default_update_interval_hours")]
    pub update_interval_hours: u32,
    /// 发现新版本后自动下载（仍需用户确认重启应用）。
    #[serde(default)]
    pub auto_download: bool,
    /// 更新通道：stable / beta（beta 制品线尚未开放，仅预留）。
    #[serde(default = "default_update_channel")]
    pub update_channel: String,
    /// 上次成功检查更新的 Unix  epoch 秒（0 = 从未检查；启动据此判定周期是否到期）。
    #[serde(default)]
    pub last_update_check: u64,
    /// 观看连接成功后的沉浸模式（v0.3.5）："windowed"（默认，常规窗口）/
    /// "fullscreen"（全屏）/ "borderless"（无边框窗口）。仅作「自动进入」默认值，
    /// 会话中仍可随时用 F11/ESC/☰ 菜单切换；切换不写回本字段。
    #[serde(default = "default_immersive_on_connect")]
    pub immersive_on_connect: String,
}

fn default_audio_enabled() -> bool {
    true
}
fn default_audio_volume() -> f32 {
    0.8
}
fn default_auto_discover() -> bool {
    true
}
fn default_single_instance() -> bool {
    true
}
fn default_jitter_ms() -> u32 {
    30
}
fn default_stream_width() -> u32 {
    1280
}
fn default_minimize_on_close() -> bool {
    true
}
fn default_minimize_to_tray() -> bool {
    true
}
fn default_log_panel_height() -> u32 {
    240
}
/// 日志区域默认**完全隐藏**（v0.3.1 起）：☰ 菜单「显示日志区域」按需打开。
/// 旧版（≤v0.3.0）折叠态会在底部留一条状态栏残条，用户反馈不可接受。
fn default_log_area_visible() -> bool {
    false
}
fn default_update_interval_hours() -> u32 {
    24
}
fn default_update_channel() -> String {
    "stable".into()
}
fn default_immersive_on_connect() -> String {
    "windowed".into()
}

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
            capture_backend: CaptureBackend::Cpu,
            gpu_adapter: 0,
            capture_monitor: 0,
            stream_width: default_stream_width(),
            stream_height: 0,
            bitrate_kbps: 0,
            minimize_on_close: default_minimize_on_close(),
            minimize_to_tray: default_minimize_to_tray(),
            log_panel_height: default_log_panel_height(),
            log_area_visible: default_log_area_visible(),
            keymap: BTreeMap::new(),
            update_interval_hours: default_update_interval_hours(),
            auto_download: false,
            update_channel: default_update_channel(),
            last_update_check: 0,
            immersive_on_connect: default_immersive_on_connect(),
        }
    }
}

impl Config {
    /// 配置文件路径：应用自身目录 `config.json`（v0.3.2 起统一由 paths 总闸解析，
    /// 严禁 %TEMP% / 用户主目录；旧 `~/.config/hermitix-twin/` 由启动迁移接管）。
    pub fn path() -> PathBuf {
        crate::paths::config_path()
    }

    /// 读取配置；文件不存在或损坏时安全回退默认值。
    /// 新路径缺失时回读旧版 `~/.config/hermitix-twin/config.json`
    /// （迁移兜底：启动时 `paths::migrate_legacy_files` 已尽力复制，这里兜底读）。
    pub fn load() -> Self {
        let path = Self::path();
        let text = std::fs::read_to_string(&path).or_else(|_| {
            std::fs::read_to_string(crate::paths::legacy_config_path())
        });
        match text {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_config_gets_safe_video_and_keymap_defaults() {
        let cfg: Config = serde_json::from_str(
            r#"{"device_name":"legacy","port":48010,"role":"Dual","fps":20,"jpeg_quality":72}"#,
        )
        .unwrap();
        assert_eq!(cfg.capture_backend, CaptureBackend::Cpu);
        assert_eq!(cfg.capture_monitor, 0);
        assert_eq!(cfg.stream_width, 1280);
        assert_eq!(cfg.stream_height, 0);
        assert_eq!(cfg.bitrate_kbps, 0);
        assert!(cfg.minimize_on_close);
        // 托盘最小化同样向后兼容：旧配置缺省即启用（关闭按钮最小化到通知区域）。
        assert!(cfg.minimize_to_tray);
        assert!(cfg.keymap.is_empty());
        // 日志面板高度同样向后兼容：旧配置缺省即取默认 240px（v0.2.9 起可拖拽持久化）。
        assert_eq!(cfg.log_panel_height, 240);
        // 日志区域可见性向后兼容：旧配置缺省 = 完全隐藏（v0.3.1 起 ☰ 菜单控制，
        // 不再默认折叠成底部残条）。
        assert!(!cfg.log_area_visible);
        // 自动更新字段同样向后兼容：旧配置文件缺省即取默认（每 24h/手动下载/stable）。
        assert_eq!(cfg.update_interval_hours, 24);
        assert!(!cfg.auto_download);
        assert_eq!(cfg.update_channel, "stable");
        assert_eq!(cfg.last_update_check, 0);
        // roundtrip 保持 last_update_check（设置页“上次检查”的数据源）。
        let mut cfg2 = cfg.clone();
        cfg2.last_update_check = 1_700_000_000;
        let json = serde_json::to_string(&cfg2).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.last_update_check, 1_700_000_000);
    }

    #[test]
    fn keymap_roundtrip_preserves_bindings() {
        let mut cfg = Config::default();
        cfg.keymap.insert("f1".into(), "ctrl".into());
        cfg.keymap.insert("f12".into(), "delete".into());
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.keymap.get("f12"), Some(&"delete".to_string()));
    }

    #[test]
    fn log_panel_height_roundtrip_preserves_dragged_size() {
        let mut cfg = Config::default();
        cfg.log_panel_height = 320;
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.log_panel_height, 320);
    }

    #[test]
    fn log_area_visibility_roundtrip_and_default_hidden() {
        // 默认完全隐藏：☰ 菜单打开前窗口底部没有任何日志残条。
        assert!(!Config::default().log_area_visible);
        let mut cfg = Config::default();
        cfg.log_area_visible = true;
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(decoded.log_area_visible);
    }
}
