//! hermitix-input/src/lib.rs 的测试（按规则 22 拆出）。

#[cfg(test)]
use super::*;

/// 协议字典 ↔ 主机注入映射对拍（keys.rs 模块文档警示的「两份键名表漂移」
/// 回归护栏）：字典内每个键名都必须能在主机侧解析为 enigo 物理键——
/// 否则客户端校验通过、主机静默丢键，用户侧表现为「按键没反应」。
#[test]
fn dictionary_and_host_injection_mapping_stay_in_sync() {
    let missing: Vec<String> = hermitix_core::keys::key_name_table()
        .into_iter()
        .filter(|name| key_from_name(name).is_none())
        .collect();
    assert!(
        missing.is_empty(),
        "字典内键名在主机侧不可注入（新增键名须同时补 key_from_name）：{missing:?}"
    );
}

/// 主机不支持集探测（P4 收尾）：当前各平台无「字典缺失」类不支持修饰，
/// 因此探测结果恒为 NONE——语义是「有据可依的预判」，不是「永不失败」。
/// 若未来某平台补齐静态事实探测（如平台键盘布局缺 Super），此断言
/// 必须先改成包含该位，防止探测函数悄悄失效变成永远返回空。
#[test]
fn probe_host_unsupported_mods_reports_injectable_host_truthfully() {
    let unsupported = super::probe_platform_unsupported_mods();
    assert_eq!(
        unsupported,
        Mods::NONE,
        "平台事实变化时必须同步修改探测实现（本测试防止探测函数悄悄失效）"
    );
    // 探测出口包装后位序不变（协议 Mods 位掩码 = 0/1/2/3）。
    assert_eq!(
        super::probe_host_unsupported_mods().bits(),
        unsupported.bits()
    );
}

/// 协议 Mods 位序对拍（ACK 能力字节消费方依赖此位序）：CTRL=bit0 …
/// WIN=bit3。若误改位序，主机不支持集经 ACK 传到客户端后会标错按钮。
#[test]
fn mods_bit_order_matches_protocol_cap_byte() {
    use hermitix_core::Mods as M;
    assert_eq!(M::CTRL.bits(), 0b0001);
    assert_eq!(M::ALT.bits(), 0b0010);
    assert_eq!(M::SHIFT.bits(), 0b0100);
    assert_eq!(M::WIN.bits(), 0b1000);
}

