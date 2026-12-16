//! keepalive 心跳线程（twin runtime/client_start.rs:410-462 抽取版）。
//!
//! 每 2s 经同一加密输入通道发 InputEvent::Keepalive：主机超过 8s 收不到
//! 认证输入包即判对端死亡拆会话（twin io.rs:492）——keepalive 是会话存活
//! 的生命线，**核心自送、不上 FFI 面**（设计 §2.1 裁决）。
//!
//! 同线程还评估 §10 轮换触发（RotationTriggers：密钥年龄/包预算/纪元跳变；
//! client_start.rs:426-449 语义不变）：命中且无待确认记录 → 经命令通道发起。
//!
//! 与 twin 的一处差异：整段 2s 睡眠改为 100ms 分段——stop 后最多 100ms 退出，
//! join 干净迅速（测试门 ④）；心跳/评估节奏不变。

use crate::input::InputSenderHandle;
use crate::rotation::RotationState;
use hermitix_core::InputEvent;
use hermitix_transport::secure::{
    rotation::{should_rotate, RotationTriggers},
    SecureCommandSender,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 心跳间隔（twin 同源：2s；主机 8s 判死留 4 倍余量）。
const KEEPALIVE_INTERVAL: Duration = Duration::from_millis(2000);
/// 分段睡眠粒度：stop 响应上限。
const KEEPALIVE_POLL: Duration = Duration::from_millis(100);

/// keepalive 主循环（无返回值：发送失败静默，主机侧判死是最终裁决）。
/// 线程管线参数直传（单调用点）：拆参数结构体无行为收益，
/// 按 twin 管线惯例放行（client_frames.rs run_client_frames 同款 allow）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_keepalive(
    stop: Arc<AtomicBool>,
    session_done: Arc<AtomicBool>,
    input_handle: InputSenderHandle,
    target: String,
    rotation: Arc<RotationState>,
    rotation_packets: Arc<AtomicU64>,
    rotation_jumps: Arc<AtomicU64>,
    command_handle: Arc<Mutex<Option<SecureCommandSender>>>,
    key_started_at: Instant,
) {
    while !(stop.load(Ordering::Relaxed) || session_done.load(Ordering::Relaxed)) {
        // 分段睡眠：stop/session_done 后最多一个分段即退出。
        let mut slept = Duration::ZERO;
        while slept < KEEPALIVE_INTERVAL
            && !(stop.load(Ordering::Relaxed) || session_done.load(Ordering::Relaxed))
        {
            let step = KEEPALIVE_POLL.min(KEEPALIVE_INTERVAL - slept);
            std::thread::sleep(step);
            slept += step;
        }
        if stop.load(Ordering::Relaxed) || session_done.load(Ordering::Relaxed) {
            break;
        }
        // §10 轮换触发评估（twin client_start.rs:426-449 不变）。
        let triggers = RotationTriggers {
            age: key_started_at.elapsed(),
            packets: rotation_packets.load(Ordering::Relaxed),
            manual: false,
            epoch_jump: rotation_jumps.load(Ordering::Relaxed) > 0,
        };
        if should_rotate(&triggers).is_some() && !rotation.present() {
            match rotation.request(&command_handle, &target) {
                Ok(()) => tracing::info!("§10：自动触发密钥轮换"),
                Err(e) => tracing::warn!("§10：自动触发密钥轮换失败: {e}"),
            }
        }
        // 心跳发送：失败静默（网络抖动不应拆核心线程；下一拍重试）。
        let exited = {
            let mut guard = match input_handle.lock() {
                Ok(g) => g,
                Err(_) => break, // 锁毒化：线程退出（会话异常，分发线程会先行终断）
            };
            match guard.as_mut() {
                Some(sender) => {
                    let _ = sender.send(&InputEvent::Keepalive, &target);
                    false
                }
                None => true, // 输入通道已被清场（stop 后）：退出
            }
        };
        if exited {
            break;
        }
    }
}
