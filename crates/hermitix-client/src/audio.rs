//! 客户端音频节拍线程：10ms tick pop → sink.on_audio_frame；欠载投递全零静音帧。
//!
//! 抽取源：twin runtime/io.rs:752-797（run_client_audio）。与 twin 的差异：
//! - AudioPlayer（WASAPI 渲染设备）→ sink.on_audio_frame——播放设备归壳
//!   （设计 §2.1：AVAudioEngine/AAudio/WASAPI 各壳自管，Rust 侧只留抖动缓冲+节拍）；
//! - 音量 gain（twin volume 位掩码）不上 FFI 面，壳侧自管（设计 §2.1）；
//! - AudioLevel 500ms UI 上报 → 统计单元（水位/欠载累计，壳自取）。
//!
//! 语义保持（twin 同构）：
//! - 10ms 节拍：每拍处理一帧，处理耗时计入节拍（sleep 补足）；
//! - 欠载（抖动缓冲空）：投递全零静音帧，播放时钟连续（jitter.rs 欠载语义）；
//! - 空洞：jitter 内部按缺口补静音，投递序列 seq 保持连续；
//! - 音频门控关闭：不投递（壳已显式要静音/关音频），节拍空转保持响应，
//!   抖动缓冲水位停滞（分发侧同停 push，twin 语义）——重新开启后从新帧继续。
//!
//! 投递 seq 的来历：抖动缓冲 pop() 不回传帧 seq（hermitix-audio 零改动约束），
//! 故分发线程在**首次 push** 时把线 seq 写入 first_seq，本线程以
//! base_seq + 投递序号 重建投递时钟——pop 每拍恰前进一格（含空洞/欠载补静音），
//! 与抖动缓冲内部 next_seq 严格对齐（含门控关闭期：两侧同时冻结）。

use crate::sink::StatsCell;
use hermitix_audio::{frame_to_bytes, AudioJitterBuffer, AUDIO_FRAME_MS, AUDIO_FRAME_SAMPLES};
use hermitix_core::{HermitixError, Result};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// first_seq 未置位哨兵（会话尚无音频帧 push 过）。
pub(crate) const SEQ_UNSET: u64 = u64::MAX;

/// 音频通道：分发线程（push 侧）与音频节拍线程（pop 侧）共享。
/// Clone = 两侧各持一份视图，底层 jitter/first_seq 同一实体（Arc 共享）。
#[derive(Clone)]
pub(crate) struct AudioChannel {
    /// 抖动缓冲（预填充/容量见 lib.rs 的 AUDIO_PREFILL_FRAMES 口径）。
    pub(crate) jitter: Arc<Mutex<AudioJitterBuffer>>,
    /// 分发线程首次 push 时写入的线 seq（投递时钟原点）。
    first_seq: Arc<AtomicU64>,
}

impl AudioChannel {
    pub(crate) fn new(jitter: Arc<Mutex<AudioJitterBuffer>>) -> Self {
        Self {
            jitter,
            first_seq: Arc::new(AtomicU64::new(SEQ_UNSET)),
        }
    }

    /// 分发线程首次 push 调用：CAS 写入首帧 seq（已置位则忽略）。
    pub(crate) fn note_first_seq(&self, seq: u64) {
        let _ =
            self.first_seq
                .compare_exchange(SEQ_UNSET, seq, Ordering::Relaxed, Ordering::Relaxed);
    }
}

/// 音频节拍主循环（stop/session_done 双门控，twin 同构）。
pub(crate) fn run_audio_ticker(
    stop: Arc<AtomicBool>,
    session_done: Arc<AtomicBool>,
    channel: AudioChannel,
    audio_on: Arc<AtomicBool>,
    sink: Arc<dyn crate::sink::MediaSink>,
    stats: Arc<StatsCell>,
) -> Result<()> {
    let tick = Duration::from_millis(AUDIO_FRAME_MS as u64);
    let silence_frame = vec![0i16; AUDIO_FRAME_SAMPLES];
    let silence_bytes = frame_to_bytes(&silence_frame);
    // 投递时钟原点：首次投递时读 first_seq（预填充保证彼时已置位；
    // 防御性兜底 0——只可能出现在「首帧 seq 即 0」之外的病态时序）。
    let mut base_seq: Option<u64> = None;
    let mut delivered = 0u64;
    while !stop.load(Ordering::Relaxed) && !session_done.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        // 门控关闭：不 pop、不投递（水位停滞，重新开启从新帧继续——twin 语义）。
        let delivery = if audio_on.load(Ordering::Relaxed) {
            let frame = {
                let mut jb = channel
                    .jitter
                    .lock()
                    .map_err(|_| HermitixError::Protocol("音频抖动缓冲锁被污染".into()))?;
                jb.pop()
            };
            // None = 预填充未满（本拍不投递）；Some = 真帧或欠载/空洞静音帧。
            frame.map(|samples| {
                let base = *base_seq.get_or_insert_with(|| {
                    // SEQ_UNSET 防御：病态时序（首投早于首 push）按 0 起算。
                    let s = channel.first_seq.load(Ordering::Relaxed);
                    if s == SEQ_UNSET {
                        0
                    } else {
                        s
                    }
                });
                let seq = base.wrapping_add(delivered);
                delivered = delivered.wrapping_add(1);
                let pcm = if samples.len() == AUDIO_FRAME_SAMPLES {
                    frame_to_bytes(&samples)
                } else {
                    // 短帧防御（上游异常）：按静音帧顶格，保持 1920B 定长契约。
                    silence_bytes.clone()
                };
                (seq, pcm)
            })
        } else {
            None
        };
        if let Some((seq, pcm)) = delivery {
            stats.bump_audio_frames();
            sink.on_audio_frame(seq, &pcm);
        }
        // 统计行数据源：水位 + 欠载累计（每拍刷新，锁竞争可忽略）。
        if let Ok(jb) = channel.jitter.lock() {
            stats.set_audio_level_ms(jb.level_ms());
            stats.set_audio_underruns(jb.stats().underruns);
        }
        let used = t0.elapsed();
        if used < tick {
            std::thread::sleep(tick - used);
        }
    }
    Ok(())
}
