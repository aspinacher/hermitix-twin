//! 音频抖动缓冲（纯逻辑，可测）：seq 索引的帧队列 + 固定预填充 + 晚到丢弃 + 欠载统计。
//!
//! 策略（原型级，对齐「可用」目标）：
//! - 预填充：攒够 `prefill_frames`（默认 3 = 30ms）才开始播放，吸收网络抖动；
//! - 容量上限 `capacity_frames`（默认 40 = 400ms）：超出丢弃最早（追齐实时）；
//! - 晚到帧（seq ≤ 已播最大 seq）直接丢弃（重排窗口外无意义）；
//! - 乱序到达（未过播放时钟）：按 seq 有序插入队列，不产生额外空洞；
//! - 重复帧（同一 seq 二次入队）：忽略（上游每帧仅输出一次，防御性处理）；
//! - 空洞（中间缺帧）：若下一帧 seq 不连续，按缺口补静音帧数，保持播放时钟连续，
//!   计入 `gaps` 统计（UI 可展示「卡顿 N 次」）；
//! - 欠载（队列空）：由播放端补静音并计 `underruns`。

use crate::format::AUDIO_FRAME_SAMPLES;
use std::collections::VecDeque;

/// 一帧音频载荷（i16 交错）。
pub type AudioFrame = Vec<i16>;

/// 抖动缓冲统计快照（UI 展示 / 基线采集）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct JitterStats {
    pub pushed: u64,
    pub popped: u64,
    /// 晚到被丢弃（seq 不大于已播放）。
    pub late_dropped: u64,
    /// 满队列时丢弃最早帧的次数。
    pub overflow_dropped: u64,
    /// 补静音帧数（空洞 + 欠载合成计数）。
    pub silence_frames: u64,
    pub underruns: u64,
    /// 当前排队帧数。
    pub queued: usize,
}

pub struct AudioJitterBuffer {
    queue: VecDeque<(u64, AudioFrame)>,
    /// 下一期望 seq（连续播放时钟）。
    next_seq: u64,
    started: bool,
    prefill_frames: usize,
    capacity_frames: usize,
    stats: JitterStats,
}

impl Default for AudioJitterBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioJitterBuffer {
    /// 预填充 3 帧（30ms）、容量 40 帧（400ms）。
    pub fn new() -> Self {
        Self::with_limits(3, 40)
    }

    pub fn with_limits(prefill_frames: usize, capacity_frames: usize) -> Self {
        Self {
            queue: VecDeque::new(),
            next_seq: 0,
            started: false,
            prefill_frames,
            capacity_frames: capacity_frames.max(1),
            stats: JitterStats::default(),
        }
    }

    /// 会话中调整起播预填充；容量同步为预填充的 4 倍（至少 1 帧）。
    /// 预填充变化后立即重新缓冲，未播放队列保留；容量收窄时丢弃最旧帧以追齐实时。
    pub fn set_prefill_frames(&mut self, prefill_frames: usize) {
        let prefill_frames = prefill_frames.clamp(1, 10);
        if self.prefill_frames != prefill_frames {
            self.prefill_frames = prefill_frames;
            self.started = false;
        }
        self.capacity_frames = (prefill_frames * 4).max(1);
        while self.queue.len() > self.capacity_frames {
            self.queue.pop_front();
            self.stats.overflow_dropped += 1;
        }
        self.stats.queued = self.queue.len();
    }

    /// 推入一帧。容忍上游乱序输出（加密重组按帧完成而非按片完成）：
    /// 未过播放时钟的帧按 seq 有序插入；同一 seq 只保留首个。
    pub fn push(&mut self, seq: u64, frame: AudioFrame) {
        // 晚到帧：不超过已播放位置即丢弃。
        if self.started && seq < self.next_seq {
            self.stats.late_dropped += 1;
            return;
        }
        // 重复帧防御：同一 seq 只入队一次（正常不会触发）。
        if self.queue.iter().any(|(s, _)| *s == seq) {
            return;
        }
        // 容量保护：满则丢最早（保实时）。
        while self.queue.len() >= self.capacity_frames {
            self.queue.pop_front();
            self.stats.overflow_dropped += 1;
        }
        // 有序插入：落在首个更大 seq 之前，否则追加队尾。
        match self.queue.iter().position(|(s, _)| *s > seq) {
            Some(i) => self.queue.insert(i, (seq, frame)),
            None => self.queue.push_back((seq, frame)),
        }
        self.stats.pushed += 1;
        self.stats.queued = self.queue.len();
    }

