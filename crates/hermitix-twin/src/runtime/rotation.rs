//! ## 为什么是进程级共享
//!
//!

use crate::{tr, trf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// 待应用的轮换（协议 §10）。
#[derive(Debug, Clone)]
pub(crate) struct PendingRotation {
    pub(crate) session_id: [u8; 4],
    /// 新纪元。
    pub(crate) new_epoch: u32,
    /// 新的 input 域密钥。
    pub(crate) new_input_key: [u8; 32],
    /// 新的 av 域密钥。
    pub(crate) new_av_key: [u8; 32],
    /// 旧密钥/旧纪元的宽限窗口。
    pub(crate) grace: Duration,
    pub(crate) switch_at_seq: u64,
}

pub(crate) struct InitiatedRotation {
    pub(crate) own: hermitix_crypto::IdentityKeypair,
    /// 目标纪元。
    pub(crate) new_epoch: u32,
    /// 切换点。
    pub(crate) switch_at_seq: u64,
}

static PENDING: OnceLock<Mutex<Option<PendingRotation>>> = OnceLock::new();
static INITIATED: OnceLock<Mutex<Option<InitiatedRotation>>> = OnceLock::new();

/// 测试期 §10 全局槽（PENDING/INITIATED）的**进程级独占锁**：两个槽是进程级
/// OnceLock，多个测试文件并行 set/take 会互染（tests_iso::TEST_HOME_LOCK 同款
/// 模式——要互斥的是进程级全局资源）。生产路径不持此锁。
#[cfg(test)]
pub(crate) static ROTATION_SLOT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 进程级待应用轮换槽。
fn slot() -> &'static Mutex<Option<PendingRotation>> {
    PENDING.get_or_init(|| Mutex::new(None))
}

pub(crate) fn set_pending_rotation(pending: PendingRotation) {
    let mut guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(pending);
}

pub(crate) fn pending_rotation(session_id: [u8; 4]) -> Option<PendingRotation> {
    slot()
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
        .filter(|p| p.session_id == session_id)
}

pub(crate) fn set_initiated_rotation(initiated: InitiatedRotation) {
    let mut guard = INITIATED
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = Some(initiated);
}

pub(crate) fn initiated_matches(
    initiated: &InitiatedRotation,
    epoch: u32,
    switch_at_seq: u64,
) -> bool {
    initiated.new_epoch == epoch && initiated.switch_at_seq == switch_at_seq
}

pub(crate) trait RotatableSender {
    /// 当前纪元。
    fn epoch(&self) -> u32;
    fn switch_to(&mut self, new_epoch: u32, new_key: [u8; 32], grace: Duration);
}

impl RotatableSender for hermitix_transport::secure::SecureFrameSender {
    fn epoch(&self) -> u32 {
        self.epoch()
    }
    fn switch_to(&mut self, new_epoch: u32, new_key: [u8; 32], grace: Duration) {
        self.switch_to(new_epoch, new_key, grace);
    }
}

impl RotatableSender for hermitix_transport::secure::SecureAudioSender {
    fn epoch(&self) -> u32 {
        self.epoch()
    }
    fn switch_to(&mut self, new_epoch: u32, new_key: [u8; 32], grace: Duration) {
        self.switch_to(new_epoch, new_key, grace);
    }
}

// D2 修复（P1c）：输入域三发送器也实现 RotatableSender——trait 覆盖全部五种
// 长生命周期发送器类型（frame/audio/input/command/display），switch_input_senders
// 经 trait 统一切换。

impl RotatableSender for hermitix_transport::secure::SecureInputSender {
    fn epoch(&self) -> u32 {
        self.epoch()
    }
    fn switch_to(&mut self, new_epoch: u32, new_key: [u8; 32], grace: Duration) {
        self.switch_to(new_epoch, new_key, grace);
    }
}

impl RotatableSender for hermitix_transport::secure::SecureCommandSender {
    fn epoch(&self) -> u32 {
        self.epoch()
    }
    fn switch_to(&mut self, new_epoch: u32, new_key: [u8; 32], grace: Duration) {
        self.switch_to(new_epoch, new_key, grace);
    }
}

impl RotatableSender for hermitix_transport::secure::SecureDisplaySender {
    fn epoch(&self) -> u32 {
        self.epoch()
    }
    fn switch_to(&mut self, new_epoch: u32, new_key: [u8; 32], grace: Duration) {
        self.switch_to(new_epoch, new_key, grace);
    }
}

