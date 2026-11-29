//! Windows 会话环境探测：给 GPU/输入失败补一句「为什么被拒」的可读证据。
//!
//! 现场定位（0x80070005 拒绝访问同时击中 DXGI DuplicateOutput、截屏与输入注入）
//! 反复指向同一结论：根因不在应用代码，而在**会话环境**——RDP 远程会话、
//! 锁屏、安全桌面（UAC/登录界面）下，桌面复制与跨进程输入注入都会被系统拒绝。
//! 本模块把环境差异固化成一句人话，供 runtime 失败分类与状态栏直接引用：
//! 用户据此即可自行恢复（回到本地控制台会话），而不是反复重启应用。

/// 当前会话环境的一句话描述（供失败日志 / 状态栏引用）。
pub fn session_kind() -> String {
    if is_remote_session() {
        format!("RDP 远程会话（会话 {}）", session_id())
    } else if on_secure_desktop() {
        "锁屏/安全桌面（UAC 或登录界面）".to_string()
    } else {
        format!("本地控制台会话（会话 {}）", session_id())
    }
}

/// 快速判定：当前环境是否可做 DXGI 桌面复制与输入注入（本地控制台桌面 = true）。
/// RDP/锁屏/安全桌面 = false——此时 GPU 路径必然被拒，调用方应据此给出
/// 引导而不是静默降级（CPU 兜底 + 后台重试的策略见 runtime::run_host_capture）。
pub fn desktop_automation_available() -> bool {
    !is_remote_session() && !on_secure_desktop()
}

// ---- Windows 实现 -------------------------------------------------------------

#[cfg(windows)]
pub fn is_remote_session() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

#[cfg(windows)]
pub fn on_secure_desktop() -> bool {
    use windows::Win32::System::StationsAndDesktops::{
        DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, OpenInputDesktop,
    };
    // 锁屏/安全桌面（UAC、登录界面）下，输入桌面是 Winlogon / Secure Desktop，
    // 普通进程 OpenInputDesktop 必得 ERROR_ACCESS_DENIED——与现场「拒绝访问」同源。
    let h = unsafe {
        OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_READOBJECTS,
        )
    };
    h.is_err()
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

// ---- 非 Windows 平台：统一报「本地控制台」（其他平台的会话语义另论）----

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