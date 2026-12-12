//! 游戏模式：屏蔽本机系统快捷键 + 退出快捷键（局域网 FPS 串流场景）。
//!
//! 问题（用户实测）：全屏串流玩游戏时，按 Win 键会弹出**客户端本机**的开始
//! 菜单、Win+D 会切回本机桌面、Alt+Tab 会切走游戏窗口——这些按键本该送往
//! 主机，却被客户端系统先吃掉了。
//!
//! 解法：低级键盘钩子（`WH_KEYBOARD_LL`）在按键到达系统之前拦下，
//! 丢弃不转发。这是唯一可行的层次——GTK 的 `EventControllerKey` 只能拿到
//! 已经过系统处理的事件，Win 键在那之前就被 shell 抢走了。
//!
//! 边界（勿删，都是实测/文档确认的硬事实）：
//! 1. **Ctrl+Alt+Del 拦不住也不需要拦**：它是 SAS（Secure Attention
//!    Sequence），在内核 win32k 层直接送安全桌面，用户态钩子根本收不到。
//!    用户裁决：不拦截该组合，保持系统原生行为。
//! 2. **钩子有超时**：回调必须在 `LowLevelHooksTimeout`（默认 300ms）内
//!    返回，否则系统静默移除钩子。所以回调内零分配、零锁、只做查表判断。
//! 3. **钩子失败不能静默**：SetWindowsHookExW 可能因权限/策略失败，
//!    必须把原因交给 UI 展示，而不是让用户以为屏蔽生效了。
//! 4. **必须能立刻卸载**：钩子是全局的，会拦截所有进程的按键。
//!    退出游戏模式时若不卸载，用户在本机的所有操作都会异常。

//! ## 状态：已接线（v0.14.0 起）
//!
//! 由设置页「观看」分区的开关 + 退出组合键录制控件驱动；
//! `UiMessage::Secured`（握手完成）时安装、`end_watch_session()` 时卸载。
//!
//! `#[allow(dead_code)]` 保留：`current_mods` 等少量条目目前只有测试在用。
//! 接线记录见 `docs/研发实施/交接-双端显示与端口加密可配置-v0.14.0.md`。
#![allow(dead_code)]
#![cfg(windows)]

use crate::{tr, trf}; // R-183 ✓ 游戏模式文案走词条 ✓
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

/// 钩子句柄（0 = 未安装）。用 isize 以便跨线程原子读写。
static HOOK: AtomicIsize = AtomicIsize::new(0);
/// 钩子当前是否已安装成功（UI 据此显示真实状态）。
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// 需要屏蔽的虚拟键集合（Win 键等）。由 UI 在进入游戏模式前配置。
static BLOCKED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// 退出快捷键的虚拟键（主键，不含修饰）；0 = 未设置。
static EXIT_VK: Mutex<u32> = Mutex::new(0);
/// 退出快捷键要求的修饰位（本模块自定义位掩码，见 `MOD_*`）。
static EXIT_MODS: Mutex<u32> = Mutex::new(0);
/// 退出回调触发标志：钩子线程置位，GTK 主循环轮询消费。
static EXIT_PENDING: AtomicBool = AtomicBool::new(false);

const MOD_CTRL: u32 = 0x01;
const MOD_ALT: u32 = 0x02;
const MOD_SHIFT: u32 = 0x04;

/// 虚拟键码（避免依赖 windows crate 的常量命名差异）。
mod vk {
    pub const LWIN: u32 = 0x5B;
    pub const RWIN: u32 = 0x5C;
    pub const TAB: u32 = 0x09;
    pub const F4: u32 = 0x73;
    pub const D: u32 = 0x44;
    pub const L: u32 = 0x4C;
    pub const Q: u32 = 0x51;
    pub const ESC: u32 = 0x1B;
    pub const CTRL: u32 = 0x11;
    pub const SHIFT: u32 = 0x10;
    pub const MENU: u32 = 0x12; // Alt
    pub const LCTRL: u32 = 0xA2;
    pub const RCTRL: u32 = 0xA3;
    pub const LSHIFT: u32 = 0xA0;
    pub const RSHIFT: u32 = 0xA1;
    pub const LMENU: u32 = 0xA4;
    pub const RMENU: u32 = 0xA5;
}

