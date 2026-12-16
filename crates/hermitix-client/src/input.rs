//! 输入发送（Client → Host）：SecureInputSender 句柄管理 + send 封装。
//!
//! 线格式/AEAD 加密/v2 事件门全部在 hermitix-transport 的 SecureInputSender
//! （secure.rs:543-584：serde_json → AEAD(input_key) → HXS1|stream=1|epoch|seq|len|密文，
//! send_tracked 回线 seq）；本模块只做 twin runtime.rs:127-149 句柄模式的抽取
//! （剥掉 UiMessage/i18n/显示与指令通道——那些不属客户端输入面）。
//!
//! InputDto → InputEvent 的映射在 bindings 层（P1b，设计裁决）：本 crate 只
//! 收 hermitix_core::InputEvent，不引入 DTO 类型。

use crate::sink::StatsCell;
use hermitix_core::{HermitixError, InputEvent, Result};
use hermitix_transport::secure::SecureInputSender;
use std::sync::{Arc, Mutex};

/// 输入发送器共享句柄（twin InputHandle 同模式：Arc<Mutex<Option<SecureInputSender>>>）。
/// 会话建立时置入，stop 清场后为 None；锁毒化按错误上抛（不 panic）。
pub(crate) type InputSenderHandle = Arc<Mutex<Option<SecureInputSender>>>;

/// 发送一个输入事件并回传线 seq（主机 Nack 以同一 seq 关联，v0.6 语义）。
pub(crate) fn send_input(
    handle: &InputSenderHandle,
    target: &str,
    stats: &StatsCell,
    event: &InputEvent,
) -> Result<u64> {
    let seq = {
        let mut guard = handle
            .lock()
            .map_err(|_| HermitixError::Protocol("输入发送器锁被污染".into()))?;
        match guard.as_mut() {
            Some(sender) => sender.send_tracked(event, target)?,
            None => {
                return Err(HermitixError::Protocol(
                    "输入通道未建立（会话未建立或已停止）".into(),
                ))
            }
        }
    };
    stats.bump_input_sent();
    Ok(seq)
}