/// 切换一个「可能不在场」的输入域发送器句柄：None（会话未建立/已释放）跳过
/// ——与 hermitix-client apply_switch 的 `if let Some(s)` 守卫同口径。泛型上下
/// 文中经 RotatableSender trait 分派。
fn switch_handle_if_present<S: RotatableSender>(
    handle: &Mutex<Option<S>>,
    epoch: u32,
    key: [u8; 32],
    grace: Duration,
) {
    if let Ok(mut g) = handle.lock() {
        if let Some(s) = g.as_mut() {
            s.switch_to(epoch, key, grace);
        }
    }
}

/// 客户端输入域发送器对称切换（D2 修复，hermitix-client dispatch.rs
/// apply_switch 模式）。
///
/// 客户端 §10 切换点在 av 域接收器切换之后，把 input/display/command 发送器
/// 同点切到新纪元 + input 域新钥——与主机侧（io.rs:394-403）对称。旧实现只
/// 切 av 域接收器，输入域发送器留在旧纪元旧钥（new_input_key 设而不用）；
/// KEY_ROTATION_GRACE 后主机拒收旧钥输入/指令/显示切换包——多轮轮换静默失效。
///
/// `command` 为 None（调用方无指令通道）= 跳过该句柄，其余照常切换。
pub(crate) fn switch_input_senders(
    input: &crate::runtime::InputHandle,
    display: &crate::runtime::DisplayHandle,
    command: Option<&crate::runtime::CommandHandle>,
    epoch: u32,
    input_key: [u8; 32],
    grace: Duration,
) {
    switch_handle_if_present(input, epoch, input_key, grace);
    switch_handle_if_present(display, epoch, input_key, grace);
    if let Some(ch) = command {
        switch_handle_if_present(ch, epoch, input_key, grace);
    }
}

/// 主机发起 §10 之确认到达后，主机自身在登记 pending 的同点对称切换
/// （D2 发现 a 修复，P1c 条目 4；与客户端发起分支 io.rs 的接收器切换同款，
/// 也是 [`switch_input_senders`] 的主机侧对应物）。输入/指令/显示接收器 ←
/// new_input_key；指令回执/显示回执发送器 ← new_av_key。旧实现只登记 pending、
/// 不切主机自己的接收器——自动轮换（24h/2^24 包/epoch 跳变）场景主机留旧钥：
/// 客户端新钥输入被 epoch 跳变拒收（静默失效）、客户端侧视频也在宽限后饿死。
///
/// 登记后读不到待应用项 = warn + 不切换（早退）。
#[allow(clippy::too_many_arguments)] // 7 参：管线参数直传（run_host_input 同范式）。
pub(crate) fn apply_host_rotation_switch(
    receiver: &mut hermitix_transport::secure::SecureInputReceiver,
    cmd_rx: &mut hermitix_transport::secure::SecureCommandReceiver,
    cmd_result_tx: &Arc<Mutex<hermitix_transport::secure::SecureCommandSender>>,
    disp_rx: &mut hermitix_transport::secure::SecureDisplayReceiver,
    disp_result_tx: &mut hermitix_transport::secure::SecureDisplaySender,
    nack_tx: &Arc<Mutex<hermitix_transport::secure::SecureNackSender>>,
    session_id: [u8; 4],
) {
    let Some(pending) = pending_rotation(session_id) else {
        tracing::warn!("§10：轮换登记后读不到待应用项");
        return;
    };
    let grace = pending.grace;
    receiver.switch_to(pending.new_epoch, pending.new_input_key, grace);
    cmd_rx.switch_to(pending.new_epoch, pending.new_input_key, grace);
    disp_rx.switch_to(pending.new_epoch, pending.new_input_key, grace);
    {
        let mut sender = cmd_result_tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        sender.switch_to(pending.new_epoch, pending.new_av_key, grace);
    }
    disp_result_tx.switch_to(pending.new_epoch, pending.new_av_key, grace);
    // D2 发现 f 修复（P1c 条目 8）：Nack 发送器随会话轮换 av 钥（host→client
    // Nack 流，av 域）——否则轮换后 Nack 仍用旧钥/旧纪元，宽限后客户端解不出。
    {
        let mut sender = nack_tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        sender.switch_to(pending.new_epoch, pending.new_av_key, grace);
    }
    // D2 发现 h 修复（P1c 条目 9）：轮换完成即重置跳变计数——触发本轮的异常已
    // 处理；粘性计数会让后续正常包继续触发（churn）。触发侧读输入接收器的
    // epoch_jump_count（io.rs RotationTriggers）。
    receiver.reset_epoch_jump_count();
}

