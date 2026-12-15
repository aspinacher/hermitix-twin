//! 视频/流状态与句柄类型（规则 22 从 types.rs 拆出）。
//!
//! 与「会话运行时状态」是不同关注点：这里只放看门狗判定、流统计快照、
//! 视频参数与显示/指令句柄别名，供 UI 与运行时共享。
//! 公开路径经 `runtime` 的 re-export 不变，调用方无需改 import。

use super::types::*;

/// 客户端视频看门狗：区分“从未出首帧”和“播放中断”，避免观看页无限等待。
/// `first_frame_grace` 为首帧宽限（常规 10s；主机桌面不可见的登录窗口放宽，
/// 见 GUIDE_FIRST_FRAME_GRACE）——两者都有界，超限同样拆会话。
pub(crate) fn video_stall_reason(
    started: Instant,
    last_decoded: Option<Instant>,
    now: Instant,
    first_frame_grace: Duration,
) -> Option<String> {
    match last_decoded {
        None if now.duration_since(started) >= first_frame_grace => Some(format!(
            "已连接但 {} 秒未收到可解码的首帧。请查看主机页的采集/编码状态；本次会话已退出，可修复后重连",
            first_frame_grace.as_secs()
        )),
        Some(last) if now.duration_since(last) >= FRAME_GAP_TIMEOUT => {
            Some("视频流已中断超过 12 秒。请检查网络或主机采集状态后重新连接".into())
        }
        _ => None,
    }
}

/// 每秒流统计快照：Host 填推送侧字段，Client 填接收侧 + 音频字段。
#[derive(Debug, Clone, Default)]
pub struct StreamStats {
    /// true = Host 推送侧；false = Client 接收侧。
    pub host: bool,
    /// 每秒编码（Host）/ 渲染（Client）帧数。
    pub fps: f64,
    /// 每秒视频码率（Mbps）。
    pub mbps: f64,
    /// 每秒分片数。
    pub chunks: u64,
    /// Client：每秒检出丢帧数（frame_id 跳变）。
    pub lost: u64,
    /// Client：音频抖动缓冲水位（ms）。
    pub audio_ms: u32,
    /// Client：音频欠载累计次数。
    pub underruns: u64,
    /// Host：当前生效编码器名（R4「当前生效编码器」实况上报；Client 恒空）。
    pub encoder: String,
    /// Host：采集显示器 HDR 桌面实况（R1 P1「HDR 桌面」设置页实况行，
    /// 每秒重探；Client 恒空）。
    pub hdr: String,
}

/// 主机采集/编码设置。整个快照替换，避免分辨率与码率热更新时读到半套参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoSettings {
    pub capture_backend: CaptureBackend,
    /// 主机视频编码器档位（R4）：JpegSw 时主机固定走 CPU 全软链（GPU 管线不适用）。
    pub video_encoder: VideoEncoderChoice,
    /// 主机推流显示模式（R6 P1）：PrimaryOnly 恒推主屏；SecondaryOnly 用 monitor_index。
    pub screen_mode: ScreenMode,
    /// 主机侧 HDR 策略（`host_display.profile.hdr`，R5）：Auto 跟随源 / Sdr 强制 SDR /
    /// Hdr 强制 HDR（源不支持则回落并告知）。
    ///
    /// 这是**主机自己**的策略；客户端的请求另由握手携带，二者在
    /// `resolve_hdr_decision` 里求交。
    pub hdr_mode: HdrMode,
    pub gpu_adapter: u32,
    /// 捕获显示器索引（0 = 第一块，通常为主显示器；CPU/DXGI 输出共用语义）。
    pub monitor_index: u32,
    pub stream_width: u32,
    pub stream_height: u32,
    pub fps: u32,
    pub quality: u8,
    pub bitrate_kbps: u32,
    /// 采集来源：空 = 整屏（当前输入桌面，默认）；非空 = 只推标题含该关键字的窗口。
    /// 找不到该窗口时落回整屏并如实告警（不静默给黑屏）。
    pub capture_window: String,
    /// GOP 关键帧间隔（秒）：0 = 每帧 IDR，1（默认）= 约 1 秒，2 = 约 2 秒。
    /// 换算帧数 = 秒 × fps（keyframe_interval_frames）；JPEG 回退不适用。
    pub keyframe_secs: u32,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            capture_backend: CaptureBackend::Cpu,
            video_encoder: VideoEncoderChoice::Auto,
            screen_mode: ScreenMode::PrimaryOnly,
            hdr_mode: HdrMode::Auto,
            gpu_adapter: 0,
            monitor_index: 0,
            stream_width: 0,
            stream_height: 0,
            fps: consts::DEFAULT_FPS,
            quality: consts::DEFAULT_JPEG_QUALITY,
            bitrate_kbps: 0,
            capture_window: String::new(),
            keyframe_secs: consts::DEFAULT_KEYFRAME_SECS,
        }
    }
}

impl From<&Config> for VideoSettings {
    fn from(cfg: &Config) -> Self {
        Self {
            capture_backend: cfg.capture_backend,
            video_encoder: cfg.video_encoder,
            screen_mode: cfg.screen_mode,
            hdr_mode: cfg.host_display.profile.hdr,
            gpu_adapter: cfg.gpu_adapter,
            monitor_index: cfg.capture_monitor,
            stream_width: cfg.stream_width,
            stream_height: cfg.stream_height,
            fps: cfg.fps,
            quality: cfg.jpeg_quality,
            bitrate_kbps: cfg.bitrate_kbps,
            capture_window: cfg.capture_window.clone(),
            keyframe_secs: cfg.keyframe_secs,
        }
    }
}

/// UI 侧发送输入事件的共享句柄。
pub type InputHandle = Arc<Mutex<Option<SecureInputSender>>>;
