//! Host 侧音频采集：WASAPI loopback（系统输出混音）。
//!
//! 关键手法（wasapi crate）：对**默认渲染设备**以 `Direction::Capture` 初始化，
//! crate 内部会置 `AUDCLNT_STREAMFLAGS_LOOPBACK`——无需手动 COM。
//! 轮询模式：`read_frame` 主动读，采集循环自行控制节奏（10ms/帧）。
//! 优先请求 48kHz 立体声 f32 + autoconvert（系统重采样）；不被支持时回退
//! mix 格式 + 软件线性重采样（convert::resample_linear）。

use crate::format::{DeviceFormat, AUDIO_FRAME_SAMPLES};
use hermitix_core::{HermitixError, Result};

#[cfg(windows)]
mod imp {
    // WAVE_FORMAT_IEEE_FLOAT / KSDATAFORMAT_SUBTYPE_IEEE_FLOAT 的 Data1（wasapi 未再导出该常量）。
    const SUBFORMAT_IEEE_FLOAT_DATA1: u32 = 0x0000_0003;
    /// WAVE_FORMAT_EXTENSIBLE。
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

    use super::{DeviceFormat, HermitixError, Result};
    use crate::convert::{f32_to_i16, CaptureConverter};
    use wasapi::{Direction, SampleType, StreamMode, WaveFormat};

    // 目标传输格式：48k 立体声 f32（autoconvert 让系统做重采样/声道混音）。
    const TARGET_RATE: usize = 48_000;
    const TARGET_CHANNELS: usize = 2;

    pub struct AudioCapturer {
        client: wasapi::AudioClient,
        capture: wasapi::AudioCaptureClient,
        device_format: DeviceFormat,
        bits_per_sample: usize,
        block_align: usize,
        converter: CaptureConverter,
        read_buf: Vec<u8>,
    }

    impl AudioCapturer {
        /// 打开系统 loopback 采集（默认渲染设备的输出混音）。
        pub fn new() -> Result<Self> {
            wasapi::initialize_mta()
                .ok()
                .map_err(|e| HermitixError::Media(format!("COM MTA 初始化失败: {e}")))?;
            let enumerator = wasapi::DeviceEnumerator::new()
                .map_err(|e| HermitixError::Media(format!("音频设备枚举失败: {e}")))?;
            // 渲染设备 + Capture 方向 = loopback（crate 内部置 LOOPBACK 流标志）。
            let device = enumerator
                .get_default_device(Direction::Render)
                .map_err(|e| HermitixError::Media(format!("无默认音频输出设备: {e}")))?;
            let mut client = device
                .get_iaudioclient()
                .map_err(|e| HermitixError::Media(format!("获取 IAudioClient 失败: {e}")))?;

            // 目标格式：48k 立体声 f32（EXTENSIBLE 容器 + IEEE_FLOAT 子格式）。
            let target = WaveFormat::new(
                32,
                32,
                SampleType::Float,
                TARGET_RATE,
                TARGET_CHANNELS,
                None,
            );
            // 共享模式 + autoconvert：IsFormatSupported 失败才回退 mix + 软件重采样；
            // 返回 Ok(Some(similar)) 时引擎会自动重采样到请求的 48k（质量优于软件线性插值）。
            let requested = client
                .is_supported(&target, wasapi::ShareMode::Shared)
                .is_ok();
            let (wave_fmt, autoconvert, device_format) = if requested {
                (
                    target,
                    true,
                    DeviceFormat {
                        sample_rate: 48_000,
                        channels: 2,
                        float: true,
                    },
                )
            } else {
                // 回退：mix 格式（不开 autoconvert，软件重采样/声道适配）。
                let mix = client
                    .get_mixformat()
                    .map_err(|e| HermitixError::Media(format!("读取 mix 格式失败: {e}")))?;
                let fmt = DeviceFormat {
                    sample_rate: mix.wave_fmt.Format.nSamplesPerSec,
                    channels: mix.wave_fmt.Format.nChannels as usize,
                    float: is_float_format(&mix),
                };
                (mix, false, fmt)
            };
            client
                .initialize_client(
                    &wave_fmt,
                    Direction::Capture,
                    StreamMode::PollingShared {
                        autoconvert,
                        buffer_duration_hns: 1_000_000, // 1s 环形缓冲，防溢出
                    },
                    None,
                )
                .map_err(|e| HermitixError::Media(format!("loopback 客户端初始化失败: {e}")))?;
            let block_align = wave_fmt.wave_fmt.Format.nBlockAlign as usize;
            let buffer_frames = client
                .get_buffer_size()
                .map_err(|e| HermitixError::Media(format!("获取缓冲尺寸失败: {e}")))?
                as usize;
            let capture = client
                .get_audiocaptureclient()
                .map_err(|e| HermitixError::Media(format!("获取采集客户端失败: {e}")))?;
            client
                .start_stream()
                .map_err(|e| HermitixError::Media(format!("启动采集流失败: {e}")))?;
            tracing::info!(
                "音频采集就绪：loopback {}Hz {}ch (autoconvert={})",
                device_format.sample_rate,
                device_format.channels,
                autoconvert
            );
            Ok(Self {
                client,
                capture,
                device_format,
                bits_per_sample: wave_fmt.wave_fmt.Format.wBitsPerSample as usize,
                block_align: block_align.max(1),
                converter: CaptureConverter::new(device_format.sample_rate, device_format.channels),
                // 预分配：缓冲帧 + 余量（padding 可能超过 get_buffer_size）。
                read_buf: vec![0u8; buffer_frames * block_align + 4096],
            })
        }