/// 主机发起 §10 之确认到达的处理（D2 发现 a 修复，P1c 条目 4；按规则 22 从 io.rs
/// 的 RekeyAck 分支拆出）。校验（发起记录双匹配）→ 派生新钥 → 登记 pending →
/// [`apply_host_rotation_switch`] 主机自身对称切换。校验不过 = warn + return
/// （调用方继续循环，与拆出前的 continue 同语义）。
#[allow(clippy::too_many_arguments)] // 8 参：管线参数直传（run_host_input 同范式）。
pub(crate) fn handle_host_rekey_ack(
    ctx: &hermitix_session::SessionContext,
    ack: &hermitix_core::RekeyAck,
    receiver: &mut hermitix_transport::secure::SecureInputReceiver,
    cmd_rx: &mut hermitix_transport::secure::SecureCommandReceiver,
    cmd_result_tx: &Arc<Mutex<hermitix_transport::secure::SecureCommandSender>>,
    disp_rx: &mut hermitix_transport::secure::SecureDisplayReceiver,
    disp_result_tx: &mut hermitix_transport::secure::SecureDisplaySender,
    nack_tx: &Arc<Mutex<hermitix_transport::secure::SecureNackSender>>,
) {
    // D2 发现 g 修复（P1c 条目 6）：确认的新纪元必须按接收器活值算（客户端侧
    // 条目 3 修复同构——hermitix-client dispatch.rs targets_epoch）。静态握手纪元
    // ctx.epoch 会让第二轮起与发起记录失配（initiated.new_epoch =
    // cmd_result_tx.epoch()+1 随轮次递增，ctx.epoch 恒 1 → 拒切 → 主机/客户端
    // 纪元分歧，输入静默失效）。首轮行为与旧代码一致（活值 = 握手纪元）。
    let current_epoch = receiver.epoch();
    let step = hermitix_transport::secure::rotation::handle_rekey_ack(current_epoch, ack);
    match step {
        hermitix_transport::secure::rotation::RotationStep::Switch {
            epoch,
            switch_at_seq,
        } => {
            let Some(initiated) = take_initiated_rotation() else {
                tracing::warn!("§10：收到轮换确认但主机没有对应的已发起记录");
                return;
            };
            if !initiated_matches(&initiated, epoch, switch_at_seq) {
                tracing::warn!("§10：轮换确认与主机已发起记录不一致（拒绝切换）");
                return;
            }
            let keys = match hermitix_transport::secure::rotation::derive_rotation_keys(
                ctx.session_id,
                &initiated.own,
                ack.new_pub,
            ) {
                Ok(keys) => keys,
                Err(e) => {
                    tracing::warn!("§10：轮换密钥派生失败: {e}");
                    return;
                }
            };
            set_pending_rotation(PendingRotation {
                session_id: ctx.session_id,
                new_epoch: epoch,
                new_input_key: keys.input,
                new_av_key: keys.av,
                grace: hermitix_crypto::KEY_ROTATION_GRACE,
                switch_at_seq,
            });
            tracing::info!(
                "§10：主机已切换会话密钥（纪元 {} → {}，切换点 seq {}）",
                current_epoch,
                epoch,
                switch_at_seq,
            );
            // D2 发现 a 修复：确认到达后主机自身同点对称切换（客户端发起分支
            // 同款；tests_host_rotation 回归钉死）。pending 读不到时函数内部已 warn，
            // 两种结果的控制流相同（本臂到此结束）——不需返回值分叉。
            apply_host_rotation_switch(
                receiver,
                cmd_rx,
                cmd_result_tx,
                disp_rx,
                disp_result_tx,
                nack_tx,
                ctx.session_id,
            );
        }
        hermitix_transport::secure::rotation::RotationStep::Reject { reason } => {
            tracing::warn!("§10：轮换确认被拒（{reason}）");
        }
        hermitix_transport::secure::rotation::RotationStep::Respond { .. } => {
            tracing::warn!("§10：主机侧不应收到轮换请求（协议方向错配）");
        }
    }
}

pub(crate) fn apply_pending_to<S: RotatableSender>(sender: &mut S, session_id: [u8; 4]) -> bool {
    let Some(pending) = pending_rotation(session_id) else {
        return false;
    };
    if pending.new_epoch == sender.epoch() {
        return false;
    }
    sender.switch_to(pending.new_epoch, pending.new_av_key, pending.grace);
    true
}