/// v0.7.1 鼠标漂移修复：归一化坐标 → 虚拟桌面绝对归一化坐标（SendInput
/// ABS|VIRTUALDESK）。副屏采集、负原点、退化度量三种场景语义锁定。
#[test]
fn virtual_desktop_coords_maps_secondary_and_negative_origins() {
    // 单主屏：采集矩形 = 虚拟桌面，(0,0)/(1,1) 恒映射 0/65535。
    let (dx, dy) = virtual_desktop_coords(0.0, 0.0, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    assert_eq!((dx, dy), (0, 0));
    let (dx, dy) = virtual_desktop_coords(1.0, 1.0, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    assert_eq!((dx, dy), (65535, 65535));
    // 副屏在右（rect 原点右移）：左上角不再映射 0，而是副屏原点在虚拟桌面的位置。
    let (dx0, dy0) = virtual_desktop_coords(0.0, 0.0, (1920, 0, 1600, 900), (0, 0, 3520, 1080));
    assert_eq!(dy0, 0);
    // (1920 - 0) * 65535 / (3520 - 1) ≈ 35757（像素内插：span-1 步进）。
    assert!((dx0 - 35757).abs() <= 1, "dx0={dx0}");
    // 右边缘 = 虚拟桌面最右像素 → 65535；底边缘 = 副屏底部像素 y=899，
    // 虚拟桌面高 1080 → 899 * 65535/1079 ≈ 54602（异构高度下的正确落点）。
    let (dx1, dy1) = virtual_desktop_coords(1.0, 1.0, (1920, 0, 1600, 900), (0, 0, 3520, 1080));
    assert_eq!(dx1, 65535);
    assert!((dy1 - 54602).abs() <= 1, "dy1={dy1}");
    // 副屏在左（负原点）：左上角 → 0，右下角 → 副屏末端像素归一化值。
    let (dxn, _) = virtual_desktop_coords(0.0, 0.0, (-1920, 0, 1920, 1080), (-1920, 0, 3840, 1080));
    assert_eq!(dxn, 0);
    // 退化：单轴虚拟桌面度量异常（v_span<=1）时该轴落 0，另一轴仍正常映射；
    // 双轴均退化（vdesk 1x1）或采集矩形零宽 → 整体 (0,0)（调用方上层兜底）。
    assert_eq!(
        virtual_desktop_coords(0.5, 0.5, (0, 0, 1920, 1080), (0, 0, 1, 1080)),
        (0, 32768)
    );
    assert_eq!(
        virtual_desktop_coords(0.5, 0.5, (0, 0, 1920, 1080), (0, 0, 1, 1)),
        (0, 0)
    );
    assert_eq!(
        virtual_desktop_coords(0.5, 0.5, (0, 0, 0, 0), (0, 0, 1920, 1080)),
        (0, 0)
    );
}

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
    // P4 组合工具条：PrtSc 本机被 OS 吞，靠工具条显式合成发送。
    ("printscreen", Key::PrintScr),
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
    assert_eq!(
        touch_mouse_plan(&active, 0, TouchPhase::Down),
        TouchPlan::MoveAndPress
    );
    active.insert(0);
    assert_eq!(
        touch_mouse_plan(&active, 0, TouchPhase::Move),
        TouchPlan::Move
    );
    assert_eq!(
        touch_mouse_plan(&active, 0, TouchPhase::Up),
        TouchPlan::Release
    );
    active.remove(&0);
    // 重复 Down：集合已含该指 → 忽略（防客户端重发造成双击）。
    active.insert(0);
    assert_eq!(
        touch_mouse_plan(&active, 0, TouchPhase::Down),
        TouchPlan::Ignore
    );
    active.remove(&0);
    // 空闲期 Move/Up（无按下态）忽略。
    assert_eq!(
        touch_mouse_plan(&active, 7, TouchPhase::Move),
        TouchPlan::Ignore
    );
    assert_eq!(
        touch_mouse_plan(&active, 7, TouchPhase::Up),
        TouchPlan::Ignore
    );
}

#[test]
fn touch_plan_multi_finger_ignores_secondary_until_last_lift() {
    // R3 P1：双指期间次要触点全忽略、主指 Move 暂停注入、左键保持按下，
    // 最后一指抬起才释放（触摸板语义）；双指手势映射属 P2（v0.7）。
    let mut active = BTreeSet::new();
    active.insert(0);
    // 第二指按下：忽略，但活动集合登记（状态先行）。
    assert_eq!(
        touch_mouse_plan(&active, 1, TouchPhase::Down),
        TouchPlan::Ignore
    );
    active.insert(1);
    assert_eq!(
        touch_mouse_plan(&active, 0, TouchPhase::Move),
        TouchPlan::Ignore
    );
    assert_eq!(
        touch_mouse_plan(&active, 1, TouchPhase::Move),
        TouchPlan::Ignore
    );
    // 主指先抬：忽略（左键保持），集合收缩到副指。
    assert_eq!(
        touch_mouse_plan(&active, 0, TouchPhase::Up),
        TouchPlan::Ignore
    );
    active.remove(&0);
    // 副指成为主指：Move 恢复注入，抬起释放左键。
    assert_eq!(
        touch_mouse_plan(&active, 1, TouchPhase::Move),
        TouchPlan::Move
    );
    assert_eq!(
        touch_mouse_plan(&active, 1, TouchPhase::Up),
        TouchPlan::Release
    );
    active.remove(&1);
    assert!(active.is_empty());
}
