//! PCM 转换（纯函数，全部可测）：
//! - f32 交错采样 → i16（钳位）
//! - 线性重采样（设备采样率 ≠ 48kHz 时的回退路径）
//! - `FrameFramer`：任意长度输入切成 960 样本定长帧

use crate::format::AUDIO_FRAME_SAMPLES;

/// f32 [-1,1] → i16（钳位；NaN 视作 0）。
pub fn f32_to_i16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&s| {
            if !(s.is_finite()) {
                0
            } else if s >= 1.0 {
                i16::MAX
            } else if s <= -1.0 {
                i16::MIN
            } else {
                (s * 32768.0) as i16
            }
        })
        .collect()
}

/// i16 → f32（播放增益前的规范化）。
pub fn i16_to_f32(samples: &[i16]) -> Vec<f32> {
    samples.iter().map(|&s| s as f32 / 32768.0).collect()
}

/// 线性重采样（交错多声道，逐声道独立插值）。
/// 原型级质量（无抗混叠滤波），仅用于设备 mix 格式非 48kHz 的回退路径；
/// WASAPI autoconvert 可用时优先走系统重采样，本函数不介入。
pub fn resample_linear(input: &[f32], channels: usize, from_rate: u32, to_rate: u32) -> Vec<f32> {
    if channels == 0 || from_rate == 0 || to_rate == 0 || from_rate == to_rate {
        return input.to_vec();
    }
    let in_frames = input.len() / channels;
    if in_frames == 0 {
        return Vec::new();
    }
    let expected = (in_frames as u64 * to_rate as u64 / from_rate as u64) as usize;
    let mut out = Vec::with_capacity(expected * channels);
    for f in 0..expected {
        // 输出帧 f 对应输入位置 pos（浮点），线性插值。
        let pos = f as f64 * from_rate as f64 / to_rate as f64;
        let i0 = pos.floor() as usize;
        let i1 = (i0 + 1).min(in_frames - 1);
        let frac = (pos - i0 as f64) as f32;
        for c in 0..channels {
            let a = input[i0 * channels + c];
            let b = input[i1 * channels + c];
            out.push(a + (b - a) * frac);
        }
    }
    out
}

/// 定长帧切分器：把任意长度的 f32 输入累积成 `AUDIO_FRAME_SAMPLES` 定长帧。
/// 输出仍是 f32（声道转换/增益在 player/capture 侧按需处理）。
pub struct FrameFramer {
    buf: Vec<f32>,
}

impl FrameFramer {
    pub fn new() -> Self {
        Self {
            buf: Vec::with_capacity(AUDIO_FRAME_SAMPLES * 2),
        }
    }

    /// 推入一段采样；返回所有已凑满的定长帧。
    pub fn push(&mut self, input: &[f32]) -> Vec<Vec<f32>> {
        self.buf.extend_from_slice(input);
        let mut frames = Vec::new();
        while self.buf.len() >= AUDIO_FRAME_SAMPLES {
            let rest = self.buf.split_off(AUDIO_FRAME_SAMPLES);
            frames.push(std::mem::replace(&mut self.buf, rest));
        }
        frames
    }

    /// 残留采样数（不足一帧；flush 时应丢弃或补零由调用方决定）。
    pub fn pending(&self) -> usize {
        self.buf.len()
    }
}

impl Default for FrameFramer {
    fn default() -> Self {
        Self::new()
    }
}

/// 便携设备格式转换链：f32 输入 → （重采样到 48k）→ （声道适配）→ 定长帧。
pub struct CaptureConverter {
    framer: FrameFramer,
    device_rate: u32,
    device_channels: usize,
}

impl CaptureConverter {
    pub fn new(device_rate: u32, device_channels: usize) -> Self {
        Self {
            framer: FrameFramer::new(),
            device_rate,
            device_channels,
        }
    }