pub(crate) fn request_rotation(
    command_handle: &crate::runtime::CommandHandle,
    target: &str,
) -> Result<(), hermitix_core::HermitixError> {
    if initiated_rotation_present() {
        return Err(hermitix_core::HermitixError::Protocol(tr!(
            "rot.pending_exists"
        )));
    }
    let own = hermitix_crypto::IdentityKeypair::generate().map_err(|e| {
        hermitix_core::HermitixError::Protocol(trf!("rot.tmp_id_fail", &[("e", &e.to_string())]))
    })?;
    let mut sender = command_handle
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .ok_or_else(|| hermitix_core::HermitixError::Protocol(tr!("rot.no_session")))?;
    let new_epoch = sender.epoch().wrapping_add(1);
    let switch_at_seq = sender.seq().wrapping_add(1);
    let payload = hermitix_transport::secure::rekey::RekeyPayload {
        epoch: new_epoch,
        new_pub: own.public_bytes(),
        switch_at_seq,
    };
    let result = sender.send_rekey(&payload.to_hex(), target);
    *command_handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(sender);
    result?;
    set_initiated_rotation(InitiatedRotation {
        own,
        new_epoch,
        switch_at_seq,
    });
    Ok(())
}

pub(crate) fn request_rotation_from_host(
    result_sender: &Arc<Mutex<hermitix_transport::secure::SecureCommandSender>>,
    target: &str,
) -> Result<(), hermitix_core::HermitixError> {
    if initiated_rotation_present() {
        return Err(hermitix_core::HermitixError::Protocol(tr!(
            "rot.pending_exists"
        )));
    }
    let own = hermitix_crypto::IdentityKeypair::generate().map_err(|e| {
        hermitix_core::HermitixError::Protocol(trf!("rot.tmp_id_fail", &[("e", &e.to_string())]))
    })?;
    let mut sender = result_sender.lock().unwrap_or_else(|e| e.into_inner());
    let new_epoch = sender.epoch().wrapping_add(1);
    let switch_at_seq = sender.seq().wrapping_add(1);
    let payload = hermitix_transport::secure::rekey::RekeyPayload {
        epoch: new_epoch,
        new_pub: own.public_bytes(),
        switch_at_seq,
    };
    sender.send_rekey_to_client(&payload.to_hex(), target)?;
    set_initiated_rotation(InitiatedRotation {
        own,
        new_epoch,
        switch_at_seq,
    });
    Ok(())
}

pub(crate) fn notify_host_session_close(
    socket: &std::net::UdpSocket,
    ctx: &hermitix_session::SessionContext,
    address: &str,
    reason: &str,
) {
    if address.is_empty() {
        return;
    }
    let socket = match socket.try_clone() {
        Ok(s) => Arc::new(s),
        Err(e) => {
            tracing::warn!("§12：会话关闭通知无法复制 socket（尽力而为 ✓）: {e}");
            return;
        }
    };
    let mut sender = hermitix_transport::secure::SecureCommandSender::shared(
        socket.clone(),
        ctx.clone(),
        hermitix_transport::secure::CommandFlow::Command,
    );
    let cmd = hermitix_core::HostCommand::SessionClose {
        reason: reason.to_string(),
    };
    if let Err(e) = sender.send_command(&cmd, address) {
        tracing::warn!("§12：会话关闭通知发送失败（尽力而为 ✓）: {e}");
    }
}

pub(crate) fn initiated_rotation_present() -> bool {
    INITIATED
        .get_or_init(|| Mutex::new(None))
        .lock()
        .map(|g| g.is_some())
        .unwrap_or(false)
}

pub(crate) fn take_initiated_rotation() -> Option<InitiatedRotation> {
    let mut guard = INITIATED
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.take()
}

#[cfg(test)]
pub(crate) fn reached_switch_point(pending: &PendingRotation, seq: u64) -> bool {
    seq >= pending.switch_at_seq
}

#[cfg(test)]
pub(crate) fn has_pending_rotation() -> bool {
    slot().lock().map(|g| g.is_some()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_rotation_is_taken_once() {
        // §10 全局槽进程级独占（并行测试文件互染防护；tests_rotation_multi 同款）。
        let _slot_guard = ROTATION_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let pending = PendingRotation {
            session_id: [7u8, 7, 7, 7],
            new_epoch: 2,
            new_input_key: [1u8; 32],
            new_av_key: [2u8; 32],
            grace: Duration::from_secs(60),
            switch_at_seq: 100,
        };
        set_pending_rotation(pending.clone());
        assert!(has_pending_rotation());
        let got = pending_rotation([7u8, 7, 7, 7]).expect("应取到待应用轮换");
        assert_eq!(got.new_epoch, 2);
        assert_eq!(got.switch_at_seq, 100);
        assert!(
            has_pending_rotation(),
            "待应用轮换应仍在（各线程各自读取 ✓）"
        );
        assert!(!reached_switch_point(&got, 99), "未到切换点不得提前换");
        assert!(reached_switch_point(&got, 100), "到达切换点即应换");
    }
}
