//! 输入注入：Host 侧把 Client 回传的 InputEvent 注入到本机。
//! 基于 enigo 0.6，Windows 用 SendInput，Linux 用 XTest/Wayland，macOS 用 CGEvent。

use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use hermitix_core::{HermitixError, InputEvent, Result};

/// 输入注入器（持有系统输入上下文，须在主线程/有权限环境创建）。
pub struct Injector {
    enigo: Enigo,
    last_mouse: (f32, f32),
}

impl Injector {
    /// 创建注入器。失败通常因缺少辅助功能/输入监控权限。
    pub fn new() -> Result<Self> {
        let enigo = Enigo::new(&Settings::default())
            .map_err(|e| HermitixError::Input(format!("初始化注入器失败: {e}")))?;
        Ok(Self {
            enigo,
            last_mouse: (0.0, 0.0),
        })
    }

    /// 注入单个事件。
    pub fn apply(&mut self, event: &InputEvent) -> Result<()> {
        match event {
            InputEvent::MouseMove { nx, ny } => {
                self.last_mouse = (*nx, *ny);
                // 归一化坐标映射到屏幕：由调用方设置映射区域（原型按 1920x1080）。
                let (w, h) = self.screen_size();
                let x = (nx * w as f32).round() as i32;
                let y = (ny * h as f32).round() as i32;
                self.enigo
                    .move_mouse(x, y, Coordinate::Abs)
                    .map_err(|e| HermitixError::Input(format!("鼠标移动失败: {e}")))?;
            }
            InputEvent::MouseButton { button, down } => {
                let btn = match button {
                    0 => Button::Left,
                    1 => Button::Right,
                    2 => Button::Middle,
                    _ => {
                        return Err(HermitixError::InvalidArgument(format!(
                            "未知鼠标键: {button}"
                        )));
                    }
                };
                let dir = if *down {
                    Direction::Press
                } else {
                    Direction::Release
                };
                self.enigo
                    .button(btn, dir)
                    .map_err(|e| HermitixError::Input(format!("鼠标按键失败: {e}")))?;
            }
            InputEvent::Scroll { dx, dy } => {
                if *dx != 0 {
                    self.enigo
                        .scroll(*dx, Axis::Horizontal)
                        .map_err(|e| HermitixError::Input(format!("横向滚动失败: {e}")))?;
                }
                if *dy != 0 {
                    self.enigo
                        .scroll(*dy, Axis::Vertical)
                        .map_err(|e| HermitixError::Input(format!("纵向滚动失败: {e}")))?;
                }
            }
            InputEvent::Keepalive => {
                // 心跳：不注入任何系统输入，仅被主机的对端存活检测消费。
            }
            InputEvent::Key { key, down } => {
                let k = key_from_name(key)
                    .ok_or_else(|| HermitixError::InvalidArgument(format!("未知键名: {key}")))?;
                let dir = if *down {
                    Direction::Press
                } else {
                    Direction::Release
                };
                self.enigo
                    .key(k, dir)
                    .map_err(|e| HermitixError::Input(format!("按键注入失败: {e}")))?;
            }
        }
        Ok(())
    }

    /// 上次鼠标归一化位置。
    pub fn last_mouse(&self) -> (f32, f32) {
        self.last_mouse
    }

    /// 屏幕尺寸（enigo main_display 探测，回退 1920x1080）。
    pub fn screen_size(&self) -> (u32, u32) {
        let size = self.enigo.main_display();
        match size {
            Ok((w, h)) => (w.max(0) as u32, h.max(0) as u32),
            Err(_) => (1920, 1080),
        }
    }
}

