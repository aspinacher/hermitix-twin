//! 系统托盘（Windows 通知区域小图标）：点关闭按钮后隐藏主窗口，应用继续
//! 在托盘运行；左键/双击恢复窗口，右键菜单提供「显示主窗口 / 退出」。
//!
//! 设计要点：
//! 1. **独立线程 + 自有消息窗口**：托盘回调消息由 explorer 发往本窗口，必须有
//!    消息泵在等。专用线程跑 GetMessageW 循环，不占用 GTK 主循环——GDK win32
//!    只翻译自己创建窗口的消息，外来窗口的消息它看不见。
//! 2. **消息只出不进**：托盘线程持 `async_channel::Sender<UiMessage>`，只发
//!    `TrayShow` / `TrayQuit` 两个 Send 值回主线程（项目既有铁律：后台线程
//!    严禁持 Rc<App>，一切 UI 变更走 UiMessage）。
//! 3. **无新增第三方依赖**：直接 `Shell_NotifyIconW` + Win32 菜单；图标取
//!    `assets/hermitix.ico`（include_bytes 内嵌，写临时文件后 LR_LOADFROMFILE），
//!    失败兜底 LoadIconW 的 IDI_APPLICATION。
//! 4. **任务栏重建自愈**：注册 `TaskbarCreated` 广播，explorer 重启后自动补挂。
//! 5. **非 Windows 平台**：`start()` 恒返回 None，调用方退化为任务栏最小化。

use crate::runtime::UiMessage;

/// 托盘句柄：持有托盘消息窗口句柄，仅用于 shutdown；其余操作全部在托盘线程内完成。
/// 句柄存为 isize：跨线程传窗口句柄不穿透具体类型，shutdown 时按位重建 HWND。
#[derive(Debug)]
pub struct TrayHandle {
    hwnd: isize,
}

impl TrayHandle {
    /// 启动托盘图标。返回 None = 当前平台不支持或启动失败（调用方应退化为
    /// 任务栏最小化；失败只影响最小化形态，不影响推流）。
    ///
    /// `tx` 仅用于向主线程转发「恢复 / 退出」两个用户意图。
    pub fn start(tx: async_channel::Sender<UiMessage>) -> Option<Self> {
        #[cfg(windows)]
        {
            start_windows(tx)
        }
        #[cfg(not(windows))]
        {
            let _ = tx;
            None
        }
    }

