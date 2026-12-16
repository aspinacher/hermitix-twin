//! 协议 §10「密钥轮换」的**传输层纪元窗口**。
//!
//! ## 口径
//!
//! 轮换时双方在 `switch_at_seq` 处同时切换到新密钥与新纪元（epoch+1），但**旧纪元的包
//! 可能还在路上**（乱序 / 重传）→ 接收端在一段窗口内仍要接受**上一纪元**的包。
//!
//!
//! ## 为什么用原子量而不是锁
//!
//! 视频包是高频路径（每秒几十~上百帧）→ 每包加锁会成为瓶颈；窗口状态只写一次

use hermitix_core::RekeyAck;

use super::rekey::RekeyPayload;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpochAnomaly {
    Current,
    PreviousInWindow,
    Jump {
        /// 本地当前纪元。
        from: u32,
        /// 收到的纪元。
        to: u32,
    },
    Rollback {
        /// 本地当前纪元。
        from: u32,
        /// 收到的纪元。
        to: u32,
    },
}

pub fn classify_epoch(
    current: u32,
    previous: Option<u32>,
    seen: u32,
    in_window: bool,
) -> EpochAnomaly {
    if seen == current {
        return EpochAnomaly::Current;
    }
    if let Some(prev) = previous {
        if seen == prev && in_window {
            return EpochAnomaly::PreviousInWindow;
        }
    }
    if seen > current {
        return EpochAnomaly::Jump {
            from: current,
            to: seen,
        };
    }
    EpochAnomaly::Rollback {
        from: current,
        to: seen,
    }
}

#[derive(Debug, Default)]
pub struct EpochWindow {
    open: std::sync::atomic::AtomicBool,
    /// 上一纪元（仅在 open=true 时有意义）。
    previous_epoch: AtomicU32,
    /// 窗口截止（Unix 毫秒；0 = 无窗口）。
    until_ms: AtomicU64,
    jump_count: AtomicU64,
}

impl EpochWindow {
    /// 开启窗口：轮换后在一段时间内仍接受 `previous_epoch` 的包。
    pub fn open(&self, previous_epoch: u32, grace: Duration) {
        self.open.store(true, Ordering::Release);
        self.until_ms.store(
            now_ms().saturating_add(grace.as_millis() as u64),
            Ordering::Release,
        );
        self.previous_epoch.store(previous_epoch, Ordering::Release);
    }

    /// 关闭窗口（旧纪元立即作废）。
    pub fn close(&self) {
        self.open.store(false, Ordering::Release);
        self.until_ms.store(0, Ordering::Release);
    }

    pub fn classify(&self, epoch: u32, current_epoch: u32) -> EpochAnomaly {
        let previous = self.previous_epoch.load(Ordering::Acquire);
        let previous = if previous == 0 { None } else { Some(previous) };
        let in_window = self.is_open();
        let anomaly = classify_epoch(current_epoch, previous, epoch, in_window);
        if let EpochAnomaly::Jump { .. } = anomaly {
            self.jump_count.fetch_add(1, Ordering::Relaxed);
        }
        anomaly
    }

    pub fn jump_count(&self) -> u64 {
        self.jump_count.load(Ordering::Relaxed)
    }

    /// D2 发现 h 修复（P1c 条目 9）：重置跳变计数。触发侧（twin io.rs
    /// RotationTriggers / 客户端 keepalive）按 jump_count>0 决定自动轮换；粘性计数
    /// （只增不减）会在一轮轮换完成后让后续正常包继续触发（churn）。调用方在
    /// 一轮轮换完成（异常已处理）后归零。
    pub fn reset_jump_count(&self) {
        self.jump_count.store(0, Ordering::Relaxed)
    }

    /// 窗口是否仍然开放（诊断/测试用）。
    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire) && self.until_ms.load(Ordering::Acquire) > now_ms()
    }

    /// 该纪元的包是否应当被接受。
    ///
    pub fn accepts(&self, epoch: u32, current_epoch: u32) -> bool {
        if epoch == current_epoch {
            return true;
        }
        if !self.open.load(Ordering::Acquire) {
            return false;
        }
        let previous = self.previous_epoch.load(Ordering::Acquire);
        if epoch != previous {
            return false;
        }
        let until = self.until_ms.load(Ordering::Acquire);
        until != 0 && now_ms() < until
    }
}

pub fn derive_rotation_keys(
    session_id: [u8; 4],
    own_ephemeral: &hermitix_crypto::IdentityKeypair,
    peer_new_pub: [u8; 32],
) -> Result<hermitix_crypto::SessionKeys, hermitix_core::HermitixError> {
    let shared = own_ephemeral.diffie_hellman(peer_new_pub);
    hermitix_crypto::derive_session_keys(&session_id, &shared)
        .map_err(|e| hermitix_core::HermitixError::Protocol(format!("轮换密钥派生失败: {e}")))
}