    /// 推入设备原始 f32（设备格式），输出 48k 立体声定长帧。
    pub fn push(&mut self, input: &[f32]) -> Vec<Vec<f32>> {
        let resampled = resample_linear(input, self.device_channels, self.device_rate, 48_000);
        let adapted = self.adapt_channels(&resampled);
        self.framer.push(&adapted)
    }

    /// 声道适配：单声道 → 立体声（复制）；>2 声道取前两。
    fn adapt_channels(&self, input: &[f32]) -> Vec<f32> {
        match self.device_channels {
            0 => Vec::new(),
            1 => {
                let mut out = Vec::with_capacity(input.len() * 2);
                for &s in input {
                    out.push(s);
                    out.push(s);
                }
                out
            }
            2 => input.to_vec(),
            n => input.chunks_exact(n).flat_map(|f| [f[0], f[1]]).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f32_i16_clamping() {
        assert_eq!(f32_to_i16(&[0.0]), vec![0]);
        assert_eq!(f32_to_i16(&[1.0]), vec![i16::MAX]);
        assert_eq!(f32_to_i16(&[-1.0]), vec![i16::MIN]);
        assert_eq!(
            f32_to_i16(&[2.0, -3.0, f32::NAN]),
            vec![i16::MAX, i16::MIN, 0]
        );
        assert_eq!(f32_to_i16(&[0.5]), vec![16384]);
    }

    #[test]
    fn i16_f32_roundtrip_close() {
        let orig: Vec<i16> = (0..100).map(|i| (i * 300 - 15000) as i16).collect();
        let back = f32_to_i16(&i16_to_f32(&orig));
        for (a, b) in orig.iter().zip(back.iter()) {
            assert!((a - b).abs() <= 1, "{a} vs {b}");
        }
    }

    #[test]
    fn resample_same_rate_passthrough() {
        let input: Vec<f32> = (0..480).map(|i| i as f32 / 480.0).collect();
        assert_eq!(resample_linear(&input, 2, 48_000, 48_000), input);
    }

    #[test]
    fn resample_44100_to_48000_length() {
        let input = vec![0.5f32; 4410 * 2]; // 100ms @44.1k 立体声
        let out = resample_linear(&input, 2, 44_100, 48_000);
        // 100ms @48k = 4800 帧。
        assert_eq!(out.len(), 4800 * 2);
    }

    #[test]
    fn framer_splits_and_carries_remainder() {
        let mut f = FrameFramer::new();
        let input = vec![0.25f32; AUDIO_FRAME_SAMPLES * 2 + 100];
        let frames = f.push(&input);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].len(), AUDIO_FRAME_SAMPLES);
        assert_eq!(f.pending(), 100);
        // 补齐剩余后应再出一帧。
        let frames2 = f.push(&vec![0.5; AUDIO_FRAME_SAMPLES - 100]);
        assert_eq!(frames2.len(), 1);
        assert_eq!(f.pending(), 0);
    }

    #[test]
    fn capture_converter_mono_to_stereo() {
        let mut c = CaptureConverter::new(48_000, 1);
        // 单声道 10ms = 480 样本（48kHz）；复制为立体声 = 960 交错样本 = 1 个传输帧。
        let frames = c.push(&vec![0.5; AUDIO_FRAME_SAMPLES / 2]);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].len(), AUDIO_FRAME_SAMPLES);
        assert!(frames[0].iter().all(|&s| s == 0.5));
        // 480 单声道样本的 20ms 输入应得 2 帧。
        let frames2 = c.push(&vec![0.5; AUDIO_FRAME_SAMPLES]);
        assert_eq!(frames2.len(), 2);
    }

    #[test]
    fn capture_converter_resamples_and_channels() {
        let mut c = CaptureConverter::new(44_100, 2);
        // 100ms @44.1k 立体声 = 4410 帧 → 48k = 4800 帧 = 9600 交错样本 = 10 个传输帧。
        let frames = c.push(&vec![0.0; 4410 * 2]);
        assert_eq!(frames.len(), 10);
        assert_eq!(frames.iter().map(|f| f.len()).sum::<usize>(), 4800 * 2);
    }
}
