//! Windows 会话环境探测：给 GPU/输入失败补一句「为什么被拒」的可读证据。
//!
//! 现场定位（0x80070005 拒绝访问同时击中 DXGI DuplicateOutput、截屏与输入注入）
//! 反复指向同一结论：根因不在应用代码，而在**会话环境**——RDP 远程会话、
//! 锁屏、安全桌面（UAC/登录界面）下，桌面复制与跨进程输入注入都会被系统拒绝。
//! 本模块把环境差异固化成一句人话，供 runtime 失败分类与状态栏直接引用：
//! 用户据此即可自行恢复（回到本地控制台会话），而不是反复重启应用。
//!
//! M4-A（v0.3.6）：`host_session_state` 把同一套探测映射为协议语义的
//! [`HostSessionState`]，随握手 ACK 回传客户端，驱动 M4-B 登录引导卡片。
//!
//!（v0.12.0）凭证登录与「交还控制台」链路已整体移除；v0.13.0 起锁屏画面
//! 抓取改为**本进程内直抓**（用户裁决：不允许外部独立进程）——本模块只保留
//! 会话环境探测与提权态自检。

use crate::{tr, trf};
use hermitix_session::HostSessionState;

/// 当前会话环境的一句话描述（供失败日志 / 状态栏引用）。
/// v0.13.0：附带提权态（进程内抓锁屏画面的前置条件——已提权则直抓可用；
/// 未提权则引导用户到设置页做一次性授权）。
pub fn session_kind() -> String {
    let elevation = if is_elevated() {
        &tr!("sess.elevated")
    } else {
        &tr!("sess.normal")
    };
    if is_remote_session() {
        trf!(
            "sess.rdp",
            &[("id", &session_id().to_string()), ("e", elevation)]
        )
    } else if on_secure_desktop() {
        trf!("sess.secure", &[("e", elevation)])
    } else {
        trf!(
            "sess.console",
            &[("id", &session_id().to_string()), ("e", elevation)]
        )
    }
}

/// 快速判定：当前环境是否可做 DXGI 桌面复制与输入注入（本地控制台桌面 = true）。
/// RDP/锁屏/安全桌面 = false——此时 GPU 路径必然被拒，调用方应据此给出
/// 引导而不是静默降级（CPU 兜底 + 后台重试的策略见 runtime::run_host_capture）。
/// Windows 下仅测试引用（host_session_state 的 non-Windows 分支与单测）；
/// 加 allow 避免 bin 目标死代码警告（探测语义本身保留，勿删）。
#[allow(dead_code)]
pub fn desktop_automation_available() -> bool {
    !is_remote_session() && !on_secure_desktop()
}

/// 本机会话状态 → 协议语义（M4-A，v0.3.6）：主机侧 `HandshakeResponder`
/// 的状态探针（`fn` 指针，每次 accept 调一次）。远程会话优先判定——
/// RDP 内开锁屏时 `on_secure_desktop` 也可能为真，但 RDP 语义更贴近
/// 「桌面被远控占用/最小化即冻屏」的用户可操作步骤（回控制台会话）。
///
/// 非 Windows 平台无从探测桌面与远程会话：按 Unknown 保守回报
/// （客户端弹引导卡片但不误导「可用」），与协议「探测失败不当可用」一致。
pub fn host_session_state() -> HostSessionState {
    #[cfg(windows)]
    {
        if is_remote_session() {
            HostSessionState::RdpRemote
        } else if on_secure_desktop() {
            HostSessionState::SecureDesktop
        } else {
            HostSessionState::Available
        }
    }
    #[cfg(not(windows))]
    {
        let _ = desktop_automation_available();
        HostSessionState::Unknown
    }
}

// ---- Windows 实现 -------------------------------------------------------------

/// 当前物理控制台会话 ID（WTSGetActiveConsoleSessionId；无控制台时 u32::MAX）。
#[cfg(windows)]
pub fn is_remote_session() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

#[cfg(windows)]
pub fn on_secure_desktop() -> bool {
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, OpenInputDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS,
    };
    // 锁屏/安全桌面（UAC、登录界面）下，输入桌面是 Winlogon / Secure Desktop，
    // 普通进程 OpenInputDesktop 必得 ERROR_ACCESS_DENIED——与现场「拒绝访问」同源。
    // 成功路径必须 CloseDesktop：本函数是每次握手探针 + 每次凭证登录的
    // 高频调用，句柄每调用泄漏一只（USER 句柄进程配额约 1 万），长期运行
    // 的主机会把手柄耗尽（走查第四轮修复：闭包即还，行为不变）。
    //  scrutinee 先落变量再 match：`match unsafe { … } {` 在 Rust 语法里
    // 不可解析（块 scrutinee 与臂花括号歧义），必须断开写（走查第四轮踩记）。
    let opened = unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) };
    match opened {
        Ok(h) => {
            unsafe {
                let _ = CloseDesktop(h);
            };
            false
        }
        Err(_) => true,
    }
}

#[cfg(windows)]
fn session_id() -> u32 {
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    let mut id = 0u32;
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut id) }.is_ok() {
        id
    } else {
        0
    }
}

/// 当前进程是否已提权（管理员/UIAccess）（纯 Win32 查询，无副作用）：
/// TokenElevation 查询访问令牌的提升态。**用途**（v0.12.0 用户裁决
/// 「授权在第一次运行就做，不要在用的时候做」）：启动即自检，非提权且
/// 用户未拒绝过 → 立即以 runas 重启自身；已提权（含经计划任务 /RL HIGHEST
/// 拉起）→ 直接走人，后续 tscon/凭证登录全链不再有任何 UAC 弹窗。
/// 查询失败（令牌不可读等）保守按未提权处理——宁可多问一次。
#[cfg(windows)]
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token = HANDLE::default();
    // SAFETY：GetCurrentProcess 返回伪句柄（无需关闭）；OpenProcessToken
    // 只读查询当前进程令牌，失败即返回（按未提权处理）。
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened.is_err() {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut len = 0u32;
    // SAFETY：elevation 为 TOKEN_ELEVATION（u32 承载的布尔），len 传所需
    // 字节数；查询失败同样按未提权处理。句柄本函数开启、本函数关闭。
    let ok = unsafe {
        GetTokenInformation(
            token,
            windows::Win32::Security::TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    unsafe {
        let _ = CloseHandle(token);
    };
    ok.is_ok() && elevation.TokenIsElevated != 0
}

#[cfg(not(windows))]
pub fn is_remote_session() -> bool {
    false
}

#[cfg(not(windows))]
pub fn on_secure_desktop() -> bool {
    false
}

#[cfg(not(windows))]
fn session_id() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M4-A 探针（v0.3.6）：任何环境下都必须回报四态之一，且 reason 非空
    /// （客户端引导卡片直接消费它）；不断言具体落到哪一态——取决于测试机
    /// 当时是否处于 RDP/锁屏（CI 与开发机都各异）。
    #[test]
    fn host_session_state_is_one_of_four_with_readable_reason() {
        let s = host_session_state();
        assert!(matches!(
            s,
            HostSessionState::Available
                | HostSessionState::RdpRemote
                | HostSessionState::SecureDesktop
                | HostSessionState::Unknown
        ));
        assert!(!s.reason().is_empty());
    }

    /// 账号名归一（保留：winsession 其他探针仍可能消费）。
    #[test]
    fn session_kind_mentions_privilege_state() {
        let kind = session_kind();
        assert!(kind.contains("已提权") || kind.contains(&tr!("sess.normal")));
    }
}
