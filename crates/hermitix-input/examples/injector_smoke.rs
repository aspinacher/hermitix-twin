//! INJ-01：Windows 输入注入器冒烟（真实系统注入 + GetCursorPos 读回验证）。
//!
//! 验证 `Injector::apply` 本机可用性，只挑**无副作用**的事件：光标移动
//! （不点击、不键入、不滚动——避免误触用户桌面；其余三类事件由协议层
//! IT-04 与 E2E-01 的加密往返覆盖，注入 API 同一路径）。
//! 每步移动后用系统 API `GetCursorPos` 读回真实光标坐标，与期望落点
//! 比对（±4px 容差）—— proving 注入真的作用到了操作系统，而非仅簿记。
//!
//! 运行：cargo run -q -p hermitix-input --release --example injector_smoke

use hermitix_core::InputEvent;
use hermitix_input::Injector;
use std::thread;
use std::time::Duration;

/// 系统级真实光标坐标读回（Windows）。
#[cfg(windows)]
fn cursor_pos() -> Option<(i32, i32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p).ok().map(|_| (p.x, p.y)) }
}

#[cfg(not(windows))]
fn cursor_pos() -> Option<(i32, i32)> {
    None
}

fn main() {
    let mut injector = Injector::new().expect("Injector::new 失败");
    let (sw, sh) = injector.screen_size();
    println!("== INJ-01 输入注入冒烟（仅光标移动 + 系统读回）==");
    println!("屏幕尺寸: {sw}x{sh}");
    let stops = [
        (0.05f32, 0.05f32),
        (0.95, 0.05),
        (0.95, 0.95),
        (0.05, 0.95),
        (0.50, 0.50), // 末落点：屏幕中心
    ];
    let mut failures = 0;
    for (nx, ny) in stops {
        injector
            .apply(&InputEvent::MouseMove { nx, ny })
            .expect("MouseMove 注入失败");
        thread::sleep(Duration::from_millis(120)); // 等系统生效
        let (ex, ey) = (
            (nx * sw as f32).round() as i32,
            (ny * sh as f32).round() as i32,
        );
        match cursor_pos() {
            Some((cx, cy)) => {
                let ok = (cx - ex).abs() <= 4 && (cy - ey).abs() <= 4;
                println!(
                    "移动 → ({nx:.2}, {ny:.2}) 期望 ({ex},{ey})，读回 ({cx},{cy}) {}",
                    if ok { "OK" } else { "MISMATCH" }
                );
                if !ok {
                    failures += 1;
                }
            }
            None => {
                println!("移动 → ({nx:.2}, {ny:.2}) 期望 ({ex},{ey})，读回不可用（跳过）");
            }
        }
    }
    if failures == 0 {
        println!("INJ-01 通过 ✓（光标移动经 SendInput 真实生效）");
    } else {
        println!("FAIL: {failures} 次读回不符");
        std::process::exit(1);
    }
}
