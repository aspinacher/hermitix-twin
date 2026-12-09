//! 音频子系统的真实 WASAPI 回环验证（手动运行，不在 CI 自动跑）。
//!
//! 流程：起播线程向默认输出设备写 440Hz 正弦（低增益 0.15）1 秒，
//! 主线程同时用 loopback 采集 1.5 秒；对每个采集帧抽取左声道做
//! Goertzel 单频点能量检测，若播放窗口内检测到显著 440Hz 能量即通过。
//! 播放节奏按设备缓冲水位自适应 pacing，避免写溢丢弃与欠载断音。
//!
//! 运行：`cargo run -p hermitix-audio --example audio_roundtrip`

use hermitix_audio::player::AudioPlayer;
use hermitix_audio::{AudioCapturer, AUDIO_FRAME_SAMPLES};
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const TONE_HZ: f64 = 440.0;
const TONE_GAIN: f32 = 0.15;
const TONE_SECS: f64 = 1.0;
const CAPTURE_SECS: f64 = 1.5;
const PLAY_START_DELAY: Duration = Duration::from_millis(200); // 先采集再起播
const TARGET_BUFFER_MS: u32 = 30; // 播放 pacing 目标水位

/// Goertzel 单频点能量幅值（输入须为**单声道**样本；i16 满幅归一化）。
fn goertzel_mag(mono: &[i16], freq_hz: f64, sample_rate: f64) -> f64 {
    let n = mono.len() as f64;
    let omega = 2.0 * PI * freq_hz / sample_rate;
    let coeff = 2.0 * omega.cos();
    let mut s1 = 0.0;
    let mut s2 = 0.0;
    for &s in mono {
        let x = s as f64 / 32768.0;
        let s0 = x + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let power = (s1 * s1 + s2 * s2 - coeff * s1 * s2) / (n * n / 2.0);
    power.max(0.0).sqrt()
}

fn main() {
    println!("== hermitix-audio WASAPI 回环验证 ==\n");

    // 1. 打开采集（loopback = 默认渲染设备的输出混音）。
    let mut capturer = match AudioCapturer::new() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("打开 loopback 采集失败（无音频设备？）：{e}");
            std::process::exit(1);
        }
    };
    let fmt = capturer.device_format();
    println!(
        "[采集] 设备格式：{}Hz {}ch float={}",
        fmt.sample_rate, fmt.channels, fmt.float
    );

    // 2. 播放线程：延迟 PLAY_START_DELAY 后写 1 秒正弦，按水位 pacing。
    let playing = Arc::new(AtomicBool::new(false));
    let player_handle = {
        let playing = Arc::clone(&playing);
        thread::spawn(move || {
            let mut player = match AudioPlayer::new() {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("打开播放设备失败：{e}");
                    return;
                }
            };
            thread::sleep(PLAY_START_DELAY);
            playing.store(true, Ordering::SeqCst);
            // 传输帧 = 960 交错 i16（480 立体声帧 = 10ms）。
            let stereo_per_frame = AUDIO_FRAME_SAMPLES / 2;
            let frames_total = (48000.0 * TONE_SECS) as usize / stereo_per_frame;
            let mut written = 0usize;
            let mut dropped = 0usize;
            for i in 0..frames_total {
                let mut frame = vec![0i16; AUDIO_FRAME_SAMPLES];
                for (j, s) in frame.iter_mut().enumerate() {
                    let t = (i * stereo_per_frame + j / 2) as f64 / 48000.0;
                    *s = ((2.0 * PI * TONE_HZ * t).sin() * TONE_GAIN as f64 * 32767.0) as i16;
                }
                match player.write_frame(&frame, 1.0) {
                    Ok(0) => dropped += 1,
                    Ok(_) => written += 1,
                    Err(e) => {
                        eprintln!("写播放数据失败：{e}");
                        return;
                    }
                }
                // pacing：水位高于目标则等待到目标附近，否则立即写下一帧。
                let buf = player.buffer_ms();
                if buf > TARGET_BUFFER_MS {
                    thread::sleep(Duration::from_millis((buf - TARGET_BUFFER_MS) as u64));
                }
            }
            let (total_w, total_d) = player.stats();
            playing.store(false, Ordering::SeqCst);
            println!(
                "[播放] 本轮写入 {} 帧 / 丢弃 {} 帧；累计写入 {} / 累计丢弃 {}",
                written, dropped, total_w, total_d
            );
        })
    };

    // 3. 主循环采集 1.5s：记录帧数、RMS、起播前本底与播放窗口内的 440Hz 能量。
    let deadline = Instant::now() + Duration::from_secs_f64(CAPTURE_SECS);
    let mut frames_captured = 0usize;
    let mut frames_silent = 0usize;
    let mut peak_tone = 0.0f64;
    let mut peak_floor = 0.0f64;
    let mut peak_rms = 0.0f64;
    let mut play_started = false;
    while Instant::now() < deadline {
        match capturer.read_frame() {
            Ok(Some(frame)) => {
                frames_captured += 1;
                let rms = (frame
                    .iter()
                    .map(|&s| (s as f64 / 32768.0).powi(2))
                    .sum::<f64>()
                    / frame.len() as f64)
                    .sqrt();
                peak_rms = peak_rms.max(rms);
                // 交错立体声数据须先抽单声道（L 声道）再分析，否则等效频率减半。
                let mono: Vec<i16> = frame.iter().step_by(2).copied().collect();
                let mag = goertzel_mag(&mono, TONE_HZ, 48000.0);
                if playing.load(Ordering::SeqCst) {
                    play_started = true;
                    peak_tone = peak_tone.max(mag);
                } else if !play_started {
                    peak_floor = peak_floor.max(mag);
                }
            }
            Ok(None) => frames_silent += 1,
            Err(e) => eprintln!("采集失败：{e}"),
        }
        // loopback padding 周期约 10ms；过快轮询只会拿到 None。
        thread::sleep(Duration::from_millis(5));
    }
    let _ = player_handle.join();

    println!(
        "\n[采集] 有效帧 {}，静默/空读取 {}",
        frames_captured, frames_silent
    );
    println!(
        "[采集] 峰值 RMS {:.4}｜起播前 440Hz 本底 {:.4}｜播放窗口内 440Hz 能量 {:.4}",
        peak_rms, peak_floor, peak_tone
    );
    // 判定：播放窗口内 440Hz 能量显著高于起播前本底（10 倍 ≈ 20dB）且 RMS 可感知。
    let ok = peak_tone > 0.01 && peak_tone > peak_floor * 10.0 && peak_rms > 0.005;
    println!(
        "\n{}",
        if ok {
            "音频回环验证通过 ✓（loopback 捕获到播放的正弦信号）"
        } else {
            "音频回环验证未通过 ✗（未捕获到预期 440Hz 能量——检查默认输出设备/独占模式）"
        }
    );
    std::process::exit(if ok { 0 } else { 2 });
}
