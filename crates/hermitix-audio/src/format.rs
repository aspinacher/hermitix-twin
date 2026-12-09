//! 音频传输格式：统一 48kHz / 立体声 / i16 PCM / 10ms 定长帧。
//!
//! 选型理由：
//! - 48000 Hz 立体声 i16：10ms 帧 = 960 样本（1920 字节），码率 1.536 Mbps，
//!   LAN 内与视频（H.264 ~2-8Mbps）共存无压力；i16 无浮点跨端语义差异。
//! - 10ms 定长：对齐 WASAPI 共享模式默认周期（10ms），分帧/抖动缓冲/播放
//!   节奏全部同频，避免重采样引入的延迟抖动。

/// 传输采样率。
pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
/// 传输声道数（立体声；单声道上行时由 Framer 复制）。
pub const AUDIO_CHANNELS: usize = 2;
/// 单帧时长（毫秒）。
pub const AUDIO_FRAME_MS: u32 = 10;
/// 单帧样本数（交错 i16，含全部声道）：480 × 2 = 960。
pub const AUDIO_FRAME_SAMPLES: usize =
    (AUDIO_SAMPLE_RATE as usize / 1000 * AUDIO_FRAME_MS as usize) * AUDIO_CHANNELS;
/// 单帧字节数（i16 LE 交错）：960 × 2 = 1920。
pub const AUDIO_FRAME_BYTES: usize = AUDIO_FRAME_SAMPLES * 2;

/// 设备侧格式描述（采集/播放设备实际 mix 格式）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceFormat {
    pub sample_rate: u32,
    pub channels: usize,
    /// 32 位浮点采样（WASAPI 共享模式 mix 格式通常是 f32）。
    pub float: bool,
}

/// i16 PCM 帧（交错 LE）与字节切片的互转（零拷贝由调用方保证对齐时用）。
pub fn frame_from_bytes(data: &[u8]) -> Vec<i16> {
    data.chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

/// i16 帧 → LE 字节（发送前序列化）。
pub fn frame_to_bytes(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// 单声道帧提升为立体声（设备为单声道时用，保持能量不增）。
pub fn mono_to_stereo(mono: &[i16]) -> Vec<i16> {
    let mut out = Vec::with_capacity(mono.len() * 2);
    for &s in mono {
        out.push(s);
        out.push(s);
    }
    out
}

/// 立体声帧降混为单声道（取 L/R 均值，防溢出用 i32 中间值）。
pub fn stereo_to_mono(stereo: &[i16]) -> Vec<i16> {
    stereo
        .chunks_exact(2)
        .map(|pair| ((pair[0] as i32 + pair[1] as i32) / 2) as i16)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_constants_match_design() {
        assert_eq!(AUDIO_FRAME_MS, 10);
        assert_eq!(AUDIO_FRAME_SAMPLES, 960);
        assert_eq!(AUDIO_FRAME_BYTES, 1920);
    }

    #[test]
    fn bytes_roundtrip() {
        let samples: Vec<i16> = (0..AUDIO_FRAME_SAMPLES as i32)
            .map(|i| (i * 37 % 30000 - 15000) as i16)
            .collect();
        let bytes = frame_to_bytes(&samples);
        assert_eq!(bytes.len(), AUDIO_FRAME_BYTES);
        assert_eq!(frame_from_bytes(&bytes), samples);
    }

    #[test]
    fn mono_stereo_roundtrip() {
        let mono: Vec<i16> = (0..480).map(|i| (i % 100) as i16 - 50).collect();
        let stereo = mono_to_stereo(&mono);
        assert_eq!(stereo.len(), 960);
        assert_eq!(stereo_to_mono(&stereo), mono);
    }
}
