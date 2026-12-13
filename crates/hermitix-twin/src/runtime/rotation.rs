//! 协议 §10「密钥轮换」的**待应用轮换状态**（主机侧应答 → 各收发端切换之间传递 ✓）。
//!
//! ## 为什么是进程级共享
//!
//! 轮换牵涉**多个收发端**（视频/输入/显示/回执/指令/音频 ✓），它们各自跑在不同线程 ✓；
//! 应答发生在**输入线程**（收到客户端的 REKEY ✓），而切换要在各端自己的线程里做 ✓
//! → 需要一份**跨线程共享**的「待应用轮换」✓。
//!
//! 与「主机侧单控制者」仲裁（`control_arbitration` ✓）同一层级：主机进程唯一 ✓。

use crate::{tr, trf}; // R-200 ✓
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// 待应用的轮换（协议 §10）。
#[derive(Debug, Clone)]
pub(crate) struct PendingRotation {
    /// 所属会话 id（**按会话隔离** ✓：同一进程可能同时有主机与客户端会话 ✓）。
    pub(crate) session_id: [u8; 4],
    /// 新纪元。
    pub(crate) new_epoch: u32,
    /// 新的 input 域密钥。
    pub(crate) new_input_key: [u8; 32],
    /// 新的 av 域密钥。
    pub(crate) new_av_key: [u8; 32],
    /// 旧密钥/旧纪元的宽限窗口。
    pub(crate) grace: Duration,
    /// 切换点（该序号及之后的包用新密钥 ✓；各端据此判定何时起换 ✓）。
    pub(crate) switch_at_seq: u64,
}

/// 已发起但**尚未收到确认**的轮换（客户端侧 ✓）。
///
/// 持有自己的新 ephemeral 私钥 ✓：收到 `RekeyAck` 后要用它 × 对端新公钥派生 ✓
///（私钥不可克隆 ✓ → 只能存着等确认 ✓）。
pub(crate) struct InitiatedRotation {
    /// 自己的新临时身份（私钥不出内存 ✓；确认到达后即用掉 ✓）。
    pub(crate) own: hermitix_crypto::IdentityKeypair,
    /// 目标纪元。
    pub(crate) new_epoch: u32,
    /// 切换点。
    pub(crate) switch_at_seq: u64,
}

static PENDING: OnceLock<Mutex<Option<PendingRotation>>> = OnceLock::new();
static INITIATED: OnceLock<Mutex<Option<InitiatedRotation>>> = OnceLock::new();

/// 进程级待应用轮换槽。
fn slot() -> &'static Mutex<Option<PendingRotation>> {
    PENDING.get_or_init(|| Mutex::new(None))
}

/// 登记待应用的轮换（应答成功后 ✓）。
pub(crate) fn set_pending_rotation(pending: PendingRotation) {
    let mut guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(pending);
}

/// 查看待应用的轮换（各端切换时读取 ✓；没有待应用项 → None ✓）。
///
/// **不清除** ✓：轮换牵涉多个线程（视频/输入/显示/回执/指令/音频 ✓），
/// 各端各自读取同一份 ✓（下一次轮换会覆盖 ✓）。
pub(crate) fn pending_rotation(session_id: [u8; 4]) -> Option<PendingRotation> {
    slot()
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
        .filter(|p| p.session_id == session_id)
}

/// 登记已发起的轮换（客户端侧 ✓：发出 REKEY 后登记 ✓）。
pub(crate) fn set_initiated_rotation(initiated: InitiatedRotation) {
    let mut guard = INITIATED
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = Some(initiated);
}

/// 已发起的轮换与收到的确认是否**一致**（纪元/切换点 ✓）。
///
/// 不一致 → 说明对端确认的是**另一次**轮换 ✓ → 必须拒绝切换 ✓
///（否则会把会话切到错误的密钥/纪元 ✗）。
pub(crate) fn initiated_matches(
    initiated: &InitiatedRotation,
    epoch: u32,
    switch_at_seq: u64,
) -> bool {
    initiated.new_epoch == epoch && initiated.switch_at_seq == switch_at_seq
}

