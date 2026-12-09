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
    /// 采集显示器矩形（虚拟桌面坐标）；Some 时 Windows 走
    /// SendInput(ABS|VIRTUALDESK) 精确落点，None/非 Windows 退回 enigo。
    capture_rect: Option<(i32, i32, u32, u32)>,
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
            capture_rect: None,
        })
    }

    /// 指定采集显示器矩形（虚拟桌面坐标，由主机侧 enumerate_monitors 提供）。
    /// None = 未指定：退回 enigo 主显示器注入路径（单主屏场景等价）。
    pub fn set_capture_rect(&mut self, rect: Option<(i32, i32, u32, u32)>) {
        self.capture_rect = rect;
    }

    /// 注入单个事件。
    pub fn apply(&mut self, event: &InputEvent) -> Result<()> {
        match event {
            InputEvent::MouseMove { nx, ny } => {
                self.inject_mouse_move(*nx, *ny)?;
            }
            InputEvent::MouseButton { button, down } => {
                // v0.43.2：侧键 3/4 映射 enigo Back/Forward（enigo 0.6.1 有这两个
                // 变体，SendInput 走 XBUTTON1/XBUTTON2）；仍不认识的号明确报错。
                let btn = match button {
                    0 => Button::Left,
                    1 => Button::Right,
                    2 => Button::Middle,
                    3 => Button::Back,
                    4 => Button::Forward,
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
            InputEvent::Nack { seq, .. } => {
                tracing::debug!(seq, "收到 Nack（注入方向不应出现，忽略）");
            }
            // 触摸→鼠标策略表（R3 P1，v0.6）：单指 Down/Move/Up → 移动+左键按下/
            // 移动/左键释放。双指捏合/拖动、长按右键属方案分期 P2（v0.7）。
            InputEvent::Touch {
                id, phase, nx, ny, ..
            } => {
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
    ///
    /// 多显示器修正（v0.7.1 鼠标漂移修复）：enigo 0.6.1 的 `move_mouse(Abs)`
    /// 按主显示器归一化且未置 MOUSEEVENTF_VIRTUALDESK（源码 TODO 实证），副屏
    /// 采集时归一化坐标会被错误映射到主屏 → 落点系统性偏移。Windows 上已指定
    /// 采集矩形时改走 SendInput(ABS|VIRTUALDESK)：先按采集矩形换算为虚拟桌面
    /// 绝对像素，再按虚拟桌面整体归一化，天然支持副屏/负原点拓扑。
    fn inject_mouse_move(&mut self, nx: f32, ny: f32) -> Result<()> {
        self.last_mouse = (nx, ny);
        #[cfg(windows)]
        if let (Some(rect), Some(vdesk)) = (self.capture_rect, win::virtual_desktop_bounds()) {
            let (dx, dy) = virtual_desktop_coords(nx, ny, rect, vdesk);
            win::move_mouse_absolute_virtual_desktop(dx, dy)
                .map_err(|e| HermitixError::Input(format!("鼠标移动失败: {e}")))?;
            return Ok(());
        }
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

/// 采集矩形归一化坐标 → 虚拟桌面绝对归一化坐标（SendInput MOUSEEVENTF_ABSOLUTE
/// | MOUSEEVENTF_VIRTUALDESK 用，取值 0..=65535 覆盖整个虚拟桌面）。
///
/// 公式（MSDN）：`dx = (x - XVirtualScreen) * 65535 / (CxVirtualScreen - 1)`。
/// 归一化 1.0 对应采集矩形最后一个像素（span-1 步进），左上角对应采集矩形
/// 原点；负原点（副屏在主屏左/上）与多屏异构分辨率均正确。`v_span <= 1`
/// （取不到虚拟桌面度量）或 `span == 0` 时落 0，由调用方上层兜底。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn virtual_desktop_coords(
    nx: f32,
    ny: f32,
    rect: (i32, i32, u32, u32),
    vdesk: (i32, i32, u32, u32),
) -> (i32, i32) {
    let axis = |n: f32, origin: i32, span: u32, v_origin: i32, v_span: u32| -> i32 {
        if v_span <= 1 || span == 0 {
            return 0;
        }
        let p = origin as f64 + n.clamp(0.0, 1.0) as f64 * (span.saturating_sub(1) as f64);
        let rel = (p - v_origin as f64) * 65535.0 / (v_span as f64 - 1.0);
        rel.round().clamp(0.0, 65535.0) as i32
    };
    (
        axis(nx, rect.0, rect.2, vdesk.0, vdesk.2),
        axis(ny, rect.1, rect.3, vdesk.1, vdesk.3),
    )
}

/// Windows 输入注入直行通道（SendInput + GetSystemMetrics）。
#[cfg(windows)]
mod win {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE,
        MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    /// 虚拟桌面边界 (x, y, width, height)（SM_*VIRTUALSCREEN）；度量异常返回 None。
    pub fn virtual_desktop_bounds() -> Option<(i32, i32, u32, u32)> {
        let w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        if w <= 0 || h <= 0 {
            return None;
        }
        let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        Some((x, y, w as u32, h as u32))
    }

    /// SendInput 绝对移动（dx/dy 已按虚拟桌面归一化到 0..=65535）。
    /// 返回 Err 时含 GetLastError 说明；调用方转 HermitixError::Input。
    pub fn move_mouse_absolute_virtual_desktop(dx: i32, dy: i32) -> Result<(), String> {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
        if sent == 1 {
            Ok(())
        } else {
            let err = unsafe { windows::Win32::Foundation::GetLastError() };
            Err(format!(
                "SendInput 未注入（sent={sent}, GetLastError={:?}）",
                err.0
            ))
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

/// 主机注入能力探测（按键映射 P4 收尾，设计 4.5「本地不支持集」）：
/// 返回**本机一定不可注入的修饰位**（组合工具条据此预置按钮不可用，
/// 用户不再逐个发送去撞 Nack）。
///
/// 语义与不做什么（诚实边界）：
/// - OS 级吞键（如 Linux 图形环境从不注册 Super/Win 修饰、某些 Wayland
///   合成器直接丢弃）无法无副作用实测——真按一下会当场触发系统行为。
///   此类组合**一律不预判**，权威反馈保留在 Nack 通道（设计 4.7）。
/// - 本函数只探测**协议层可保证的事实**：协议字典里根本不存在的修饰键名，
///   主机在展开 Chord 序列时必然失败（Enigo/平台键盘布局无对应物理键）。
/// - 未知键名属于导入期纯函数校验（`key_from_name` 双侧对拍单测已锁死），
///   不进运行时探测集——这里返回空集 = 无预置不支持。
///
/// 返回掩码与协议 `Mods` 位序一致（bit0 CTRL / bit1 ALT / bit2 SHIFT / bit3 WIN）。
pub fn probe_host_unsupported_mods() -> Mods {
    Mods::NONE.union(probe_platform_unsupported_mods())
}

/// 平台分支：Windows 下 enigo 走 SendInput 全键盘注入，四修饰均可合成
/// （无「字典缺失」类不支持）；非 Windows 平台若无对应物理键布局，
/// 由各平台模块在此追加。当前均返回 NONE——真实不支持集靠 Nack 兜底。
#[cfg(windows)]
fn probe_platform_unsupported_mods() -> Mods {
    Mods::NONE
}

#[cfg(not(windows))]
fn probe_platform_unsupported_mods() -> Mods {
    Mods::NONE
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
        "printscreen" => Key::PrintScr,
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
fn touch_mouse_plan(active: &BTreeSet<u32>, id: u32, phase: TouchPhase) -> TouchPlan {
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

// 测试按规则 22（单代码文件 ≤800 行）拆到子目录模块。
pub use stuck_key_sweep::release_stuck_modifiers;

/// 修饰键兜底清扫与活性探针（按规则 22 独立成文件）。
pub mod stuck_key_sweep;

#[cfg(test)]
mod tests;
