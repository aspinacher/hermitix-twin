//! 修饰键兜底清扫（跨项目「Ctrl 锁死」坑的工程防线）。
//!
//! ## 为什么需要
//!
//! 串流协议的 Chord 是 Down/Up **两个独立事件**：客户端发 Down（修饰键按下并持键），
//! 之后才发 Up。若客户端在两者之间崩溃/断线/被 kill，主机侧修饰键就留在按下态——
//! 用户本机键盘从此全乱（按 a 变全选），必须手动按一下 Ctrl 才恢复。
//! 2026-12-07 20:31 本机真实发生过一次（Shift+Ctrl+Alt 三键同时卡住），
//! 根因是当时新写的活性探针测试在默认测试路径里**真发 Ctrl keydown**，
//! 断言 panic 时清理没执行。教训直接落进本文件的结构：
//!
//! 1. 清扫函数本体（读键态 + 只对**已卡住**的键发 keyup）；
//! 2. **默认不合成任何键**：活性探针被环境变量 `HERMITIX_INPUT_LIVENESS=1` 门住，
//!    `cargo test` 不设该变量时零副作用；
//! 3. 探针有 Drop 守卫：开着门跑时，断言失败/panic 也会发 keyup。

#![cfg(windows)]

/// 清扫「物理上卡住的修饰键」，返回实际释放了哪些键（空 = 一切正常）。
///
/// 检测用 `GetAsyncKeyState`（全局物理键态）而不是 `GetKeyboardState`
/// （后者只反映调用线程的同步状态，抓不到别的线程/进程卡住的键）。
///
/// ⚠️ 边界（急救 ≠ 例行）：本函数是**无差别**释放。它该出现在
/// 「已经卡了」的急救路径，或用户显式触发的入口；**不要**把它接进
/// 例行收尾——那会把用户正当按着的修饰键一起松掉，引发误触。
/// 例行防护靠 `Injector` 的 held 跟踪（只释放自己合成过的键）。
#[cfg(windows)]
pub fn release_stuck_modifiers() -> Vec<&'static str> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };

    const TARGETS: [(&str, u16); 5] = [
        ("Ctrl", VK_CONTROL.0),
        ("Shift", VK_SHIFT.0),
        ("Alt", VK_MENU.0),
        ("LWin", VK_LWIN.0),
        ("RWin", VK_RWIN.0),
    ];

    let mut freed: Vec<&'static str> = Vec::new();
    unsafe {
        for (name, vk) in TARGETS {
            // 最高位 = 此刻物理按下。
            if GetAsyncKeyState(vk as i32) & (0x8000u16 as i16) != 0 {
                let input = INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk),
                            wScan: 0,
                            dwFlags: KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                };
                let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
                freed.push(name);
            }
        }
    }
    freed
}

#[cfg(not(windows))]
pub fn release_stuck_modifiers() -> Vec<&'static str> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::release_stuck_modifiers;

    /// 活性探针是否启用。**默认关**——输入合成有真实副作用（在用户桌面真按键），
    /// cargo test / CI 一律不碰用户键盘。要手动验时：
    ///   $env:HERMITIX_INPUT_LIVENESS=1; cargo test -p hermitix-input stuck_key_sweep
    fn liveness_enabled() -> bool {
        std::env::var("HERMITIX_INPUT_LIVENESS").ok().as_deref() == Some("1")
    }

    /// 真按一次 Ctrl → 清扫 → 断言已释放。
    ///
    /// 这是「Ctrl 锁死」类问题唯一可信的验收：代码扫干净不代表运行时干净。
    /// 两道保险：① 环境变量门默认不进来；② Drop 守卫保证开着门跑时，
    /// 断言失败/panic 的 unwind 路径也会发 keyup。
    #[test]
    fn probe_stuck_ctrl_is_released_by_sweep() {
        if !liveness_enabled() {
            eprintln!("跳过：未设 HERMITIX_INPUT_LIVENESS=1（输入合成有真实副作用，默认不跑）");
            return;
        }

        // Drop 守卫：任何退出路径（panic/断言失败/提前 return）都发 keyup。
        struct CtrlGuard;
        impl Drop for CtrlGuard {
            fn drop(&mut self) {
                unsafe {
                    use windows::Win32::UI::Input::KeyboardAndMouse::{
                        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
                        VK_CONTROL,
                    };
                    let up = INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: VK_CONTROL,
                                wScan: 0,
                                dwFlags: KEYEVENTF_KEYUP,
                                time: 0,
                                dwExtraInfo: 0,
                            },
                        },
                    };
                    let _ = SendInput(&[up], std::mem::size_of::<INPUT>() as i32);
                }
            }
        }
        let _guard = CtrlGuard;

        unsafe {
            use windows::Win32::UI::Input::KeyboardAndMouse::{
                GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, VK_CONTROL,
            };

            // 1) 真按 Ctrl（只发 keydown）——守卫保证随后无论怎样都会释放。
            let down = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_CONTROL,
                        wScan: 0,
                        dwFlags: Default::default(),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            let _ = SendInput(&[down], std::mem::size_of::<INPUT>() as i32);
            std::thread::sleep(std::time::Duration::from_millis(50));

            // 2) 清扫（兜底防线，也是被测对象）。
            let freed = release_stuck_modifiers();
            std::thread::sleep(std::time::Duration::from_millis(50));

            // 3) 断言：Ctrl 已不在按下态。
            let still = GetAsyncKeyState(VK_CONTROL.0 as i32) & (0x8000u16 as i16) != 0;
            assert!(!still, "清扫后 Ctrl 仍卡在按下态（freed={freed:?}）");
            // 只要求「报告里含 Ctrl」——本机可能同时卡着别的修饰键（清扫应全列）。
            assert!(
                freed.contains(&"Ctrl"),
                "清扫应报告释放了 Ctrl，实际 freed={freed:?}"
            );
        }
        // _guard 在此 drop → keyup 必发（含断言失败的 unwind 路径）。
    }
}