/// 默认屏蔽清单（用户裁决：Ctrl+Alt+Del 不在其中）。
///
/// 选择依据：
/// - Win 单键 → 弹开始菜单，游戏中绝对干扰
/// - Win+L → 锁屏，直接断流
/// - Win+D → 显示桌面，切走游戏
/// - Win+Tab → 任务视图
/// - Alt+Tab → 切窗口
/// - Alt+F4 → 关闭游戏
///
/// 放行 Win+R / Win+E 等：玩家可能要用，且不会破坏串流。
fn default_blocked() -> Vec<u32> {
    vec![vk::LWIN, vk::RWIN]
}

/// 组合屏蔽规则：`(修饰掩码, 主键)`，修饰满足即拦。
///
/// 单独列出而不塞进 `BLOCKED`，因为 Win+L 这类必须「修饰+主键」同时判定，
/// 只拦主键 L 会把正常的 L 键也吃掉。
fn blocked_combos() -> &'static [(u32, u32)] {
    &[
        (MOD_CTRL | MOD_ALT, vk::TAB), // Ctrl+Alt+Tab（任务视图变体）
        (MOD_ALT, vk::TAB),            // Alt+Tab
        (MOD_ALT, vk::F4),             // Alt+F4
        (MOD_CTRL | MOD_ALT, vk::ESC), // 部分场景的切换
    ]
}

/// 安装结果：给 UI 的真实状态（不允许假装成功）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookStatus {
    pub installed: bool,
    /// 人话原因：成功时说明屏蔽了什么，失败时说明为什么。
    pub detail: String,
}

/// 一次按键的屏蔽决策（纯函数，单测覆盖）。
///
/// # 为什么必须抽出来
///
/// 这是游戏模式功能的**本体**：哪些键该吞、哪些该放行、退出组合键如何判定。
/// 整套判据此前直接写在 keyboard_proc 里，**只能靠真人按键盘验证**。
/// 而它恰恰两面都会出事：
///
/// - 该拦的没拦 → 客户端的 Win 键/Alt+Tab 泄漏到主机，桌面被搞乱；
/// - 不该拦的拦了 → 用户在客户端里连字都打不了（比不装钩子更糟）。
///
/// 抽成纯函数后，这些规则由单测锁死。
/// 一次按键的事实快照（由钩子回调采集，decide_key 消费）。
///
/// 聚合成结构体而不是散 6 个 bool 参数：decide_key 的入参有 10 个，
/// 散旗标既难读又超 clippy 的 7 参上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyEvent {
    /// 主键虚拟键码。
    pub vk: u32,
    /// 是否按下事件（抬起一律放行）。
    pub is_down: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Win 键是否按住。ctrl/alt/shift 判断不到它，故由调用方单独查。
    pub win_held: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyVerdict {
    /// 放行：交给下一个钩子 / 目标窗口。
    Pass,
    /// 吞掉：阻止泄漏到主机桌面。
    Swallow,
    /// 退出组合键命中：置位并吞掉（避免漏进游戏）。
    ExitRequested,
}