    /// 请求托盘线程拆除图标并退出（幂等；重复调用无副作用）。
    pub fn shutdown(&self) {
        #[cfg(windows)]
        {
            if self.hwnd == 0 {
                return;
            }
            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
            unsafe {
                let _ = PostMessageW(
                    HWND(self.hwnd as *mut std::ffi::c_void),
                    WM_TRAYEXIT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        #[cfg(not(windows))]
        {
            let _ = self;
        }
    }
}

// ---- Windows 实现 -------------------------------------------------------------
//
// 说明：wndproc / add_icon / remove_icon 等辅助函数都必须是模块级（而非嵌套在
// start_windows 内）：extern "system" 窗口过程不能捕获外层函数作用域。

/// 托盘回调消息类型（注册在 uCallbackMessage 上；explorer 交互时发到本窗口）。
#[cfg(windows)]
const WM_TRAYICON: u32 = 0x8000 + 1; // WM_APP + 1
/// 应用内自定义消息：要求托盘线程拆除图标并退出（主线程 shutdown 时发）。
#[cfg(windows)]
const WM_TRAYEXIT: u32 = 0x8000 + 2;
/// 右键菜单项 ID（TPM_RETURNCMD 的返回值即选中项 id）。
#[cfg(windows)]
const MENU_SHOW: usize = 2001;
#[cfg(windows)]
const MENU_QUIT: usize = 2002;
/// 工具提示（通知区域图标悬停文案；NOTIFYICONDATAW.szTip 上限 128 个 UTF-16 单元）。
#[cfg(windows)]
const TOOLTIP: &str = "Hermitix Twin — 单击恢复窗口";
/// 消息窗口类名（进程内唯一即可）。
#[cfg(windows)]
const CLASS_NAME: &str = "HermitixTrayWindow";
/// 内嵌托盘图标（与 exe 图标同源；打包/开发模式均可用，不依赖 assets 目录在场）。
#[cfg(windows)]
const ICON_BYTES: &[u8] = include_bytes!("../../../assets/hermitix.ico");

/// 托盘线程 → 自有窗口过程的回传通道（wndproc 与线程同线程，静态可达）。
#[cfg(windows)]
static TRAY_TX: std::sync::OnceLock<async_channel::Sender<UiMessage>> = std::sync::OnceLock::new();
/// `TaskbarCreated` 广播消息 id（RegisterWindowMessageW 运行时注册；explorer 重启用）。
#[cfg(windows)]
static TASKBAR_CREATED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

#[cfg(windows)]
fn start_windows(tx: async_channel::Sender<UiMessage>) -> Option<TrayHandle> {
    use windows::core::HSTRING;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, RegisterClassW, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW,
    };

    let _ = TRAY_TX.set(tx);
    let _ = TASKBAR_CREATED.set(unsafe {
        windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW(windows::core::w!(
            "TaskbarCreated"
        ))
    });

    let hinstance = unsafe { GetModuleHandleW(None).ok()? };
    let class = HSTRING::from(CLASS_NAME);
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance.into(),
        lpszClassName: windows::core::PCWSTR(class.as_ptr()),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&wc) } == 0 {
        tracing::warn!("托盘：注册窗口类失败，退化为任务栏最小化");
        return None;
    }
    // 消息窗口挂在 HWND_MESSAGE 下：无任务栏按钮、不可见、仅接收投递/广播消息。
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            &class,
            &HSTRING::from("HermitixTwinTray"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            hinstance,
            None,
        )
    };
    let Ok(hwnd) = hwnd else {
        tracing::warn!("托盘：创建消息窗口失败，退化为任务栏最小化");
        return None;
    };
    let hwnd_raw = hwnd.0 as isize;
    std::thread::Builder::new()
        .name("hermitix-tray".into())
        .spawn(move || {
            unsafe {
                use windows::Win32::Foundation::HWND;
                use windows::Win32::UI::WindowsAndMessaging::{
                    DispatchMessageW, GetMessageW, TranslateMessage, MSG,
                };
                // HWND 内含裸指针、不是 Send：跨线程只传 isize，线程内重建句柄。
                let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
                // 窗口建好再挂图标：NIM_ADD 的 hWnd 必须已可收消息。
                if !add_icon(hwnd) {
                    tracing::warn!("托盘：Shell_NotifyIconW(NIM_ADD) 失败，退化为任务栏最小化");
                }
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, hwnd, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                }
                // GetMessage 返回 0（WM_QUIT）：线程收尾。图标已由 WM_TRAYEXIT /
                // WM_DESTROY 移除，此处兜底防御 explorer 残留。
                let _ = remove_icon(hwnd);
            }
            tracing::debug!("托盘线程退出");
        })
        .ok()?;
    Some(TrayHandle { hwnd: hwnd_raw })
}

