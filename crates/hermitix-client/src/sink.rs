//! 会话事件汇（MediaSink）与管线统计。
//!
//! 投递方式裁决（设计 §2.1/D.1）：**推式回调**——核心层线程（分发/音频）在
//! 自己的线程上同步触发回调，壳负责 marshal 到其渲染/音频线程。契约：
//! - 回调阻塞 = 直接拖慢对应管线线程（天然背压），视频看门狗兜底拆会话；
//! - 回调内不得做重活（编码转换/上屏请自行转投壳内队列）；
//! - 回调在 stop/join 之后不再触发（分发线程 join 完成即终态）。
//!
//! 本 crate 只定义 Rust trait；UniFFI callback interface 的接线（生成
//! trait 的 Arc 适配）是 P1b（hermitix-bindings）的事，这里不依赖 FFI。

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// 客户端会话事件汇：核心层经此接口向壳推送视频/音频/回执/终态事件。
/// 所有回调在 Rust 核心线程同步触发（见模块头契约）。
pub trait MediaSink: Send + Sync {
    /// 一帧已解码视频：BGRA8 行主序（w*h*4 字节）；frame_id 单调递增（跳变 = 丢帧）。
    fn on_video_frame(&self, frame_id: u64, width: u32, height: u32, bgra: &[u8]);

    /// 非致命视频错误（丢帧不拆会话）；code = 稳定错误码（解码域 0x4xxx）。
    fn on_video_error(&self, code: u16, message: &str);

    /// 一帧 10ms 音频：48kHz 立体声 i16 LE（1920 字节）；seq 连续，
    /// 欠载 = 全零静音帧（同 twin io.rs 欠载写静音语义）。
    fn on_audio_frame(&self, seq: u64, pcm: &[u8]);

    /// 主机输入回执失败（Nack）：seq = 被拒输入包的线序号，壳弹非模态提示。
    fn on_input_nack(&self, seq: u32, reason: &str, code: u16);

    /// 会话终断（网络中断/撤销/主机断开）：code = 稳定错误码
    /// （网络域 0x8xxx / 撤销 0x9002 等）；壳决定是否重连（v1 重连归壳，设计 O2）。
    fn on_session_lost(&self, code: u16, message: &str);
}

/// 管线统计快照（全部原子计数器的只读快照；诊断/壳侧状态行用）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MediaStats {
    /// 收到的视频流数据报数（含未成帧的分片）。
    pub video_packets: u64,
    /// 成功解码并投递的帧数。
    pub frames_decoded: u64,
    /// 检出丢帧数（frame_id 跳变；分片丢失/解密失败/超时清除）。
    pub frames_lost: u64,
    /// 解密后视频明文累计字节数。
    pub bytes_decoded: u64,
    /// 解码失败次数（非致命，逐条经 on_video_error 上报）。
    pub decode_errors: u64,
    /// 解码器缓冲未就绪次数（H.264 等参考帧/SPS 等待）。
    pub decode_waiting: u64,
    /// 投递的音频帧数（含欠载静音帧；音频关闭期间不投递不计）。
    pub audio_frames: u64,
    /// 音频欠载累计次数（抖动缓冲统计，含空洞补静音）。
    pub audio_underruns: u64,
    /// 当前音频抖动缓冲水位（毫秒）。
    pub audio_level_ms: u32,
    /// 发送的输入事件数（显式 send_input；Keepalive 心跳不计）。
    pub input_sent: u64,
}

/// 共享统计单元：各管线线程原子累加，snapshot 整体读取。
/// crate 内部件——对外只暴露 MediaStats 快照，避免壳侧拿到可变内部。
#[derive(Default)]
pub(crate) struct StatsCell {
    video_packets: AtomicU64,
    frames_decoded: AtomicU64,
    frames_lost: AtomicU64,
    bytes_decoded: AtomicU64,
    decode_errors: AtomicU64,
    decode_waiting: AtomicU64,
    audio_frames: AtomicU64,
    audio_underruns: AtomicU64,
    audio_level_ms: AtomicU32,
    input_sent: AtomicU64,
}

impl StatsCell {
    pub(crate) fn snapshot(&self) -> MediaStats {
        MediaStats {
            video_packets: self.video_packets.load(Ordering::Relaxed),
            frames_decoded: self.frames_decoded.load(Ordering::Relaxed),
            frames_lost: self.frames_lost.load(Ordering::Relaxed),
            bytes_decoded: self.bytes_decoded.load(Ordering::Relaxed),
            decode_errors: self.decode_errors.load(Ordering::Relaxed),
            decode_waiting: self.decode_waiting.load(Ordering::Relaxed),
            audio_frames: self.audio_frames.load(Ordering::Relaxed),
            audio_underruns: self.audio_underruns.load(Ordering::Relaxed),
            audio_level_ms: self.audio_level_ms.load(Ordering::Relaxed),
            input_sent: self.input_sent.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn bump_video_packets(&self) {
        self.video_packets.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录一帧成功解码：帧数/字节/frame_id 跳变丢帧一次结算。
    pub(crate) fn record_frame(&self, plain_len: usize, lost: u64) {
        self.frames_decoded.fetch_add(1, Ordering::Relaxed);
        self.bytes_decoded
            .fetch_add(plain_len as u64, Ordering::Relaxed);
        if lost > 0 {
            self.frames_lost.fetch_add(lost, Ordering::Relaxed);
        }
    }

    pub(crate) fn bump_decode_errors(&self) {
        self.decode_errors.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn bump_decode_waiting(&self) {
        self.decode_waiting.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn bump_audio_frames(&self) {
        self.audio_frames.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn set_audio_underruns(&self, v: u64) {
        self.audio_underruns.store(v, Ordering::Relaxed);
    }

    pub(crate) fn set_audio_level_ms(&self, v: u32) {
        self.audio_level_ms.store(v, Ordering::Relaxed);
    }

    pub(crate) fn bump_input_sent(&self) {
        self.input_sent.fetch_add(1, Ordering::Relaxed);
    }
}