    /// 取一帧；队列不足/未起播时返回 None（调用方补静音）。
    /// 空洞自动按静音补齐并计入统计。
    pub fn pop(&mut self) -> Option<AudioFrame> {
        if !self.started {
            if self.queue.len() < self.prefill_frames {
                return None;
            }
            self.started = true;
            // 起播点对齐队列最早 seq，避免从 0 起跳造成大段空洞。
            self.next_seq = self.queue.front().map(|(s, _)| *s).unwrap_or(0);
        }
        let (seq, frame) = match self.queue.front() {
            Some(entry) => (entry.0, entry.1.clone()),
            None => {
                // 欠载：补一帧静音，保持播放时钟前进。
                self.stats.underruns += 1;
                self.stats.silence_frames += 1;
                self.next_seq = self.next_seq.wrapping_add(1);
                return Some(vec![0i16; AUDIO_FRAME_SAMPLES]);
            }
        };
        if seq == self.next_seq {
            self.queue.pop_front();
            self.stats.popped += 1;
            self.stats.queued = self.queue.len();
            self.next_seq = self.next_seq.wrapping_add(1);
            return Some(frame);
        }
        if seq > self.next_seq {
            // 空洞：下一帧迟到 miss——补一帧静音，时钟前进，等它到齐。
            self.stats.silence_frames += 1;
            self.next_seq = self.next_seq.wrapping_add(1);
            return Some(vec![0i16; AUDIO_FRAME_SAMPLES]);
        }
        // seq < next_seq（理论上 push 已拦）：防御性丢弃。
        self.queue.pop_front();
        self.stats.late_dropped += 1;
        None
    }

    /// 起播后是否已进入稳定播放（UI 可展示「缓冲中…」）。
    pub fn is_playing(&self) -> bool {
        self.started
    }

    /// 当前排队时长（毫秒，10ms/帧）。
    pub fn level_ms(&self) -> u32 {
        (self.queue.len() as u32) * crate::format::AUDIO_FRAME_MS
    }

    pub fn stats(&self) -> JitterStats {
        self.stats
    }