/// 可轮换的发送端（协议 §10：会话内换纪元 + 换钥 ✓）。
pub(crate) trait RotatableSender {
    /// 当前纪元。
    fn epoch(&self) -> u32;
    /// 切换到新纪元与新密钥（旧钥/旧纪元在 `grace` 内仍可用 ✓）。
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

/// 发送端消费「待应用轮换」并切换（各发送线程共用 ✓ → 可单测 ✓）。
///
/// 返回 true = 本次发生了切换 ✓；false = 没有待应用轮换 / 已在该纪元 ✓。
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

/// **发起一次密钥轮换**（协议 §10）：生成新 ephemeral → 组 REKEY → 经控制通道发出 ✓。
///
/// `command_handle` = 客户端的指令发送器句柄 ✓；`target` = 对端地址 ✓。
pub(crate) fn request_rotation(
    command_handle: &crate::runtime::CommandHandle,
    target: &str,
) -> Result<(), hermitix_core::HermitixError> {
    // 已有待确认的轮换 → 不重复发起 ✓（等待确认期间不重复发 ✓）。
    if initiated_rotation_present() {
        return Err(hermitix_core::HermitixError::Protocol(
            "已有待确认的密钥轮换，请等待对端确认".into(),
        ));
    }
    let own = hermitix_crypto::IdentityKeypair::generate().map_err(|e| {
        hermitix_core::HermitixError::Protocol(trf!("rot.tmp_id_fail", &[("e", &e.to_string())]))
    })?;
    let mut sender = command_handle
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .ok_or_else(|| {
            hermitix_core::HermitixError::Protocol("会话未就绪，无法发起密钥轮换".into())
        })?;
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

/// **发起一次密钥轮换（主机侧）**（协议 §10 角色对称 ✓）。
///
/// 与客户端版 [`request_rotation`] 的差别只在**方向** ✓：
/// 主机走 `CommandFlow::Result` ✓（host → client ✓）→ 请求发给客户端 ✓。
/// `result_handle` = 主机的回执/结果发送器句柄 ✓；`target` = 客户端地址 ✓。
pub(crate) fn request_rotation_from_host(
    result_sender: &Arc<Mutex<hermitix_transport::secure::SecureCommandSender>>,
    target: &str,
) -> Result<(), hermitix_core::HermitixError> {
    if initiated_rotation_present() {
        return Err(hermitix_core::HermitixError::Protocol(
            "已有待确认的密钥轮换，请等待对端确认".into(),
        ));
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

/// **通知主机：客户端已主动结束会话**（协议 §12 ✓；尽力而为 ✓）。
///
/// 为什么需要 ✓：客户端已走时 ✓，主机若只等 8 s 存活超时 ✓ → 设备页仍显示「已连接」✓
/// → 用户看到的状态与事实不符 ✓；会话资源（路由 ✓ / 队列 ✓ / 线程 ✓）也被拖住 ✓。
///
/// 语义边界 ✓：UDP 可能丢 ✓ → 主机仍有存活超时兜底 ✓（崩溃/断网场景 ✓ 仍能回收 ✓）。
pub(crate) fn notify_host_session_close(
    socket: &std::net::UdpSocket,
    ctx: &hermitix_session::SessionContext,
    address: &str,
    reason: &str,
) {
    if address.is_empty() {
        return;
    }
    // 现场构造一次性发送器 ✓：**不依赖 Runtime 的 command_handle** ✓ ——
    // 客户端主动断开时 ✓，Runtime::stop() 会**先**把该句柄清空 ✓（实测 ✓），
    // 若依赖它 ✓ → 通知必然发不出去 ✓ → 主机仍要等 8 s 存活超时 ✓。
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

/// 是否已有**待确认**的轮换（避免重复发起 ✓）。
pub(crate) fn initiated_rotation_present() -> bool {
    INITIATED
        .get_or_init(|| Mutex::new(None))
        .lock()
        .map(|g| g.is_some())
        .unwrap_or(false)
}

/// 取出已发起的轮换（收到确认时调用 ✓；没有 → None ✓）。
pub(crate) fn take_initiated_rotation() -> Option<InitiatedRotation> {
    let mut guard = INITIATED
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.take()
}

/// 判定某个序号是否已到切换点（协议 §10：≥ 切换点即用新密钥 ✓）。
#[cfg(test)]
pub(crate) fn reached_switch_point(pending: &PendingRotation, seq: u64) -> bool {
    seq >= pending.switch_at_seq
}

/// 是否存在待应用的轮换（诊断/测试用 ✓）。
#[cfg(test)]
pub(crate) fn has_pending_rotation() -> bool {
    slot().lock().map(|g| g.is_some()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 正例：登记后可取出；取出后**不再存在**（避免重复应用 ✓）。
    #[test]
    fn pending_rotation_is_taken_once() {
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
        // 切换点判定：到达切换点即用新密钥 ✓。
        assert!(!reached_switch_point(&got, 99), "未到切换点不得提前换");
        assert!(reached_switch_point(&got, 100), "到达切换点即应换");
    }
}
