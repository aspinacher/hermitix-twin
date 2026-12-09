//! 单实例控制（Windows）：命名互斥体 + 既有主窗口置前。
//!
//! 背景（双窗口根因）：
//! 1. **进程级失控**：GTK4/GApplication 依靠会话 D-Bus 把「第二次启动」转发给
//!    首个进程。Windows 桌面环境通常没有会话 D-Bus，远程激活不生效，第二次
//!    启动会独立成为一个新进程并各自 `connect_activate` → 各开一个窗口
//!    （例如先后点击桌面快捷方式与开始菜单快捷方式、或手快双击两下）。
//! 2. **进程内重复 activate**：即使远程激活可用（有 D-Bus 的登录会话），首个
//!    进程会收到第二次 `activate` 信号；若处理器无条件 `build_ui`，就会在同一
//!    进程里再建一个窗口。
//!
//! 本模块负责第 1 层兜底（进程级）；第 2 层由 `main.rs` 的 `connect_activate`
//! 单窗口守卫负责。两层叠加后任何触发场景都只保留一个主窗口。

/// 返回 `true` = 检测到已有实例在运行（其窗口已被置前，调用方应直接退出）。
/// 返回 `false` = 本进程抢到单实例锁，可正常启动。
#[cfg(windows)]
pub fn another_instance_running() -> bool {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    /// 命名互斥体（Local\ 会话命名空间：按用户会话隔离，per-user 应用足够）。
    const MUTEX_NAME: &str = "hermitix-twin-single-instance";
    /// 主窗口标题（与 main.rs 中 ApplicationWindow title 一致）。
    const WINDOW_TITLE: &str = "Hermitix Twin";
    /// 等既有实例主窗口就绪的最长时间（100ms × 20）。
    const FOCUS_WAIT_ROUNDS: u32 = 20;

    // 注意：CreateMutexW 无论互斥体是否已存在都返回 Ok；必须紧接着取
    // GetLastError 判断是否 ERROR_ALREADY_EXISTS。HANDLE 是 Copy 且无 Drop：
    // 不调用 CloseHandle，互斥体即保持到本进程退出（由内核回收）。
    unsafe {
        match CreateMutexW(None, true, &HSTRING::from(MUTEX_NAME)) {
            Ok(_) => {
                if GetLastError() != ERROR_ALREADY_EXISTS {
                    // 抢到锁：本进程成为单实例持有者，正常启动。
                    return false;
                }
                // 互斥体已存在 = 已有实例在运行，走下方的窗口聚焦逻辑。
            }
            Err(_) => return false, // 创建失败不阻断启动（降级为无单实例保护）
        }
    }

    // 已有实例在运行：等它的主窗口创建完成后置前（刚启动时窗口可能尚未 ready）。
    for _ in 0..FOCUS_WAIT_ROUNDS {
        unsafe {
            if let Ok(hwnd) = FindWindowW(None, &HSTRING::from(WINDOW_TITLE)) {
                if !hwnd.0.is_null() {
                    let _ = ShowWindow(hwnd, SW_RESTORE); // 最小化时先还原
                    let _ = SetForegroundWindow(hwnd);
                    tracing::info!("单实例：已聚焦正在运行的 Hermitix Twin 窗口");
                    return true;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // 窗口句柄始终没找到（极端时序）：仍退出以避免双实例，用户从任务栏点首窗口即可。
    tracing::warn!("单实例：检测到已有实例但未找到其窗口句柄，本进程退出");
    true
}

/// 非 Windows 平台：依靠 GApplication 自身的唯一性（会话 D-Bus 远程激活）。
#[cfg(not(windows))]
pub fn another_instance_running() -> bool {
    false
}