/// 键名字符串 → enigo Key（名称不区分 ASCII 大小写）。
fn key_from_name(name: &str) -> Option<Key> {
    let k = match name.to_ascii_lowercase().as_str() {
        "a" => Key::A,
        "b" => Key::B,
        "c" => Key::C,
        "d" => Key::D,
        "e" => Key::E,
        "f" => Key::F,
        "g" => Key::G,
        "h" => Key::H,
        "i" => Key::I,
        "j" => Key::J,
        "k" => Key::K,
        "l" => Key::L,
        "m" => Key::M,
        "n" => Key::N,
        "o" => Key::O,
        "p" => Key::P,
        "q" => Key::Q,
        "r" => Key::R,
        "s" => Key::S,
        "t" => Key::T,
        "u" => Key::U,
        "v" => Key::V,
        "w" => Key::W,
        "x" => Key::X,
        "y" => Key::Y,
        "z" => Key::Z,
        "0" => Key::Num0,
        "1" => Key::Num1,
        "2" => Key::Num2,
        "3" => Key::Num3,
        "4" => Key::Num4,
        "5" => Key::Num5,
        "6" => Key::Num6,
        "7" => Key::Num7,
        "8" => Key::Num8,
        "9" => Key::Num9,
        "space" => Key::Space,
        "enter" => Key::Return,
        "esc" => Key::Escape,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "shift" => Key::Shift,
        "ctrl" => Key::Control,
        "alt" => Key::Alt,
        "win" => Key::Meta,
        "up" => Key::UpArrow,
        "down" => Key::DownArrow,
        "left" => Key::LeftArrow,
        "right" => Key::RightArrow,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "insert" => Key::Insert,
        "delete" => Key::Delete,
        "kp_0" => Key::Numpad0,
        "kp_1" => Key::Numpad1,
        "kp_2" => Key::Numpad2,
        "kp_3" => Key::Numpad3,
        "kp_4" => Key::Numpad4,
        "kp_5" => Key::Numpad5,
        "kp_6" => Key::Numpad6,
        "kp_7" => Key::Numpad7,
        "kp_8" => Key::Numpad8,
        "kp_9" => Key::Numpad9,
        _ => return None,
    };
    Some(k)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUPPORTED_KEYS: &[(&str, Key)] = &[
        ("a", Key::A),
        ("b", Key::B),
        ("c", Key::C),
        ("d", Key::D),
        ("e", Key::E),
        ("f", Key::F),
        ("g", Key::G),
        ("h", Key::H),
        ("i", Key::I),
        ("j", Key::J),
        ("k", Key::K),
        ("l", Key::L),
        ("m", Key::M),
        ("n", Key::N),
        ("o", Key::O),
        ("p", Key::P),
        ("q", Key::Q),
        ("r", Key::R),
        ("s", Key::S),
        ("t", Key::T),
        ("u", Key::U),
        ("v", Key::V),
        ("w", Key::W),
        ("x", Key::X),
        ("y", Key::Y),
        ("z", Key::Z),
        ("0", Key::Num0),
        ("1", Key::Num1),
        ("2", Key::Num2),
        ("3", Key::Num3),
        ("4", Key::Num4),
        ("5", Key::Num5),
        ("6", Key::Num6),
        ("7", Key::Num7),
        ("8", Key::Num8),
        ("9", Key::Num9),
        ("enter", Key::Return),
        ("space", Key::Space),
        ("esc", Key::Escape),
        ("tab", Key::Tab),
        ("backspace", Key::Backspace),
        ("shift", Key::Shift),
        ("ctrl", Key::Control),
        ("alt", Key::Alt),
        ("win", Key::Meta),
        ("up", Key::UpArrow),
        ("down", Key::DownArrow),
        ("left", Key::LeftArrow),
        ("right", Key::RightArrow),
        ("f1", Key::F1),
        ("f2", Key::F2),
        ("f3", Key::F3),
        ("f4", Key::F4),
        ("f5", Key::F5),
        ("f6", Key::F6),
        ("f7", Key::F7),
        ("f8", Key::F8),
        ("f9", Key::F9),
        ("f10", Key::F10),
        ("f11", Key::F11),
        ("f12", Key::F12),
        ("home", Key::Home),
        ("end", Key::End),
        ("pageup", Key::PageUp),
        ("pagedown", Key::PageDown),
        ("insert", Key::Insert),
        ("delete", Key::Delete),
        ("kp_0", Key::Numpad0),
        ("kp_1", Key::Numpad1),
        ("kp_2", Key::Numpad2),
        ("kp_3", Key::Numpad3),
        ("kp_4", Key::Numpad4),
        ("kp_5", Key::Numpad5),
        ("kp_6", Key::Numpad6),
        ("kp_7", Key::Numpad7),
        ("kp_8", Key::Numpad8),
        ("kp_9", Key::Numpad9),
    ];

    #[test]
    fn maps_all_supported_key_names() {
        for &(name, expected) in SUPPORTED_KEYS {
            assert_eq!(key_from_name(name), Some(expected), "键名: {name}");
        }
    }

    #[test]
    fn key_names_are_ascii_case_insensitive() {
        for &(name, expected) in SUPPORTED_KEYS {
            let uppercase = name.to_ascii_uppercase();
            assert_eq!(
                key_from_name(&uppercase),
                Some(expected),
                "键名: {uppercase}"
            );
        }
    }

    #[test]
    fn rejects_unknown_key_names() {
        for name in ["", "f0", "f13", "kp_10", "page_up", "enter "] {
            assert_eq!(key_from_name(name), None, "键名: {name}");
        }
    }
}
