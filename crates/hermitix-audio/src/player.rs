//! Client 侧音频播放：WASAPI 共享模式渲染默认输出设备。
//!
//! 轮询模式：`write_frame` 主动写，播放循环自行控制节奏（10ms/帧）。
//! 目标格式：48kHz 立体声 f32 + autoconvert（系统负责重采样/声道适配）。
//! 欠载时写静音而非跳过，保持设备时钟连续，避免可闻的爆音。

// 两个格式常量仅 Windows 渲染实现使用（D8：非 Windows 交叉检查的
// unused imports 警告来源）——门控到实际使用的 cfg 分支，行为零变化。
#[cfg(windows)]
use crate::format::{AUDIO_FRAME_SAMPLES, AUDIO_SAMPLE_RATE};
use hermitix_core::{HermitixError, Result};

#[cfg(windows)]
mod imp {
    use super::{HermitixError, Result, AUDIO_FRAME_SAMPLES, AUDIO_SAMPLE_RATE};
    use wasapi::{Direction, SampleType, StreamMode, WaveFormat};

    // 50ms 设备缓冲：兼顾抗抖动与低延迟。
    const RENDER_BUFFER_HNS: i64 = 500_000;

    pub struct AudioPlayer {
        client: wasapi::AudioClient,
        render: wasapi::AudioRenderClient,
        block_align: usize,
        frames_written: u64,
        frames_dropped: u64,
    }

    impl AudioPlayer {
        /// 打开默认输出设备并按传输格式初始化（48k 立体声 f32）。
        pub fn new() -> Result<Self> {
            wasapi::initialize_mta()
                .ok()
                .map_err(|e| HermitixError::Media(format!("COM MTA 初始化失败: {e}")))?;
            let enumerator = wasapi::DeviceEnumerator::new()
                .map_err(|e| HermitixError::Media(format!("音频设备枚举失败: {e}")))?;
            let device = enumerator
                .get_default_device(Direction::Render)
                .map_err(|e| HermitixError::Media(format!("无默认音频输出设备: {e}")))?;
            let mut client = device
                .get_iaudioclient()
                .map_err(|e| HermitixError::Media(format!("获取 IAudioClient 失败: {e}")))?;
            let wave_fmt = WaveFormat::new(
                32,
                32,
                SampleType::Float,
                AUDIO_SAMPLE_RATE as usize,
                2,
                None,
            );
            // 共享模式 + autoconvert：IsFormatSupported 返回近似格式时音频引擎
            // 会自动重采样到请求格式（MSDN 规定的转换行为），仅 Err 为致命。
            if let Ok(Some(similar)) = client.is_supported(&wave_fmt, wasapi::ShareMode::Shared) {
                // packed 结构体：先复制字段值再格式化（避免未对齐引用）。
                let sr = similar.wave_fmt.Format.nSamplesPerSec;
                let ch = similar.wave_fmt.Format.nChannels;
                tracing::info!(
                    "设备不支持 48kHz 浮点原样渲染，引擎将自动转换（近似：{}Hz {}ch）",
                    sr,
                    ch
                );
            }
            client
                .initialize_client(
                    &wave_fmt,
                    Direction::Render,
                    StreamMode::PollingShared {
                        autoconvert: true,
                        buffer_duration_hns: RENDER_BUFFER_HNS,
                    },
                    None,
                )
                .map_err(|e| HermitixError::Media(format!("渲染客户端初始化失败: {e}")))?;
            let block_align = wave_fmt.wave_fmt.Format.nBlockAlign as usize;
            let render = client
                .get_audiorenderclient()
                .map_err(|e| HermitixError::Media(format!("获取渲染客户端失败: {e}")))?;
            client
                .start_stream()
                .map_err(|e| HermitixError::Media(format!("启动播放流失败: {e}")))?;
            tracing::info!("音频播放就绪：默认输出设备 48000Hz 2ch");
            Ok(Self {
                client,
                render,
                block_align: block_align.max(1),
                frames_written: 0,
                frames_dropped: 0,
            })
        }

        /// 写一帧 10ms PCM（960 交错 i16 = 480 立体声帧），`gain` 为线性音量（0.0–1.0+，钳位）。
        /// 返回实际写出的立体声帧数；设备暂无空间时丢弃该帧（上层抖动缓冲负责平滑）。
        pub fn write_frame(&mut self, samples: &[i16], gain: f32) -> Result<usize> {
            debug_assert_eq!(samples.len(), AUDIO_FRAME_SAMPLES);
            let available = self
                .client
                .get_available_space_in_frames()
                .map_err(|e| HermitixError::Media(format!("查询可用空间失败: {e}")))?
                as usize;
            let frames_total = samples.len() / 2;
            let frames = frames_total.min(available);
            if frames == 0 {
                self.frames_dropped += frames_total as u64;
                return Ok(0);
            }
            let gain = gain.max(0.0);
            let mut bytes: Vec<u8> = Vec::with_capacity(frames * self.block_align);
            for &s in &samples[..frames * 2] {
                let v = (s as f32 / 32768.0) * gain;
                bytes.extend_from_slice(&v.clamp(-1.0, 1.0).to_le_bytes());
            }
            self.render
                .write_to_device(&bytes, None)
                .map_err(|e| HermitixError::Media(format!("写入音频数据失败: {e}")))?;
            self.frames_written += frames as u64;
            self.frames_dropped += (frames_total - frames) as u64;
            Ok(frames)
        }

        /// 设备缓冲中尚未播放的毫秒数（诊断/水位显示）。
        pub fn buffer_ms(&self) -> u32 {
            let padding = self.client.get_current_padding().ok().unwrap_or(0);
            padding * 1000 / AUDIO_SAMPLE_RATE
        }

        /// 累计写入/丢弃帧数（统计用）。
        pub fn stats(&self) -> (u64, u64) {
            (self.frames_written, self.frames_dropped)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{HermitixError, Result};

    pub struct AudioPlayer;

    impl AudioPlayer {
        pub fn new() -> Result<Self> {
            Err(HermitixError::Media(
                "音频播放仅支持 Windows（WASAPI）".into(),
            ))
        }
        pub fn write_frame(&mut self, _samples: &[i16], _gain: f32) -> Result<usize> {
            Err(HermitixError::Media(
                "音频播放仅支持 Windows（WASAPI）".into(),
            ))
        }
        pub fn buffer_ms(&self) -> u32 {
            0
        }
        pub fn stats(&self) -> (u64, u64) {
            (0, 0)
        }
    }
}

pub use imp::AudioPlayer;