pub const ROTATION_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub const ROTATION_MAX_PACKETS: u64 = 1 << 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotationReason {
    AgeElapsed,
    PacketBudget,
    Manual,
    EpochJump,
}

#[derive(Debug, Clone, Copy)]
pub struct RotationTriggers {
    /// 当前密钥已使用时长。
    pub age: Duration,
    /// 当前密钥已加密的包数。
    pub packets: u64,
    /// 用户是否手动要求轮换。
    pub manual: bool,
    pub epoch_jump: bool,
}

pub fn should_rotate(triggers: &RotationTriggers) -> Option<RotationReason> {
    if triggers.manual {
        return Some(RotationReason::Manual);
    }
    if triggers.epoch_jump {
        return Some(RotationReason::EpochJump);
    }
    if triggers.age >= ROTATION_MAX_AGE {
        return Some(RotationReason::AgeElapsed);
    }
    if triggers.packets >= ROTATION_MAX_PACKETS {
        return Some(RotationReason::PacketBudget);
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RotationStep {
    Respond {
        epoch: u32,
        switch_at_seq: u64,
    },
    Switch {
        /// 新纪元。
        epoch: u32,
        /// 切换点。
        switch_at_seq: u64,
    },
    Reject {
        reason: String,
    },
}

pub fn handle_rekey_request(current_epoch: u32, payload: &RekeyPayload) -> RotationStep {
    if !payload.epoch_is_forward(current_epoch) {
        return RotationStep::Reject {
            reason: format!(
                "轮换请求纪元必须递增（当前 {current_epoch}，请求 {}）",
                payload.epoch
            ),
        };
    }
    RotationStep::Respond {
        epoch: payload.epoch,
        switch_at_seq: payload.switch_at_seq,
    }
}

pub fn handle_rekey_ack(current_epoch: u32, ack: &RekeyAck) -> RotationStep {
    if ack.new_pub == [0u8; 32] {
        return RotationStep::Reject {
            reason: "轮换确认的对端新公钥为空".to_string(),
        };
    }
    if ack.switch_at_seq == 0 {
        return RotationStep::Reject {
            reason: "轮换确认的切换点必须大于 0".to_string(),
        };
    }
    RotationStep::Switch {
        epoch: current_epoch.saturating_add(1),
        switch_at_seq: ack.switch_at_seq,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_triggers_fire_on_each_condition() {
        let none = RotationTriggers {
            age: Duration::from_secs(60),
            packets: 10,
            manual: false,
            epoch_jump: false,
        };
        assert_eq!(should_rotate(&none), None, "未命中任何条件不得轮换");

        let aged = RotationTriggers {
            age: ROTATION_MAX_AGE,
            ..none
        };
        assert_eq!(
            should_rotate(&aged),
            Some(RotationReason::AgeElapsed),
            "满 24h 必须轮换"
        );

        let busy = RotationTriggers {
            packets: ROTATION_MAX_PACKETS,
            ..none
        };
        assert_eq!(
            should_rotate(&busy),
            Some(RotationReason::PacketBudget),
            "达到 2²⁴ 包必须轮换"
        );

        let jumped = RotationTriggers {
            epoch_jump: true,
            ..none
        };
        assert_eq!(
            should_rotate(&jumped),
            Some(RotationReason::EpochJump),
            "检测到 epoch 跳变必须触发轮换",
        );
        let manual_and_jump = RotationTriggers {
            manual: true,
            epoch_jump: true,
            ..none
        };
        assert_eq!(
            should_rotate(&manual_and_jump),
            Some(RotationReason::Manual),
            "手动触发优先级高于跳变",
        );

        let manual = RotationTriggers {
            manual: true,
            ..none
        };
        assert_eq!(
            should_rotate(&manual),
            Some(RotationReason::Manual),
            "手动触发优先（用户明确要求时不排队）"
        );
    }

    #[test]
    fn rotation_triggers_need_to_cross_the_boundary() {
        let almost = RotationTriggers {
            age: ROTATION_MAX_AGE - Duration::from_secs(1),
            packets: ROTATION_MAX_PACKETS - 1,
            manual: false,
            epoch_jump: false,
        };
        assert_eq!(should_rotate(&almost), None, "未达阈值不得轮换");
    }

    #[test]
    fn valid_rekey_request_is_accepted() {
        let payload = RekeyPayload {
            epoch: 2,
            new_pub: [7u8; 32],
            switch_at_seq: 100,
        };
        assert_eq!(
            handle_rekey_request(1, &payload),
            RotationStep::Respond {
                epoch: 2,
                switch_at_seq: 100,
            }
        );
    }

    #[test]
    fn non_forward_epoch_request_is_rejected() {
        let payload = RekeyPayload {
            epoch: 1,
            new_pub: [7u8; 32],
            switch_at_seq: 100,
        };
        assert!(
            matches!(
                handle_rekey_request(1, &payload),
                RotationStep::Reject { .. }
            ),
            "纪元未递增必须拒绝"
        );
    }

    #[test]
    fn valid_rekey_ack_switches() {
        let ack = RekeyAck {
            new_pub: [3u8; 32],
            switch_at_seq: 4242,
        };
        assert_eq!(
            handle_rekey_ack(1, &ack),
            RotationStep::Switch {
                epoch: 2,
                switch_at_seq: 4242,
            }
        );
    }

    #[test]
    fn invalid_rekey_ack_is_rejected() {
        let empty = RekeyAck {
            new_pub: [0u8; 32],
            switch_at_seq: 10,
        };
        assert!(matches!(
            handle_rekey_ack(1, &empty),
            RotationStep::Reject { .. }
        ));
        let zero_seq = RekeyAck {
            new_pub: [3u8; 32],
            switch_at_seq: 0,
        };
        assert!(matches!(
            handle_rekey_ack(1, &zero_seq),
            RotationStep::Reject { .. }
        ));
    }

    #[test]
    fn both_sides_derive_the_same_rotation_keys() {
        let initiator = hermitix_crypto::IdentityKeypair::generate().expect("生成发起方临时身份");
        let responder = hermitix_crypto::IdentityKeypair::generate().expect("生成响应方临时身份");
        let session_id = [9u8, 8, 7, 6];

        let initiator_keys = derive_rotation_keys(session_id, &initiator, responder.public_bytes())
            .expect("发起方派生");
        let responder_keys = derive_rotation_keys(session_id, &responder, initiator.public_bytes())
            .expect("响应方派生");

        assert_eq!(
            initiator_keys.input, responder_keys.input,
            "input 子密钥必须一致"
        );
        assert_eq!(initiator_keys.av, responder_keys.av, "av 子密钥必须一致");
        assert_eq!(initiator_keys.c2h, responder_keys.c2h, "c2h 子密钥必须一致");
        assert_eq!(initiator_keys.h2c, responder_keys.h2c, "h2c 子密钥必须一致");
    }

    #[test]
    fn rotation_keys_differ_for_different_peer_keys() {
        let a = hermitix_crypto::IdentityKeypair::generate().expect("生成身份");
        let b = hermitix_crypto::IdentityKeypair::generate().expect("生成身份");
        let c = hermitix_crypto::IdentityKeypair::generate().expect("生成身份");
        let session_id = [1u8, 1, 1, 1];
        let ka = derive_rotation_keys(session_id, &a, c.public_bytes()).expect("派生");
        let kb = derive_rotation_keys(session_id, &b, c.public_bytes()).expect("派生");
        assert_ne!(ka.input, kb.input, "不同私钥必须派生出不同的 input 子密钥");
        assert_ne!(ka.av, kb.av, "不同私钥必须派生出不同的 av 子密钥");
    }

    #[test]
    fn epoch_anomaly_classification_covers_all_cases() {
        assert_eq!(classify_epoch(5, Some(4), 5, true), EpochAnomaly::Current);
        assert_eq!(
            classify_epoch(5, Some(4), 4, true),
            EpochAnomaly::PreviousInWindow,
        );
        assert_eq!(
            classify_epoch(5, Some(4), 7, true),
            EpochAnomaly::Jump { from: 5, to: 7 },
        );
        assert_eq!(
            classify_epoch(5, Some(4), 4, false),
            EpochAnomaly::Rollback { from: 5, to: 4 },
        );
        assert_eq!(
            classify_epoch(5, None, 4, false),
            EpochAnomaly::Rollback { from: 5, to: 4 },
        );
    }

    #[test]
    fn epoch_window_counts_jumps() {
        let w = EpochWindow::default();
        assert_eq!(w.jump_count(), 0);
        assert_eq!(w.classify(7, 5), EpochAnomaly::Jump { from: 5, to: 7 });
        assert_eq!(w.jump_count(), 1, "跳变必须被计数 ✓");
        assert_eq!(w.classify(5, 5), EpochAnomaly::Current);
        assert_eq!(w.jump_count(), 1, "正常包不得计入跳变 ✓");
    }

    #[test]
    fn accepts_previous_epoch_within_window() {
        let w = EpochWindow::default();
        w.open(7, Duration::from_secs(60));
        assert!(w.accepts(8, 8), "当前纪元必须接受");
        assert!(w.accepts(7, 8), "窗口内上一纪元必须接受");
        assert!(w.is_open(), "窗口应处于开放态");
    }

    #[test]
    fn rejects_foreign_or_expired_epoch() {
        let w = EpochWindow::default();
        assert!(!w.accepts(7, 8), "未开窗口时上一纪元不得被接受");
        w.open(7, Duration::from_millis(0));
        assert!(!w.accepts(7, 8), "窗口已过期时上一纪元不得被接受");
        w.open(7, Duration::from_secs(60));
        assert!(!w.accepts(6, 8), "与上一纪元无关的纪元不得被接受");
        w.close();
        assert!(!w.accepts(7, 8), "显式关闭后不得再接受上一纪元");
    }
}