/// 屏蔽决策的纯逻辑。
///
/// 参数都是「已由回调采集好的事实」，本函数不碰任何全局状态与 Win32。
/// `combos` 形如 `[(需要的修饰位, 主键 VK)]`。
pub fn decide_key(
    ev: &KeyEvent,
    exit_vk: u32,
    exit_mods: u32,
    blocked: &[u32],
    combos: &[(u32, u32)],
) -> KeyVerdict {
    // 抬起事件一律放行：只拦按下，避免修饰键状态错乱。
    if !ev.is_down {
        return KeyVerdict::Pass;
    }
    let mut have = 0u32;
    if ev.ctrl {
        have |= MOD_CTRL;
    }
    if ev.alt {
        have |= MOD_ALT;
    }
    if ev.shift {
        have |= MOD_SHIFT;
    }

    // 1) 退出快捷键优先：命中则置位并吞掉。
    //    修饰必须**精确相等**——多按一个修饰不算命中（否则容易误触退出）。
    if exit_vk != 0 && ev.vk == exit_vk && have == exit_mods {
        return KeyVerdict::ExitRequested;
    }

    // 2) Win 单键：直接吞。
    if blocked.contains(&ev.vk) {
        return KeyVerdict::Swallow;
    }

    // 3) Win 系组合：Win 键按住时的 L/D/Tab。
    //    （ctrl/alt/shift 判断不到 Win，故由调用方单独传 win_held。）
    if ev.win_held && (ev.vk == vk::L || ev.vk == vk::D || ev.vk == vk::TAB) {
        return KeyVerdict::Swallow;
    }

    // 4) 其余组合（Alt+Tab / Alt+F4 / Ctrl+Alt+Tab 等）。
    for &(need, key) in combos {
        if ev.vk == key && have == need {
            return KeyVerdict::Swallow;
        }
    }

    KeyVerdict::Pass
}
/// 低级键盘钩子回调。
///
/// 性能纪律（超时 300ms 的硬约束）：
/// - 不分配内存（Vec 用只读锁 + 遍历，不 clone）
/// - 不打日志（tracing 会加锁）
/// - 提前返回：非按键消息直接放行
unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code != HC_ACTION as i32 {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }

    let msg = wparam.0 as u32;
    let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };

    // 修饰态：KBDLLHOOKSTRUCT.flags 读不到完整修饰，且 GetAsyncKeyState 慢，
    // 故统一在此采集一次，再交给纯函数 decide_key。
    let (ctrl, alt, shift) = unsafe { current_mods() };
    let win_held = unsafe { key_down(vk::LWIN) || key_down(vk::RWIN) };
    let ev = KeyEvent {
        vk: kb.vkCode,
        is_down,
        ctrl,
        alt,
        shift,
        win_held,
    };

    let exit_vk = *EXIT_VK.lock().unwrap_or_else(|e| e.into_inner());
    let exit_mods = *EXIT_MODS.lock().unwrap_or_else(|e| e.into_inner());
    // 持一次锁、传切片：不 clone（见下方性能纪律）。
    let blocked = BLOCKED.lock().unwrap_or_else(|e| e.into_inner());

    match decide_key(&ev, exit_vk, exit_mods, &blocked, blocked_combos()) {
        KeyVerdict::ExitRequested => {
            EXIT_PENDING.store(true, Ordering::SeqCst);
            LRESULT(1) // 吞掉，避免漏进游戏
        }
        KeyVerdict::Swallow => LRESULT(1),
        KeyVerdict::Pass => unsafe { CallNextHookEx(None, code, wparam, lparam) },
    }
}
/// 查当前修饰键状态（GetAsyncKeyState 单次调用开销可接受，只在按键时走）。
unsafe fn current_mods() -> (bool, bool, bool) {
    let ctrl = unsafe { key_down(vk::LCTRL) || key_down(vk::RCTRL) || key_down(vk::CTRL) };
    let alt = unsafe { key_down(vk::LMENU) || key_down(vk::RMENU) || key_down(vk::MENU) };
    let shift = unsafe { key_down(vk::LSHIFT) || key_down(vk::RSHIFT) || key_down(vk::SHIFT) };
    (ctrl, alt, shift)
}

/// 合成一次按键（用于端到端测试退出组合键）。
///
/// 只用于测试：真实输入走硬件。合成的按键会经过 WH_KEYBOARD_LL，
/// 因此可验证「按下退出组合键 → 钩子置位」这条完整链路。
#[cfg(test)]
unsafe fn synth_key(vk: u32, key_up: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    };
    let flags: KEYBD_EVENT_FLAGS = if key_up {
        KEYEVENTF_KEYUP
    } else {
        KEYBD_EVENT_FLAGS(0)
    };
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk as u16),
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

/// 泵掉当前线程的消息队列（给 WH_KEYBOARD_LL 回调执行机会）。
///
/// 低级键盘钩子的回调在**安装它的线程**上执行，且经由该线程的消息队列投递。
/// 若只 sleep 不泵消息，回调会被无限期推迟——这不是功能缺陷，
/// 而是测试驱动方式不对（v0.34.0 实测：不泵消息时单跑常过、全量跑时灵时不灵）。
#[cfg(test)]
unsafe fn pump_messages() {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, MSG, PM_REMOVE, WM_QUIT,
    };
    unsafe {
        let mut msg = MSG::default();
        // PM_REMOVE = 取走即删，避免堆积；见到 WM_QUIT 立即停（测试进程本不该有，
        // 但稳妥起见）。
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.message == WM_QUIT {
                break;
            }
            let _ = DispatchMessageW(&msg);
        }
    }
}
unsafe fn key_down(vk: u32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    (unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000) != 0
}