    pub fn clear(&mut self) {
        self.queue.clear();
        self.started = false;
        self.next_seq = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(v: i16) -> AudioFrame {
        vec![v; AUDIO_FRAME_SAMPLES]
    }

    #[test]
    fn prefill_gates_start() {
        let mut jb = AudioJitterBuffer::with_limits(3, 40);
        jb.push(0, frame(1));
        jb.push(1, frame(1));
        assert!(!jb.is_playing());
        assert!(jb.pop().is_none()); // 预填充未满
        jb.push(2, frame(1));
        assert!(!jb.is_playing()); // 预填充已满但尚未起播
        assert_eq!(jb.pop(), Some(frame(1))); // 起播：seq 0
        assert!(jb.is_playing()); // 首次 pop 后进入播放
        assert_eq!(jb.pop(), Some(frame(1)));
        assert_eq!(jb.pop(), Some(frame(1)));
    }

    #[test]
    fn prefill_update_rebuffers_active_queue() {
        let mut jb = AudioJitterBuffer::with_limits(3, 12);
        jb.push(0, frame(1));
        jb.push(1, frame(2));
        assert!(jb.pop().is_none());

        jb.set_prefill_frames(1);
        assert_eq!(jb.pop(), Some(frame(1)));
        jb.set_prefill_frames(4);
        assert!(!jb.is_playing());
        assert!(jb.pop().is_none());
        jb.push(2, frame(3));
        jb.push(3, frame(4));
        jb.push(4, frame(5));
        assert_eq!(jb.pop(), Some(frame(2)));

        jb.set_prefill_frames(1);
        assert!(jb.level_ms() <= 40);
    }

    #[test]
    /// 正例：抖动缓冲区按序弹出，乱序不得丢帧（音频连续性守护）。
    /// 正例：抖动缓冲区按序弹出，乱序不得丢帧（音频连续性守护）。
    fn continuous_frames_pop_in_order() {
        let mut jb = AudioJitterBuffer::with_limits(2, 40);
        for i in 0..6 {
            jb.push(i, frame(i as i16));
        }
        for i in 0..6 {
            assert_eq!(jb.pop(), Some(frame(i as i16)));
        }
    }

    #[test]
    fn late_frames_dropped() {
        let mut jb = AudioJitterBuffer::with_limits(2, 40);
        jb.push(0, frame(0));
        jb.push(1, frame(1));
        let _ = jb.pop(); // seq 0 已播
        jb.push(0, frame(99)); // 晚到
        assert_eq!(jb.stats().late_dropped, 1);
        assert_eq!(jb.pop(), Some(frame(1)));
    }

    #[test]
    fn out_of_order_push_plays_in_order() {
        // 上游重组按帧完成：晚到的低 seq 帧仍应顺序播放，不补静音。
        let mut jb = AudioJitterBuffer::with_limits(3, 40);
        jb.push(2, frame(2));
        jb.push(0, frame(0));
        jb.push(1, frame(1));
        assert_eq!(jb.pop(), Some(frame(0)));
        assert_eq!(jb.pop(), Some(frame(1)));
        assert_eq!(jb.pop(), Some(frame(2)));
        assert_eq!(jb.stats().silence_frames, 0);
        assert_eq!(jb.stats().late_dropped, 0);
    }

    #[test]
    fn duplicate_push_ignored() {
        let mut jb = AudioJitterBuffer::with_limits(2, 40);
        jb.push(0, frame(1));
        jb.push(0, frame(99)); // 同一 seq 重复入队：忽略首个之后的
        jb.push(1, frame(2));
        assert_eq!(jb.stats().pushed, 2);
        assert_eq!(jb.pop(), Some(frame(1)));
        assert_eq!(jb.pop(), Some(frame(2)));
    }

    #[test]
    fn gap_fills_silence() {
        let mut jb = AudioJitterBuffer::with_limits(1, 40);
        jb.push(0, frame(7));
        jb.push(3, frame(8)); // 缺 1,2
        assert_eq!(jb.pop(), Some(frame(7))); // seq 0
        assert_eq!(jb.pop(), Some(vec![0i16; AUDIO_FRAME_SAMPLES])); // seq 1 补静音
        assert_eq!(jb.pop(), Some(vec![0i16; AUDIO_FRAME_SAMPLES])); // seq 2 补静音
        assert_eq!(jb.pop(), Some(frame(8))); // seq 3
        assert_eq!(jb.stats().silence_frames, 2);
    }

    #[test]
    fn underrun_fills_silence_and_counts() {
        let mut jb = AudioJitterBuffer::with_limits(1, 40);
        jb.push(0, frame(5));
        assert_eq!(jb.pop(), Some(frame(5)));
        assert_eq!(jb.pop(), Some(vec![0i16; AUDIO_FRAME_SAMPLES])); // 欠载
        assert_eq!(jb.stats().underruns, 1);
    }

    #[test]
    fn overflow_drops_oldest() {
        let mut jb = AudioJitterBuffer::with_limits(1, 4);
        for i in 0..8 {
            jb.push(i, frame(i as i16));
        }
        assert_eq!(jb.stats().overflow_dropped, 4);
        assert_eq!(jb.queue.len(), 4);
        // 起播对齐最早（seq 4），依次播出 4..7。
        assert!(jb.pop().is_some());
        assert!(jb.pop().is_some());
        assert!(jb.pop().is_some());
        assert!(jb.pop().is_some());
        assert!(jb.queue.is_empty());
    }
}
