//! 主机侧**控制权仲裁**（协议 §12）。
//!
//! ## 口径（协议原文）
//!
//! - 「**默认单控制者**：第二个请求 INPUT 的客户端触发 Host 端『接管请求』弹窗，
//!   5 s 内主人确认才切换；无响应则拒绝。」
//! - 「**控制者空闲 60 s 自动释放 INPUT**。」
//!
//! ## 本模块实现哪一半
//!
//! - **单控制者**：同一时刻只有一个客户端能控制主机；另一个的输入被**拒收**并回 Nack
//!   （带稳定错误码）——不让两台设备同时抢同一个键鼠。
//! - **空闲 60 s 自动释放**：当前控制器若 60 s 没有输入，控制权**自动让出**，
//!   另一台设备的输入随即被接受（无需主人确认——主人已经 60 s 没动它了）。
//!
//! 「接管请求」弹窗（主人主动把控制权交给另一台）是另一半，属 UI 交互，
//! 与本模块分开落地（本模块先给出可判定的仲裁结果与拒绝原因）。

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 控制器空闲多久后自动让出控制权（协议 §12：60 s）。
pub(crate) const CONTROLLER_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// 主机侧控制权状态（跨会话共享；由 Runtime 持有句柄）。
#[derive(Debug, Default)]
pub(crate) struct ControlState {
    /// 当前控制者的指纹（None = 还没有控制器）。
    controller: Option<String>,
    /// 控制器最近一次**被放行**的输入时刻（None = 未知 → 视为空闲）。
    last_input_at: Option<Instant>,
    /// 待主人确认的接管请求（协议 §12：5 s 内确认才切换）。
    pending: Option<PendingTakeover>,
}

/// 接管请求窗口（协议 §12：主人 5 s 内确认才切换；无响应则拒绝）。
pub(crate) const TAKEOVER_WINDOW: Duration = Duration::from_secs(5);

/// 待确认的接管请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingTakeover {
    /// 请求接管的客户端指纹。
    pub(crate) fingerprint: String,
    /// 请求截止时刻（超时即拒绝）。
    pub(crate) expires_at: Instant,
}

/// 仲裁结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ControlDecision {
    /// 放行。`took_over` = 这次是**从空闲控制器手里接管**（不是首次成为控制器）。
    Allow { took_over: bool },
    /// 拒绝：控制权在另一台**仍活跃**的设备手里。
    Deny { controller: String },
}

/// 纯函数：按协议 §12 判定某对端能否取得控制权（单测覆盖）。
pub(crate) fn decide_control(
    state: &mut ControlState,
    fingerprint: &str,
    now: Instant,
) -> ControlDecision {
    match state.controller.as_deref() {
        None => {
            state.controller = Some(fingerprint.to_string());
            state.last_input_at = Some(now);
            ControlDecision::Allow { took_over: false }
        }
        Some(current) if current == fingerprint => {
            state.last_input_at = Some(now);
            ControlDecision::Allow { took_over: false }
        }
        Some(current) => {
            let idle = state
                .last_input_at
                .map(|at| now.duration_since(at) >= CONTROLLER_IDLE_TIMEOUT)
                .unwrap_or(true);
            if idle {
                // 控制器已空闲 ≥60s → 自动让出（协议 §12）。
                state.controller = Some(fingerprint.to_string());
                state.last_input_at = Some(now);
                ControlDecision::Allow { took_over: true }
            } else {
                ControlDecision::Deny {
                    controller: current.to_string(),
                }
            }
        }
    }
}

/// 发起接管请求（协议 §12）：已有**未过期**请求 → 不重复发起（返回 None）；
/// 旧的已过期请求 → 清掉并以本次请求替换。
pub(crate) fn request_takeover(
    state: &mut ControlState,
    fingerprint: &str,
    now: Instant,
) -> Option<PendingTakeover> {
    if state.pending.as_ref().is_some_and(|p| now >= p.expires_at) {
        state.pending = None;
    }
    if state.pending.is_some() {
        return None;
    }
    let request = PendingTakeover {
        fingerprint: fingerprint.to_string(),
        expires_at: now + TAKEOVER_WINDOW,
    };
    state.pending = Some(request.clone());
    Some(request)
}

/// 主人确认接管请求：`allow=true` → 控制权切给请求方；拒绝或**超时** → 保持原控制器。
///
/// 返回 Some(新控制者的指纹) = 已切换；None = 拒绝/超时/无请求。
pub(crate) fn resolve_takeover(
    state: &mut ControlState,
    allow: bool,
    now: Instant,
) -> Option<String> {
    let pending = state.pending.take()?;
    if now >= pending.expires_at {
        // 超时 = 无响应 = 拒绝（协议 §12「无响应则拒绝」）。
        return None;
    }
    if !allow {
        return None;
    }
    state.controller = Some(pending.fingerprint.clone());
    state.last_input_at = Some(now);
    Some(pending.fingerprint)
}

/// 测试复位口（仅测试构建 ✓）：控制权是进程级全局 ✓ → 用例之间必须复位 ✓，
/// 否则「谁是控制器」会随用例执行顺序漂移 ✓（顺序依赖型偶发失败 ✓）。
#[cfg(test)]
pub(crate) fn reset_control_state_for_tests() {
    let mut guard = CONTROL_STATE
        .get_or_init(|| Mutex::new(ControlState::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = ControlState::default();
}

/// 进程级共享的控制权状态。
///
/// 为什么是全局单例：一台主机进程只服务一个主机身份（R-14 的已连接客户端表也是
/// 进程级共享句柄 ✓），「当前控制器」天然是**主机级**而非会话级状态；用全局单例
/// 免去给每条输入管线传参（传参会把它变成「每个会话一份」的伪状态 ✗）。
static CONTROL_STATE: OnceLock<Mutex<ControlState>> = OnceLock::new();

/// 主人确认接管请求（UI 调用）：`allow=true` → 控制权切给请求方。
/// 返回 Some(新控制者的指纹) = 已切换；None = 拒绝/超时/无请求。
pub(crate) fn confirm_takeover(allow: bool) -> Option<String> {
    let mut state = shared().lock().unwrap_or_else(|e| e.into_inner());
    resolve_takeover(&mut state, allow, Instant::now())
}

/// 取进程级控制权状态（输入线程按会话共用同一份 ✓）。
pub(crate) fn shared() -> &'static Mutex<ControlState> {
    CONTROL_STATE.get_or_init(|| Mutex::new(ControlState::default()))
}
