//! §10 密钥轮换——客户端侧状态（twin runtime/rotation.rs 的平台无关抽取版）。
//!
//! 与 twin 的两处差异（都是抽取版的修正，不是语义变更）：
//! 1. **实例级状态**：twin 用进程级 OnceLock 槽（多会话共享、按 session_id 过滤）；
//!    hermitix-client 一个 MediaSession 一个管线，状态由会话持有并注入线程，
//!    无进程级共享（测试并行互不染）。
//! 2. **输入域发送器一并切换**：twin 客户端轮换只切 av 域接收器，输入/指令
//!    发送器留在旧纪元旧密钥（下一次输入包 AAD 与主机不一致——多轮轮换即失效）；
//!    抽取版在 apply_switch 里把 input/command 发送器切到新纪元 + input 域新钥，
//!    与主机侧（io.rs:394-403 全量切换）对称。单轮行为与 twin 完全一致。
//!
//! 轮换流程（协议 §10，与 twin client_frames.rs:252-404 同构）：
//! - 本端发起：keepalive 线程评估触发 → request() 经命令通道发 Rekey，登记
//!   initiated；收到主机 RekeyAck 后分发线程 take+matches 校验 → 派生新钥 → 全量切换。
//! - 主机发起：分发线程收 HostCommand::Rekey → 生成临时身份 → 回 RekeyAck → 全量切换。

use hermitix_core::{HermitixError, Result, RekeyAck};
use hermitix_crypto::IdentityKeypair;
use hermitix_transport::secure::{rotation::RotationStep, SecureCommandSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 本端已发起、等待主机 RekeyAck 确认的轮换。
pub(crate) struct InitiatedRotation {
    /// 本端新生成的临时身份（DH 对端新公钥派生会话钥用）。
    pub(crate) own: IdentityKeypair,
    /// 目标纪元。
    pub(crate) new_epoch: u32,
    /// 切换点（命令通道 seq）。
    pub(crate) switch_at_seq: u64,
}

/// 客户端轮换状态：keepalive 线程发起（登记 initiated），分发线程消费。
#[derive(Default)]
pub(crate) struct RotationState {
    initiated: Mutex<Option<InitiatedRotation>>,
}

impl RotationState {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 是否已有待确认的发起记录（有则不再重复发起，twin 同语义）。
    pub(crate) fn present(&self) -> bool {
        self.initiated
            .lock()
            .map(|g| g.is_some())
            .unwrap_or(false)
    }

    /// 取走发起记录（RekeyAck 校验用；取走即清空）。
    pub(crate) fn take(&self) -> Option<InitiatedRotation> {
        let mut guard = self
            .initiated
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.take()
    }

    /// 发起记录与收到的确认是否一致（纪元 + 切换点双匹配，防串话）。
    pub(crate) fn matches(
        initiated: &InitiatedRotation,
        step: &RotationStep,
    ) -> bool {
        match step {
            RotationStep::Switch {
                epoch,
                switch_at_seq,
            } => initiated.new_epoch == *epoch && initiated.switch_at_seq == *switch_at_seq,
            _ => false,
        }
    }

    /// 主动发起轮换：经命令通道发 Rekey（input_key 域），成功后登记发起记录。
    /// twin request_rotation 语义（client_start.rs:439 调用点）：发送器借出→发送→归还。
    pub(crate) fn request(
        &self,
        command: &Arc<Mutex<Option<SecureCommandSender>>>,
        target: &str,
    ) -> Result<()> {
        if self.present() {
            return Err(HermitixError::Protocol(
                "已有待确认的密钥轮换发起记录".into(),
            ));
        }
        let own = IdentityKeypair::generate()
            .map_err(|e| HermitixError::Protocol(format!("生成轮换临时身份失败: {e}")))?;
        let mut guard = command
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut sender = guard
            .take()
            .ok_or_else(|| HermitixError::Protocol("命令通道不可用（会话未建立）".into()))?;
        let new_epoch = sender.epoch().wrapping_add(1);
        let switch_at_seq = sender.seq().wrapping_add(1);
        let payload = hermitix_transport::secure::rekey::RekeyPayload {
            epoch: new_epoch,
            new_pub: own.public_bytes(),
            switch_at_seq,
        };
        let result = sender.send_rekey(&payload.to_hex(), target);
        *guard = Some(sender);
        result?;
        *self
            .initiated
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(InitiatedRotation {
            own,
            new_epoch,
            switch_at_seq,
        });
        Ok(())
    }
}

/// 切换后的宽限窗（旧密钥/旧纪元在窗内仍可解，twin 同源：crypto::KEY_ROTATION_GRACE）。
pub(crate) const ROTATION_GRACE: Duration = hermitix_crypto::KEY_ROTATION_GRACE;

/// 主机轮换请求的应答帧（RekeyAck）构造辅助。
pub(crate) fn rekey_ack(own: &IdentityKeypair, switch_at_seq: u64) -> RekeyAck {
    RekeyAck {
        new_pub: own.public_bytes(),
        switch_at_seq,
    }
}
