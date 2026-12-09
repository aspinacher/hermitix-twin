//! 重放防护窗口（协议设计 §8）：每方向 1024 位滑动窗口。
//!
//! ## 设计承诺与实现原状
//!
//! `docs/协议安全/配对与加密.md` §8 明写：
//!
//! > 每方向维护 `ReplayWindow { highest: u64, bitmap: [u128; 8] }`（1024 位滑动窗口）。
//! > 收到 `seq ≤ highest - 1024` 直接丢弃；落在窗口内查位图，重复则丢弃。
//!
//! 实现原状：每个接收器只有 `last_seq: Option<u64>` + `seq <= last` 判定
//! （**严格递增**）。它比窗口**更严**（任何迟到包都被丢），但也因此带来一个
//! 真实缺陷：**按序号关联的回执会被永久丢失**——客户端按输入包 seq 等特定
//! Nack（`crates/hermitix-twin/src/runtime/client_frames.rs` 的 `nack_rx`），
//! 两条 Nack 乱序到达时，严格递增会把**先到的那条新回执**当旧包丢掉，
//! 客户端只能等到超时才报「未生效」——**报错原因与真实原因不符**
//! （项目既有纪律：报错文案必须匹配真实原因路径）。
//!
//! ## 本模块给出的唯一口径
//!
//! 一个类型、两种策略，由**流语义**决定（见 `hermitix-transport` 的
//! `replay_policy_for_stream`）：
//!
//! | 策略 | 语义 | 适用流 |
//! |---|---|---|
//! | `StrictlyIncreasing` | 任何 ≤ highest 的序号都拒绝（乱序包一并丢弃） | 语义是「最新意图 / 最新状态」的流：输入事件、显示模式命令、主机指令、显示/指令回执 |
//! | `SlidingWindow` | 1024 位窗口：窗口内**未见过**的序号予以接受（容忍乱序），见过（重放）与过旧（窗口外）一律拒绝 | 语义是「每条都要送达、按序号关联」的流：输入回执 Nack |
//!
//! ## 为什么不是「所有流都用窗口」
//!
//! 窗口容忍乱序，代价是**旧消息可能晚于新消息到达**。对「最新意图」类流，
//! 那是错的：
//!
//! - 输入事件流：`KeyDown(9)` 迟到而 `KeyUp(10)` 先到 → 若两条都收，
//!   注入顺序颠倒 → **按键粘滞**（`hermitix-input` 的 `held` 跟踪与
//!   `release_stuck_modifiers` 清扫模块正是为粘滞键而存在——本项目真实踩过）。
//! - 显示模式命令流：连续切换两次 → 旧命令晚到会把**最终状态改回旧模式**。
//! - 主机指令流：同理（重启等指令的最终意图必须是最后一条）。
//!
//! 而对「按序号关联的回执流」，丢一条回执的代价（客户端永久等不到、误报原因）
//! 明显大于「旧回执晚到」的代价（多显示一条 toast），故该流用窗口。

/// 滑动窗口位数（设计 §8：1024 位）。
pub const REPLAY_WINDOW_BITS: u32 = 1024;
/// 位图字数（`[u128; 8]` = 8 × 128 = 1024 位）。
pub const REPLAY_WINDOW_WORDS: usize = (REPLAY_WINDOW_BITS / 128) as usize;

/// 重放防护策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayPolicy {
    /// 严格递增：任何 ≤ highest 的序号都拒绝（乱序包一并丢弃）。
    ///
    /// 用于语义是「最新意图 / 最新状态」的流——见模块文档的取舍表。
    StrictlyIncreasing,
    /// 1024 位滑动窗口：窗口内未见过则接受（容忍乱序），见过/过旧则拒绝。
    SlidingWindow,
}

/// 单方向的序号重放防护窗口。
#[derive(Debug, Clone)]
pub struct ReplayWindow {
    policy: ReplayPolicy,
    /// 已接受的最大序号；`None` = 尚未接受过任何序号。
    ///
    /// 设计稿写 `highest: u64`；此处用 `Option` 免除「0 同时表示「没收到过」
    /// 与「收到过 seq=0」」的哨兵歧义（seq 从 0 起是真实取值）。
    highest: Option<u64>,
    /// 位图：bit `i` = 「距 highest 差 i 的序号已见过」（i=0 即 highest 本身）。
    bitmap: [u128; REPLAY_WINDOW_WORDS],
}