/// 解析快捷键文本（`ctrl+alt+shift+q`）为 (修饰掩码, 主键)。
///
/// 返回 `Err` 给出人话原因，供设置页直接显示——不静默用默认值，
/// 否则用户以为改了其实没改。
pub fn parse_exit_combo(text: &str) -> Result<(u32, u32), String> {
    let mut mods = 0u32;
    let mut main: Option<u32> = None;
    for part in text.split('+').map(|s| s.trim().to_ascii_lowercase()) {
        if part.is_empty() {
            continue;
        }
        match part.as_str() {
            "ctrl" | "control" => mods |= MOD_CTRL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            // Win 系组合被系统保留，做退出键不可靠——明确拒绝而不是假装支持。
            "win" | "super" | "meta" => return Err(tr!("gm.exit_win").into()),
            other => {
                if main.is_some() {
                    return Err(trf!("gm.exit_multi_main", &[("t", text)]));
                }
                main = Some(
                    name_to_vk(other)
                        .ok_or_else(|| trf!("gm.exit_unknown_key", &[("k", other)]))?,
                );
            }
        }
    }
    let main = main.ok_or_else(|| trf!("gm.exit_no_main", &[("t", text)]))?;
    // 单键退出太容易误触：至少要求一个修饰。
    if mods == 0 {
        return Err(tr!("gm.exit_need_mod").into());
    }
    Ok((mods, main))
}

/// 键名 → 虚拟键码（覆盖常用字母/数字/功能键）。
fn name_to_vk(name: &str) -> Option<u32> {
    // 单字母 a-z
    if name.len() == 1 {
        let c = name.chars().next().unwrap().to_ascii_uppercase();
        if c.is_ascii_alphabetic() {
            return Some(c as u32); // VK_A..VK_Z = 0x41..0x5A
        }
        if c.is_ascii_digit() {
            return Some(c as u32); // VK_0..VK_9 = 0x30..0x39
        }
    }
    // f1..f12
    if let Some(rest) = name.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u32>() {
            if (1..=12).contains(&n) {
                return Some(0x70 + (n - 1)); // VK_F1 = 0x70
            }
        }
    }
    Some(match name {
        "esc" | "escape" => vk::ESC,
        "tab" => vk::TAB,
        "space" => 0x20,
        "enter" | "return" => 0x0D,
        "backspace" => 0x08,
        "home" => 0x24,
        "end" => 0x23,
        "insert" => 0x2D,
        "delete" | "del" => 0x2E,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        _ => return None,
    })
}

/// 安装钩子。返回真实状态，失败时 detail 说明原因。
pub fn install(blocked: Vec<u32>, exit_combo: &str) -> HookStatus {
    if ACTIVE.load(Ordering::SeqCst) {
        return HookStatus {
            installed: true,
            detail: "游戏模式已在运行。".into(),
        };
    }

    let (mods, main) = match parse_exit_combo(exit_combo) {
        Ok(v) => v,
        Err(e) => {
            return HookStatus {
                installed: false,
                detail: trf!("gm.hook_bad_exit", &[("e", &e.to_string())]),
            }
        }
    };

    *BLOCKED.lock().unwrap_or_else(|e| e.into_inner()) = blocked;
    *EXIT_VK.lock().unwrap_or_else(|e| e.into_inner()) = main;
    *EXIT_MODS.lock().unwrap_or_else(|e| e.into_inner()) = mods;

    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0) };
    match hook {
        Ok(h) => {
            HOOK.store(h.0 as isize, Ordering::SeqCst);
            ACTIVE.store(true, Ordering::SeqCst);
            HookStatus {
                installed: true,
                detail: tr!("gm.hook_blocked"),
            }
        }
        Err(e) => HookStatus {
            installed: false,
            detail: trf!("gm.hook_fail", &[("e", &e.to_string())]),
        },
    }
}

/// 卸载钩子。**必须**在退出游戏模式时调用。
pub fn uninstall() -> HookStatus {
    if !ACTIVE.load(Ordering::SeqCst) {
        return HookStatus {
            installed: false,
            detail: "游戏模式未运行。".into(),
        };
    }
    let raw = HOOK.swap(0, Ordering::SeqCst);
    ACTIVE.store(false, Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            let _ = UnhookWindowsHookEx(windows::Win32::UI::WindowsAndMessaging::HHOOK(
                raw as *mut _,
            ));
        }
    }
    HookStatus {
        installed: false,
        detail: "已恢复本机键盘快捷键。".into(),
    }
}

/// 钩子是否在运行。
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// 取走「退出快捷键被按下」标志（GTK 主循环轮询）。
pub fn take_exit_requested() -> bool {
    EXIT_PENDING.swap(false, Ordering::SeqCst)
}

/// 默认屏蔽清单（给 UI 展示与配置）。
pub fn default_blocked_list() -> Vec<u32> {
    default_blocked()
}

// 测试按规则 22（单代码文件 ≤800 行）拆到子目录模块。
#[cfg(test)]
mod tests;
