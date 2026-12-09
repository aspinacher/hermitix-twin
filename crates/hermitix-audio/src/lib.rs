//! # hermitix-audio
//!
//! Hermitix Twin 音频子系统，四层职责：
//!
//! - [`format`]：传输格式约定（48kHz 立体声 i16、10ms 定长帧）与字节换算；
//! - [`convert`]：设备格式 → 传输格式的重采样/声道适配/切帧，及 i16↔f32 换算；
//! - [`capture`]：Host 侧采集（Windows WASAPI loopback，系统输出混音）；
//! - [`player`]：Client 侧播放（Windows WASAPI 渲染默认输出设备）；
//! - [`jitter`]：音频抖动缓冲（seq 索引 + 预填充 + 欠载/晚到统计）。
//!
//! 传输格式与视频帧同构：定长、带序号、可预计码率（960 样本 × 2 声道 × 16bit
//! × 100 帧/秒 = 1.536 Mbps），便于与视频共享单端口加密通道（stream=2）。
//!
//! 采集/播放目前为 Windows-only（WASAPI），非 Windows 平台返回
//! [`HermitixError::Media`]；格式/转换/抖动缓冲为纯 Rust、全平台可用、全量单测覆盖。

pub mod capture;
pub mod convert;
pub mod format;
pub mod jitter;
pub mod player;

pub use capture::AudioCapturer;
pub use jitter::{AudioFrame, AudioJitterBuffer, JitterStats};
pub use player::AudioPlayer;

pub use format::{
    frame_from_bytes, frame_to_bytes, DeviceFormat, AUDIO_CHANNELS, AUDIO_FRAME_BYTES,
    AUDIO_FRAME_MS, AUDIO_FRAME_SAMPLES, AUDIO_SAMPLE_RATE,
};