impl ReplayWindow {
    /// 按策略新建（尚未接受任何序号）。
    pub fn new(policy: ReplayPolicy) -> Self {
        Self {
            policy,
            highest: None,
            bitmap: [0u128; REPLAY_WINDOW_WORDS],
        }
    }

    /// 严格递增窗口（便捷构造）。
    pub fn strictly_increasing() -> Self {
        Self::new(ReplayPolicy::StrictlyIncreasing)
    }

    /// 1024 位滑动窗口（便捷构造）。
    pub fn sliding() -> Self {
        Self::new(ReplayPolicy::SlidingWindow)
    }

    /// 当前策略。
    pub fn policy(&self) -> ReplayPolicy {
        self.policy
    }

    /// 已接受的最大序号（`None` = 尚未接受过任何序号）。
    pub fn highest(&self) -> Option<u64> {
        self.highest
    }

    /// 判定一个序号**是否可接受**（不改状态）。
    ///
    /// 与 [`Self::commit`] 配对使用：**先 check、认证通过后再 commit**。
    ///
    /// **为什么必须两段式**：若在解密前就推进窗口，一条**认证失败**的包
    /// （攻击者伪造的高序号）会把 highest 顶上去 → 其后真实流量因「不大于
    /// highest」被全部拒（严格递增策略下等于**打瘫会话**）。
    /// 本仓库的集成用例 `it13_stale_session_keepalive_rejected` 曾因此变红。
    pub fn check(&self, seq: u64) -> bool {
        match self.policy {
            ReplayPolicy::StrictlyIncreasing => self.check_strict(seq),
            ReplayPolicy::SlidingWindow => self.check_window(seq),
        }
    }

    /// 提交一个已**认证通过**的序号（推进窗口状态）。
    ///
    /// 只允许对 [`Self::check`] 放行的序号提交。
    pub fn commit(&mut self, seq: u64) {
        match self.policy {
            ReplayPolicy::StrictlyIncreasing => self.commit_strict(seq),
            ReplayPolicy::SlidingWindow => self.commit_window(seq),
        }
    }

    /// 提交一个序号：`true` = 接受，`false` = 拒绝（重放 / 过旧 / 乱序）。
    ///
    /// 等价于 `check(seq)` 后 `commit(seq)`——**仅适用于没有二次认证的场合**
    ///（纯策略测试）。协议接收器必须用 `check` / `commit` 两段式：
    /// 认证失败时不得推进窗口。
    pub fn accept(&mut self, seq: u64) -> bool {
        if !self.check(seq) {
            return false;
        }
        self.commit(seq);
        true
    }

    /// 严格递增判定：任何 ≤ highest 都拒。
    fn check_strict(&self, seq: u64) -> bool {
        match self.highest {
            Some(h) => seq > h,
            None => true,
        }
    }

    /// 严格递增提交：highest 前移。
    fn commit_strict(&mut self, seq: u64) {
        self.highest = Some(seq);
    }

    /// 滑动窗口判定：窗口内未见则接受，见过/过旧则拒。
    fn check_window(&self, seq: u64) -> bool {
        let Some(highest) = self.highest else {
            return true;
        };
        if seq > highest {
            return true;
        }
        // seq ≤ highest：落在窗口内则查位图，过旧直接丢。
        let age = highest - seq;
        if age >= u64::from(REPLAY_WINDOW_BITS) {
            return false;
        }
        !self.test_bit(age as usize)
    }

    /// 滑动窗口提交：highest 前移时位图左移，否则按 age 打标。
    fn commit_window(&mut self, seq: u64) {
        match self.highest {
            None => {
                self.highest = Some(seq);
                self.set_bit(0);
            }
            Some(h) if seq > h => {
                let delta = seq - h;
                self.shift_ages(delta);
                self.highest = Some(seq);
                self.set_bit(0);
            }
            Some(h) => {
                let age = (h - seq) as usize;
                self.set_bit(age);
            }
        }
    }

