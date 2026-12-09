//! 重放防护策略的**唯一口径**：按流语义裁定用哪种策略。
//!
//! 口径与取舍见 `hermitix-core/src/replay_window.rs` 的模块文档（那里是策略
//! 语义的权威说明）。本模块只负责「哪个流用哪种策略」这一张表——
//! 策略判断散落在各接收器里必然漂移，故收口在此。

use hermitix_core::ReplayPolicy;

use super::{
    STREAM_COMMAND, STREAM_COMMAND_RESULT, STREAM_DISPLAY, STREAM_DISPLAY_RESULT, STREAM_INPUT,
    STREAM_INPUT_RESULT,
};

/// 按流标识裁定重放防护策略。
///
/// | 流 | 语义 | 策略 |
/// |---|---|---|
/// | `STREAM_INPUT`（输入事件） | 最新意图（按键按下/抬起必须有序） | 严格递增 |
/// | `STREAM_DISPLAY`（显示模式命令） | 最新意图（连切两次，旧命令不得覆盖新意图） | 严格递增 |
/// | `STREAM_COMMAND`（主机指令） | 最新意图（重启等动作以最后一条为准） | 严格递增 |
/// | `STREAM_DISPLAY_RESULT`（显示模式回执） | 最新状态（状态行只反映最近一次结果） | 严格递增 |
/// | `STREAM_COMMAND_RESULT`（主机指令回执） | 最新状态 | 严格递增 |
/// | `STREAM_INPUT_RESULT`（输入回执 Nack） | **每条都要送达**（客户端按输入包 seq 关联特定 Nack） | **1024 位滑动窗口** |
///
/// 唯一用窗口的是 Nack 流：它与其他流的差别在**消费者是否按序号关联**——
/// 客户端在 `runtime/client_frames.rs` 用 Nack 载荷里的输入 seq 匹配在途请求，
/// 丢一条就意味着那次请求只能等到超时（并误报「未生效」）。其余流的消费者
/// 只关心「最新状态」，乱序的旧消息没有价值，收到反而可能覆盖更新的意图。
pub fn replay_policy_for_stream(stream: u8) -> ReplayPolicy {
    match stream {
        // 按序号关联的回执：窗口内未见过的序号照收（容忍 UDP 乱序）。
        STREAM_INPUT_RESULT => ReplayPolicy::SlidingWindow,
        // 其余流：最新意图 / 最新状态 → 严格递增（乱序旧包一律丢弃）。
        STREAM_INPUT
        | STREAM_DISPLAY
        | STREAM_COMMAND
        | STREAM_DISPLAY_RESULT
        | STREAM_COMMAND_RESULT => ReplayPolicy::StrictlyIncreasing,
        // 未知流：按最严处理（不得因不认识就放宽）。
        _ => ReplayPolicy::StrictlyIncreasing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 正例：Nack 流用滑动窗口（它按输入 seq 关联，丢一条就永久等不到）。
    #[test]
    fn nack_stream_uses_sliding_window() {
        assert_eq!(
            replay_policy_for_stream(STREAM_INPUT_RESULT),
            ReplayPolicy::SlidingWindow
        );
    }

    /// 反例：输入事件流不得用窗口（乱序注入会造成按键按下/抬起颠倒 → 粘滞键）。
    #[test]
    fn input_stream_stays_strict() {
        assert_eq!(
            replay_policy_for_stream(STREAM_INPUT),
            ReplayPolicy::StrictlyIncreasing
        );
    }

    /// 正例：命令/回执流全部严格递增（最新意图、最新状态语义）。
    #[test]
    fn command_and_result_streams_stay_strict() {
        for s in [
            STREAM_DISPLAY,
            STREAM_COMMAND,
            STREAM_DISPLAY_RESULT,
            STREAM_COMMAND_RESULT,
        ] {
            assert_eq!(
                replay_policy_for_stream(s),
                ReplayPolicy::StrictlyIncreasing,
                "流 {s} 应为严格递增"
            );
        }
    }

    /// 反例：未知流按最严处理（不得因不认识就放宽安全口径）。
    #[test]
    fn unknown_stream_falls_back_to_strict() {
        assert_eq!(
            replay_policy_for_stream(200),
            ReplayPolicy::StrictlyIncreasing
        );
    }
}