/// 托盘消息窗口过程（在托盘线程执行）：只做四件事——恢复/退出转发、
/// 右键菜单、退出清理、TaskbarCreated 自愈。
#[cfg(windows)]
extern "system" fn wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, DestroyWindow, GetCursorPos, PostQuitMessage,
        SetForegroundWindow, TrackPopupMenu, MF_SEPARATOR, MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD,
        TPM_TOPALIGN, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_RBUTTONUP,
    };

    unsafe {
        match msg {
            WM_TRAYEXIT => {
                remove_icon(hwnd);
                let _ = DestroyWindow(hwnd); // 触发 WM_DESTROY → PostQuitMessage(0)
                return windows::Win32::Foundation::LRESULT(0);
            }
            WM_TRAYICON => {
                let ev = lparam.0 as u32;
                // 左键单击 / 双击：恢复窗口（双击时单击先触发一次，恢复本身幂等）。
                if ev == WM_LBUTTONDOWN || ev == WM_LBUTTONDBLCLK {
                    if let Some(tx) = TRAY_TX.get() {
                        let _ = tx.send_blocking(UiMessage::TrayShow);
                    }
                    return windows::Win32::Foundation::LRESULT(0);
                }
                if ev == WM_RBUTTONUP {
                    let Ok(menu) = CreatePopupMenu() else {
                        return windows::Win32::Foundation::LRESULT(0);
                    };
                    // 字符串参数走 HSTRING（&str 不满足 Param<PCWSTR>）；分隔符传空 PCWSTR。
                    let show_item = HSTRING::from(crate::tr!("tray.show").as_str()); // R-170 ✓ 托盘菜单走词条 ✓
                    let quit_item = HSTRING::from(crate::tr!("tray.quit").as_str()); // R-170 ✓
                    let _ = AppendMenuW(menu, MF_STRING, MENU_SHOW, &show_item);
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None::<&windows::core::PCWSTR>);
                    let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, &quit_item);
                    // 弹前把窗口拉到前台：否则点菜单外区域菜单不消失（Win32 经典坑）。
                    let _ = SetForegroundWindow(hwnd);
                    let mut pt = POINT::default();
                    let (x, y) = if GetCursorPos(&mut pt).is_ok() {
                        (pt.x, pt.y)
                    } else {
                        (0, 0)
                    };
                    // TPM_RETURNCMD：同步等待选择，返回值即选中项 id（0 = 点外面取消）。
                    let cmd = TrackPopupMenu(
                        menu,
                        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                        x,
                        y,
                        0,
                        hwnd,
                        None,
                    )
                    .0 as usize;
                    let _ = DestroyMenu(menu);
                    if cmd != 0 {
                        if let Some(tx) = TRAY_TX.get() {
                            let _ = tx.send_blocking(if cmd == MENU_SHOW {
                                UiMessage::TrayShow
                            } else {
                                UiMessage::TrayQuit
                            });
                        }
                    }
                    return windows::Win32::Foundation::LRESULT(0);
                }
            }
            WM_DESTROY => {
                // 兜底移除图标（图标生命周期跟随窗口；幂等）。
                remove_icon(hwnd);
                PostQuitMessage(0);
                return windows::Win32::Foundation::LRESULT(0);
            }
            _ => {}
        }
        // explorer 重启广播：重新补挂图标（自愈）。
        if msg == TASKBAR_CREATED.get().copied().unwrap_or(0) && msg != 0 {
            add_icon(hwnd);
        }
        windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

/// NOTIFYICONDATAW 组装 + NIM_ADD。返回 false = 挂载失败（调用方退化行为）。
#[cfg(windows)]
unsafe fn add_icon(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{LoadIconW, HICON};
    let icon: HICON = match load_icon_from_embedded() {
        Some(h) => h,
        // 兜底：系统自带应用程序图标（极小但保证有图标）。
        None => LoadIconW(
            None,
            windows::Win32::UI::WindowsAndMessaging::IDI_APPLICATION,
        )
        .unwrap_or(HICON(std::ptr::null_mut())),
    };
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAYICON,
        hIcon: icon,
        szTip: tooltip_buffer(),
        ..Default::default()
    };
    Shell_NotifyIconW(NIM_ADD, &nid).as_bool()
}

/// NIM_DELETE 移除图标（WM_TRAYEXIT / WM_DESTROY / 线程收尾路径调用；幂等）。
#[cfg(windows)]
unsafe fn remove_icon(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIM_DELETE, NOTIFYICONDATAW};
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    Shell_NotifyIconW(NIM_DELETE, &nid).as_bool()
}

/// 内嵌 .ico → 应用目录 tmp/tray.ico → LoadImageW(LR_LOADFROMFILE)。
/// v0.3.2 起严禁 %TEMP%：应用目录不可写时直接返回 None（调用方走
/// LoadIconW 系统默认图标兜底），绝不回退 C 盘临时目录。
#[cfg(windows)]
unsafe fn load_icon_from_embedded() -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{LoadImageW, HICON, IMAGE_ICON, LR_LOADFROMFILE};

    let dir = hermitix_core::paths::tmp_dir()?;
    let path = dir.join("hermitix-tray.ico");
    if std::fs::write(&path, ICON_BYTES).is_err() {
        return None;
    }
    // CopyType 参数传裸值：None 推断 Option<&HINSTANCE>；&HSTRING 满足 Param<PCWSTR>。
    let h = LoadImageW(
        None,
        &HSTRING::from(path.as_os_str()),
        IMAGE_ICON,
        16,
        16,
        LR_LOADFROMFILE,
    )
    .ok()?;
    if h.0.is_null() {
        return None;
    }
    Some(HICON(h.0))
}

/// 工具提示 → 定长 UTF-16（不足补 0，超长截断到结构体上限内）。
#[cfg(windows)]
fn tooltip_buffer() -> [u16; 128] {
    let mut tip = [0u16; 128];
    let wide: Vec<u16> = TOOLTIP.encode_utf16().collect();
    let n = wide.len().min(tip.len() - 1);
    tip[..n].copy_from_slice(&wide[..n]);
    tip
}