    /// 标记「距 highest 差 `age` 的序号已见过」。
    fn set_bit(&mut self, age: usize) {
        let word = age / 128;
        let bit = age % 128;
        self.bitmap[word] |= 1u128 << bit;
    }

    /// 查询「距 highest 差 `age` 的序号是否已见过」。
    fn test_bit(&self, age: usize) -> bool {
        let word = age / 128;
        let bit = age % 128;
        self.bitmap[word] & (1u128 << bit) != 0
    }

    /// highest 前进 `delta` 后，位图整体「向更老的 age」方向移动 `delta` 位。
    ///
    /// 位图按 age 排列（bit 0 = highest），highest 前进 → 旧包变老 → age 变大
    /// → 位号变大，即**左移**。跨字边界的低位溢出到下一个字的高位。
    fn shift_ages(&mut self, delta: u64) {
        let word_shift = (delta / 128) as usize;
        let bit_shift = (delta % 128) as u32;
        if word_shift >= REPLAY_WINDOW_WORDS {
            // 跳过了整个窗口：窗口内的历史全部作废。
            self.bitmap = [0u128; REPLAY_WINDOW_WORDS];
            return;
        }
        let mut out = [0u128; REPLAY_WINDOW_WORDS];
        for (w, src) in self.bitmap.iter().enumerate() {
            let dst = w + word_shift;
            if dst >= REPLAY_WINDOW_WORDS {
                break;
            }
            out[dst] |= *src << bit_shift;
            if bit_shift > 0 && dst + 1 < REPLAY_WINDOW_WORDS {
                out[dst + 1] |= *src >> (128 - bit_shift);
            }
        }
        self.bitmap = out;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 正例：严格递增接受更大的序号，拒绝不大于已见最大值的序号。
    #[test]
    fn strict_policy_accepts_only_greater_seq() {
        let mut w = ReplayWindow::strictly_increasing();
        assert!(w.accept(0));
        assert!(w.accept(1));
        assert!(!w.accept(1), "重复序号必须拒绝");
        assert!(!w.accept(0), "旧序号必须拒绝");
        assert_eq!(w.highest(), Some(1));
    }

    /// 反例：严格递增策略下，**窗口内未见过的乱序包也拒绝**
    /// （最新意图类流必须保持顺序语义，见模块文档）。
    #[test]
    fn strict_policy_rejects_out_of_order_even_if_unseen() {
        let mut w = ReplayWindow::strictly_increasing();
        assert!(w.accept(10));
        assert!(!w.accept(9), "乱序包在严格策略下必须拒绝");
    }

    /// 正例：滑动窗口接受窗口内**未见过**的乱序序号（设计承诺的乱序容忍）。
    #[test]
    fn sliding_window_accepts_unseen_out_of_order_seq() {
        let mut w = ReplayWindow::sliding();
        assert!(w.accept(10));
        assert!(w.accept(9), "窗口内未见过的序号必须接受");
        assert_eq!(w.highest(), Some(10), "最高序号不得被乱序包拉低");
    }

    /// 反例：滑动窗口仍拒绝**重放**（见过的序号）——窗口不是放宽安全性的借口。
    #[test]
    fn sliding_window_rejects_replayed_seq() {
        let mut w = ReplayWindow::sliding();
        assert!(w.accept(10));
        assert!(w.accept(9));
        assert!(!w.accept(10), "已见过的序号（重放）必须拒绝");
        assert!(!w.accept(9), "乱序接受过的序号再次出现仍是重放");
    }

    /// 反例：窗口外（age ≥ 1024）的旧序号直接丢弃（设计 §8 原文口径）。
    #[test]
    fn sliding_window_rejects_seq_older_than_window() {
        let mut w = ReplayWindow::sliding();
        assert!(w.accept(5000));
        // age = 1023 仍在窗口内（未见过则接受）。
        assert!(w.accept(5000 - 1023));
        // age = 1024 出窗口 → 拒绝。
        assert!(!w.accept(5000 - 1024));
    }

    /// 正例：窗口边界精确——age=1023 接受、age=1024 拒绝。
    #[test]
    fn sliding_window_boundary_is_exact() {
        let mut w = ReplayWindow::sliding();
        let base = 10_000u64;
        assert!(w.accept(base));
        assert!(w.accept(base - (REPLAY_WINDOW_BITS as u64 - 1)));
        assert!(!w.accept(base - REPLAY_WINDOW_BITS as u64));
    }

    /// 反例：highest 大幅前跳后，**窗口外**的旧序号一律丢弃（设计 §8 原文口径：
    /// `seq ≤ highest - 1024` 直接丢，与位图记不记得无关）。
    #[test]
    fn large_jump_makes_old_seqs_out_of_window() {
        let mut w = ReplayWindow::sliding();
        assert!(w.accept(1));
        assert!(w.accept(1_000_000));
        // 旧序号 1 距 highest 远超 1024 → 出窗口 → 丢弃。
        assert!(!w.accept(1));
        // 大跳后窗口内的**未见**序号照收（位图历史已随大跳作废）。
        assert!(w.accept(1_000_000 - 500));
    }

    /// 反例：被拒的高序号不得推进窗口（否则攻击者可用伪造高序号把窗口顶走）。
    #[test]
    fn rejected_seq_does_not_advance_window() {
        let mut w = ReplayWindow::sliding();
        assert!(w.accept(5000));
        // 窗口外的旧序号被拒。
        assert!(!w.accept(5000 - 2000));
        assert_eq!(w.highest(), Some(5000), "被拒序号不得推进 highest");
        // highest 之后的正常序号仍能接受。
        assert!(w.accept(5001));
    }

    /// 正例：位图左移正确——highest 前进一位后，刚见过的包仍在窗口内被记得。
    #[test]
    fn bitmap_shift_keeps_recent_history() {
        let mut w = ReplayWindow::sliding();
        assert!(w.accept(100));
        assert!(w.accept(101));
        assert!(w.accept(102));
        // 100 现在距 highest=102 差 2，仍在窗口内 → 仍是重放。
        assert!(!w.accept(100));
        assert!(!w.accept(101));
        assert!(!w.accept(102));
    }

    /// 正例：跨字边界的左移正确（age 跨过 128 位边界时不得丢标记）。
    #[test]
    fn bitmap_shift_across_word_boundary_keeps_history() {
        let mut w = ReplayWindow::sliding();
        // 先把 age=127 与 age=128 两处标记为「见过」。
        assert!(w.accept(1000));
        assert!(w.accept(1000 - 127));
        assert!(w.accept(1000 - 128));
        // highest 前进 1 → 原 age 127 变 128、原 age 128 变 129。
        assert!(w.accept(1001));
        assert!(
            !w.accept(1000 - 127),
            "跨字边界移位后仍须记得该序号（age 128）"
        );
        assert!(
            !w.accept(1000 - 128),
            "跨字边界移位后仍须记得该序号（age 129）"
        );
        // 从未见过的序号不在位图里 → 仍可接受（窗口只拦重放与过旧，不拦新包）。
        assert!(w.accept(1000 - 129));
    }

    /// 正例：`check` 只判定不改状态，`commit` 才推进窗口（两段式）。
    ///
    /// 这是协议接收器的正确用法：先 check（挡住重放/过旧），认证通过后才 commit。
    /// 若在认证前就 commit，一条伪造的高序号包会把窗口顶走 → 真实流量全被误杀。
    #[test]
    fn check_does_not_mutate_and_commit_advances() {
        let mut w = ReplayWindow::strictly_increasing();
        assert!(w.check(10));
        assert_eq!(w.highest(), None, "check 不得推进 highest");
        // 未 commit 前，同序号仍可被 check 放行（尚未被记为已见）。
        assert!(w.check(10));
        w.commit(10);
        assert_eq!(w.highest(), Some(10));
        // commit 之后同序号被拒（已记为已见）。
        assert!(!w.check(10));
        assert!(!w.check(9), "严格递增下更小的序号同样被拒");
    }

    /// 正例：默认窗口位宽与设计一致（1024 位 = 8 × u128）。
    #[test]
    fn window_geometry_matches_design() {
        assert_eq!(REPLAY_WINDOW_BITS, 1024);
        assert_eq!(REPLAY_WINDOW_WORDS, 8);
        assert_eq!(
            std::mem::size_of::<[u128; REPLAY_WINDOW_WORDS]>(),
            128,
            "位图应为 1024 位 = 128 字节"
        );
    }
}