        /// 读一帧 10ms PCM（960 样本立体声 i16，交错）。
        /// 返回 `Ok(None)` = 当前无可用数据（设备静默或未到周期），调用方应短暂等待。
        pub fn read_frame(&mut self) -> Result<Option<Vec<i16>>> {
            let padding = self
                .client
                .get_current_padding()
                .map_err(|e| HermitixError::Media(format!("读取待收帧数失败: {e}")))?;
            if padding == 0 {
                return Ok(None);
            }
            let bytes_needed = padding as usize * self.block_align;
            if bytes_needed > self.read_buf.len() {
                self.read_buf.resize(bytes_needed, 0);
            }
            let (frames_read, info) = self
                .capture
                .read_from_device(&mut self.read_buf[..bytes_needed])
                .map_err(|e| HermitixError::Media(format!("读取音频数据失败: {e}")))?;
            if frames_read == 0 || info.flags.silent {
                return Ok(None); // 设备静默（无应用在发声）
            }
            let data = &self.read_buf[..frames_read as usize * self.block_align];
            let f32_samples: Vec<f32> = if self.device_format.float {
                // autoconvert 路径：设备已给出 f32（32bit 容器）。
                data.chunks_exact(4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect()
            } else {
                // 回退路径：按容器位深取整型样本再归一化。
                match self.bits_per_sample {
                    16 => data
                        .chunks_exact(2)
                        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
                        .collect(),
                    24 => data
                        .chunks_exact(3)
                        .map(|b| {
                            let v =
                                (b[0] as i32) | ((b[1] as i32) << 8) | ((b[2] as i8 as i32) << 16);
                            v as f32 / 8_388_608.0
                        })
                        .collect(),
                    _ => data
                        .chunks_exact(4)
                        .map(|b| {
                            i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0
                        })
                        .collect(),
                }
            };
            let frames = self.converter.push(&f32_samples);
            match frames.into_iter().next() {
                Some(f) => Ok(Some(f32_to_i16(&f))),
                None => Ok(None),
            }
        }

        /// 设备实际格式（日志/诊断）。
        pub fn device_format(&self) -> DeviceFormat {
            self.device_format
        }
    }

    /// 判断 WAVEFORMATEX/EXTENSIBLE 是否为 IEEE float 采样。
    fn is_float_format(fmt: &WaveFormat) -> bool {
        let tag = fmt.wave_fmt.Format.wFormatTag;
        if tag == 3 {
            return true; // WAVE_FORMAT_IEEE_FLOAT
        }
        if tag == WAVE_FORMAT_EXTENSIBLE {
            // SubFormat GUID 的 Data1 == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT (3)。
            return fmt.wave_fmt.SubFormat.data1 == SUBFORMAT_IEEE_FLOAT_DATA1;
        }
        false
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{DeviceFormat, HermitixError, Result};

    pub struct AudioCapturer;

    impl AudioCapturer {
        pub fn new() -> Result<Self> {
            Err(HermitixError::Media(
                "音频采集仅支持 Windows（WASAPI）".into(),
            ))
        }
        pub fn read_frame(&mut self) -> Result<Option<Vec<i16>>> {
            Err(HermitixError::Media(
                "音频采集仅支持 Windows（WASAPI）".into(),
            ))
        }
        pub fn device_format(&self) -> DeviceFormat {
            DeviceFormat {
                sample_rate: 0,
                channels: 0,
                float: false,
            }
        }
    }
}

pub use imp::AudioCapturer;

/// 帧长度不匹配时的调试辅助（单测/回归用）。
#[allow(dead_code)]
pub fn check_frame_len(samples: &[i16]) -> bool {
    samples.len() == AUDIO_FRAME_SAMPLES
}
