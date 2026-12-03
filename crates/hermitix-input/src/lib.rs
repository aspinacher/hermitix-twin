//! 输入注入：Host 侧把 Client 回传的 InputEvent 注入到本机。
//! 基于 enigo 0.6，Windows 用 SendInput，Linux 用 XTest/Wayland，macOS 用 CGEvent。

use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use hermitix_core::{HermitixError, InputEvent, Mods, Phase, Result, TouchPhase};
use std::collections::BTreeSet;

/// 输入注入器（持有系统输入上下文，须在主线程/有权限环境创建）。
pub struct Injector {
    enigo: Enigo,
    last_mouse: (f32, f32),
    /// 活动触摸触点集（R3）：单指语义 = 主指（唯一活动触点）。
    touch_active: BTreeSet<u32>,
}

impl Injector {
    /// 创建注入器。失败通常因缺少辅助功能/输入监控权限。
    pub fn new() -> Result<Self> {
        let enigo = Enigo::new(&Settings::default())
            .map_err(|e| HermitixError::Input(format!("初始化注入器失败: {e}")))?;
        Ok(Self {
            enigo,
            last_mouse: (0.0, 0.0),
            touch_active: BTreeSet::new(),
        })
    }

    /// 注入单个事件。
    pub fn apply(&mut self, event: &InputEvent) -> Result<()> {
        match event {
            InputEvent::MouseMove { nx, ny } => {
                self.inject_mouse_move(*nx, *ny)?;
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
            InputEvent::Chord { mods, key, phase } => {
                // 组合执行（按键映射 P1）：未知键名在展开操作序列时即失败，
                // 上层（主机输入环）捕获 InvalidArgument 回 Nack{seq}。
                let k = match key {
                    Some(name) => Some(key_from_name(name).ok_or_else(|| {
                        HermitixError::InvalidArgument(format!("未知键名: {name}"))
                    })?),
                    None => None,
                };
                let ops = chord_ops(*mods, k, *phase);
                self.run_chord_ops(&ops)?;
            }
            // Nack 是主机→客户端回执，永远不会出现在注入方向；防御性忽略。
            InputEvent::Nack { seq } => {
                tracing::debug!(seq, "收到 Nack（注入方向不应出现，忽略）");
            }
            // 触摸→鼠标策略表（R3 P1，v0.6）：单指 Down/Move/Up → 移动+左键按下/
            // 移动/左键释放。双指捏合/拖动、长按右键属方案分期 P2（v0.7）。
            InputEvent::Touch { id, phase, nx, ny, .. } => {
                self.apply_touch(*id, *phase, *nx, *ny)?;
            }
        }
        Ok(())
    }

    /// 上次鼠标归一化位置。
    pub fn last_mouse(&self) -> (f32, f32) {
        self.last_mouse
    }

    /// 归一化坐标 → 屏幕绝对坐标注入（MouseMove 与触摸移动共用）。
    fn inject_mouse_move(&mut self, nx: f32, ny: f32) -> Result<()> {
        self.last_mouse = (nx, ny);
        let (w, h) = self.screen_size();
        let x = (nx * w as f32).round() as i32;
        let y = (ny * h as f32).round() as i32;
        self.enigo
            .move_mouse(x, y, Coordinate::Abs)
            .map_err(|e| HermitixError::Input(format!("鼠标移动失败: {e}")))
    }

    /// 触摸→鼠标注入（R3 P1 单指语义）：先按策略表判定，再执行薄层。
    /// 活动触点集合状态先行维护（Down 插入 / Up 移除），与注入动作解耦，
    /// 保证多指交错序列下状态机一致。
    fn apply_touch(&mut self, id: u32, phase: TouchPhase, nx: f32, ny: f32) -> Result<()> {
        let plan = touch_mouse_plan(&self.touch_active, id, phase);
        match phase {
            TouchPhase::Down => {
                self.touch_active.insert(id);
            }
            TouchPhase::Up => {
                self.touch_active.remove(&id);
            }
            TouchPhase::Move => {}
        }
        match plan {
            TouchPlan::Ignore => Ok(()),
            TouchPlan::MoveAndPress => {
                // 与鼠标点击路径同序：先归位再按下（触摸点按 = 鼠标左键点击）。
                self.inject_mouse_move(nx, ny)?;
                self.enigo
                    .button(Button::Left, Direction::Press)
                    .map_err(|e| HermitixError::Input(format!("触摸按下左键失败: {e}")))
            }
            TouchPlan::Move => self.inject_mouse_move(nx, ny),
            TouchPlan::Release => self
                .enigo
                .button(Button::Left, Direction::Release)
                .map_err(|e| HermitixError::Input(format!("触摸释放左键失败: {e}"))),
        }
    }

    /// 执行组合操作序列（组合原子原则：任一步失败，对已按下未释放的键
    /// 逆序尽力释放，不向系统残留持键，然后把首个错误上抛给调用方回 Nack）。
    fn run_chord_ops(&mut self, ops: &[KeyOp]) -> Result<()> {
        let mut held: Vec<(Key, Direction)> = Vec::new();
        let mut first_err: Option<HermitixError> = None;
        for op in ops {
            let (k, dir) = match op {
                KeyOp::Press(k) => (*k, Direction::Press),
                KeyOp::Release(k) => (*k, Direction::Release),
            };
            match self.enigo.key(k, dir) {
                Ok(()) => {
                    if dir == Direction::Press {
                        held.push((k, dir));
                    } else {
                        held.retain(|(hk, _)| *hk != k);
                    }
                }
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(HermitixError::Input(format!("组合注入失败: {e}")));
                    }
                    break; // 失败即停
                }
            }
        }
        // 尽力释放残留持键（含失败前已按下的 key 与修饰）。
        for (k, _) in held.iter().rev() {
            let _ = self.enigo.key(*k, Direction::Release);
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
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

/// 组合 → 有序注入操作序列（按键映射 P1 纯函数，单测锁定时序）：
/// 修饰按固定序 CTRL→ALT→SHIFT→WIN 按下（Q1 跨平台稳定），逆序释放。
/// - Tap：mods 按下 → key 按下+释放 → mods 逆序释放（原子序列）；
/// - Down：mods 按下 + key 按下（修饰保持，供持钥语义）；
/// - Up：key 释放 + mods 逆序释放。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyOp {
    Press(Key),
    Release(Key),
}

fn chord_ops(mods: Mods, key: Option<Key>, phase: Phase) -> Vec<KeyOp> {
    let mut ops = Vec::new();
    // Up 相位只释放不按下；Down/Tap 按固定序按下修饰。
    if phase != Phase::Up {
        for m in mods.press_sequence() {
            ops.push(KeyOp::Press(mod_key(m)));
        }
    }
    if let Some(k) = key {
        ops.push(match phase {
            Phase::Up => KeyOp::Release(k),
            Phase::Down | Phase::Tap => KeyOp::Press(k),
        });
    }
    if phase == Phase::Tap {
        if let Some(k) = key {
            ops.push(KeyOp::Release(k));
        }
    }
    // Down 相位修饰保持按下（持钥语义）；Tap/Up 逆序释放。
    if phase != Phase::Down {
        for m in mods.release_sequence() {
            ops.push(KeyOp::Release(mod_key(m)));
        }
    }
    ops
}

/// 单个修饰位 → enigo Key（press_sequence 只产出单位掩码）。
fn mod_key(m: Mods) -> Key {
    if m.contains(Mods::CTRL) {
        Key::Control
    } else if m.contains(Mods::ALT) {
        Key::Alt
    } else if m.contains(Mods::SHIFT) {
        Key::Shift
    } else {
        Key::Meta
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

/// 触摸→鼠标注入动作（策略表输出）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TouchPlan {
    /// 移动到触点 + 左键按下（首指 Down）。
    MoveAndPress,
    /// 仅移动（主指 Move）。
    Move,
    /// 左键释放（主指 Up）。
    Release,
    /// 忽略（重复 Down / 非主指 / 多指期间的次要触点）。
    Ignore,
}

/// 触摸→鼠标策略表（R3 P1，纯函数，单测覆盖）：
/// - 首指 Down → 移动 + 左键按下（触摸点按/拖动 = 鼠标左键语义）；
/// - 主指 Move → 移动；
/// - 主指（最后一指）Up → 左键释放；
/// - 其余（重复 Down、双指起第二指、多指期间次要触点的 Move/Up）→ 忽略。
///
/// 多指期间左键保持按下，直至最后一个触点抬起（真实触摸板同款语义）；
/// 双指捏合/拖动的 Ctrl+滚轮/滚轮映射属方案分期 P2（v0.7）。
fn touch_mouse_plan(
    active: &BTreeSet<u32>,
    id: u32,
    phase: TouchPhase,
) -> TouchPlan {
    let primary = active.len() == 1 && active.contains(&id);
    match phase {
        TouchPhase::Down => {
            if active.contains(&id) {
                TouchPlan::Ignore // 重复 Down（防客户端重发造成双击）
            } else if active.is_empty() {
                TouchPlan::MoveAndPress
            } else {
                TouchPlan::Ignore
            }
        }
        TouchPhase::Move => {
            if primary {
                TouchPlan::Move
            } else {
                TouchPlan::Ignore
            }
        }
        TouchPhase::Up => {
            if primary {
                TouchPlan::Release
            } else {
                TouchPlan::Ignore
            }
        }
    }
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

    use hermitix_core::Mods as M;

    /// Tap = 原子序列：修饰按下序 → key 按下+释放 → 修饰逆序释放。
    #[test]
    fn chord_ops_tap_full_sequence() {
        let ops = chord_ops(M::CTRL.union(Mods::ALT), Some(Key::F1), Phase::Tap);
        assert_eq!(
            ops,
            vec![
                KeyOp::Press(Key::Control),
                KeyOp::Press(Key::Alt),
                KeyOp::Press(Key::F1),
                KeyOp::Release(Key::F1),
                KeyOp::Release(Key::Alt),
                KeyOp::Release(Key::Control),
            ]
        );
    }

    /// 裸修饰（key=None）Down/Up = 持/放，修饰时序对称。
    #[test]
    fn chord_ops_bare_modifier_hold() {
        let down = chord_ops(Mods::SHIFT, None, Phase::Down);
        assert_eq!(down, vec![KeyOp::Press(Key::Shift)]);
        let up = chord_ops(Mods::SHIFT, None, Phase::Up);
        assert_eq!(up, vec![KeyOp::Release(Key::Shift)]);
    }

    /// 空 Tap（mods 与 key 均空）= 无操作；空修饰 Down = 仅按键。
    #[test]
    fn chord_ops_empty_cases() {
        assert!(chord_ops(Mods::default(), None, Phase::Tap).is_empty());
        assert_eq!(
            chord_ops(Mods::default(), Some(Key::A), Phase::Down),
            vec![KeyOp::Press(Key::A)]
        );
        assert_eq!(
            chord_ops(Mods::default(), Some(Key::A), Phase::Up),
            vec![KeyOp::Release(Key::A)]
        );
    }

    /// 四修饰全按：按下序 CTRL→ALT→SHIFT→WIN，释放严格逆序。
    #[test]
    fn chord_ops_full_mods_reverse_release() {
        let all = M::CTRL.union(M::ALT).union(M::SHIFT).union(M::WIN);
        let ops = chord_ops(all, None, Phase::Down);
        assert_eq!(
            ops,
            vec![
                KeyOp::Press(Key::Control),
                KeyOp::Press(Key::Alt),
                KeyOp::Press(Key::Shift),
                KeyOp::Press(Key::Meta),
            ]
        );
        let ops = chord_ops(all, None, Phase::Up);
        assert_eq!(
            ops,
            vec![
                KeyOp::Release(Key::Meta),
                KeyOp::Release(Key::Shift),
                KeyOp::Release(Key::Alt),
                KeyOp::Release(Key::Control),
            ]
        );
    }

    #[test]
    fn touch_plan_single_finger_maps_to_left_button() {
        // R3 P1：单指 Down/Move/Up → 移动+左键按下 / 移动 / 左键释放。
        let mut active = BTreeSet::new();
        assert_eq!(touch_mouse_plan(&active, 0, TouchPhase::Down), TouchPlan::MoveAndPress);
        active.insert(0);
        assert_eq!(touch_mouse_plan(&active, 0, TouchPhase::Move), TouchPlan::Move);
        assert_eq!(touch_mouse_plan(&active, 0, TouchPhase::Up), TouchPlan::Release);
        active.remove(&0);
        // 重复 Down：集合已含该指 → 忽略（防客户端重发造成双击）。
        active.insert(0);
        assert_eq!(touch_mouse_plan(&active, 0, TouchPhase::Down), TouchPlan::Ignore);
        active.remove(&0);
        // 空闲期 Move/Up（无按下态）忽略。
        assert_eq!(touch_mouse_plan(&active, 7, TouchPhase::Move), TouchPlan::Ignore);
        assert_eq!(touch_mouse_plan(&active, 7, TouchPhase::Up), TouchPlan::Ignore);
    }

    #[test]
    fn touch_plan_multi_finger_ignores_secondary_until_last_lift() {
        // R3 P1：双指期间次要触点全忽略、主指 Move 暂停注入、左键保持按下，
        // 最后一指抬起才释放（触摸板语义）；双指手势映射属 P2（v0.7）。
        let mut active = BTreeSet::new();
        active.insert(0);
        // 第二指按下：忽略，但活动集合登记（状态先行）。
        assert_eq!(touch_mouse_plan(&active, 1, TouchPhase::Down), TouchPlan::Ignore);
        active.insert(1);
        assert_eq!(touch_mouse_plan(&active, 0, TouchPhase::Move), TouchPlan::Ignore);
        assert_eq!(touch_mouse_plan(&active, 1, TouchPhase::Move), TouchPlan::Ignore);
        // 主指先抬：忽略（左键保持），集合收缩到副指。
        assert_eq!(touch_mouse_plan(&active, 0, TouchPhase::Up), TouchPlan::Ignore);
        active.remove(&0);
        // 副指成为主指：Move 恢复注入，抬起释放左键。
        assert_eq!(touch_mouse_plan(&active, 1, TouchPhase::Move), TouchPlan::Move);
        assert_eq!(touch_mouse_plan(&active, 1, TouchPhase::Up), TouchPlan::Release);
        active.remove(&1);
        assert!(active.is_empty());
    }
}
