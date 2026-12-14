//! ## 为什么是进程级共享
//!
//!

use crate::trf;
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
