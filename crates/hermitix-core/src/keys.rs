//! 协议键名字典与展示层（按键映射 D6/D7：按键表是数据，不是 if-else 链）。
//!
//! 本模块是键名合法性的唯一事实源：配置校验（P3 KeyBinding）、客户端采集
//! `key_name`、主机注入 `key_from_name` 三方共用同一集合。旧实现中该表内嵌于
//! `hermitix-twin/src/ui.rs`（`valid_key_name`），P3 起上收到 core，UI/配置
//! 层不再各自维护副本（消除「两份键名表漂移」类回归）。
//!
//! 注意：当前仍沿用旧键名字典（`f1`/`kp_1`/`pageup`…）。D6 协议键名标准对齐
//! Web `KeyboardEvent.code` 子集（`KeyA`/`F1`/`Numpad1`…）属按键映射后续分期，
//! 届时本表整体切换、调用方语义不变。

/// 单字符字母数字（a-z / 0-9）是否合法键名。
fn is_alnum_name(name: &str) -> bool {
    name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric()
}

/// F1-F12 / kp_0-kp_9 前缀键（旧键名黑话在展示层翻译，合法性只看格式）。
fn is_prefixed_key(name: &str) -> bool {
    if let Some(number) = name.strip_prefix('f').and_then(|v| v.parse::<u32>().ok()) {
        return (1..=12).contains(&number);
    }
    if let Some(number) = name.strip_prefix("kp_").and_then(|v| v.parse::<u32>().ok()) {
        return number <= 9;
    }
    false
}

/// 命名键合法集（编辑/控制/修饰/方向）。
fn is_named_key(name: &str) -> bool {
    matches!(
        name,
        "enter"
            | "space"
            | "esc"
            | "tab"
            | "backspace"
            | "shift"
            | "ctrl"
            | "alt"
            | "win"
            | "up"
            | "down"
            | "left"
            | "right"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "insert"
            | "delete"
            // P4 组合工具条：PrtSc 属「本机被 OS 吞键」一族，只能由工具条
            // 显式合成发送，故须在协议字典内（否则 valid_key_name 拒绝，
            // 工具条构造 Chord 时配置校验先失败）。
            | "printscreen"
    )
}

/// 键名是否在协议字典内（采集/注入/配置校验共用）。
pub fn valid_key_name(name: &str) -> bool {
    is_alnum_name(name) || is_prefixed_key(name) || is_named_key(name)
}

/// 键名的中文展示名（设置页生效键表/键位说明页双列展示用；未知键回原名）。
pub fn key_display_name(name: &str) -> &'static str {
    match name {
        "enter" => "回车",
        "space" => "空格",
        "esc" => "退出键",
        "tab" => "制表键",
        "backspace" => "退格",
        "shift" => "上档键 Shift",
        "ctrl" => "控制键 Ctrl",
        "alt" => "换档键 Alt",
        "win" => "徽标键 Win",
        "up" => "上箭头",
        "down" => "下箭头",
        "left" => "左箭头",
        "right" => "右箭头",
        "home" => "行首 Home",
        "end" => "行尾 End",
        "pageup" => "上翻页",
        "pagedown" => "下翻页",
        "insert" => "插入",
        "delete" => "删除",
        "printscreen" => "截屏",
        _ => "",
    }
}

/// 协议字典内的全部键名（生效键表数据源，按类型分组、组内字典序稳定）。
/// 分组：字母数字 → 功能键 → 编辑控制键 → 方向键 → 小键盘。
pub fn key_name_table() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for c in b'a'..=b'z' {
        names.push((c as char).to_string());
    }
    for c in b'0'..=b'9' {
        names.push((c as char).to_string());
    }
    for n in 1..=12 {
        names.push(format!("f{n}"));
    }
    for n in 0..=9 {
        names.push(format!("kp_{n}"));
    }
    names.extend(
        [
            "enter",
            "space",
            "esc",
            "tab",
            "backspace",
            "shift",
            "ctrl",
            "alt",
            "win",
            "up",
            "down",
            "left",
            "right",
            "home",
            "end",
            "pageup",
            "pagedown",
            "insert",
            "delete",
            "printscreen",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    names
}

/// 修饰键名集合（与 [`crate::model::modifier_for_key`] 同一判定；此处供
/// 组合解析判断「键名段是否为修饰」用）。
pub fn is_modifier_key(name: &str) -> bool {
    matches!(name, "ctrl" | "alt" | "shift" | "win")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_key_name_accepts_dictionary_and_rejects_unknown() {
        for name in key_name_table() {
            assert!(valid_key_name(&name), "{name} 应在字典内");
        }
        // 黑话旧名/超范围键名一律拒绝
        for bad in ["f13", "f0", "kp_10", "foo", "", "KeyA", "numpad1"] {
            assert!(!valid_key_name(bad), "{bad} 应被拒绝");
        }
    }

    #[test]
    fn display_name_covers_named_keys_and_falls_back_empty() {
        assert_eq!(key_display_name("home"), "行首 Home");
        assert_eq!(key_display_name("zz"), "");
        assert_eq!(key_display_name("enter"), "回车");
    }

    #[test]
    fn modifier_keys_match_model() {
        assert!(is_modifier_key("ctrl"));
        assert!(!is_modifier_key("ctrl_lock"));
        assert!(!is_modifier_key("enter"));
    }

    /// P4 组合工具条：PrtSc 属「本机被 OS 吞键」一族（全屏截图只能由工具条
    /// 显式发送），故必须在协议字典、展示名与键名表三处齐备——缺一处即
    /// 导致配置校验拒绝或生效键表不可见。
    #[test]
    fn printscreen_is_a_first_class_key_for_combo_toolbar() {
        assert!(valid_key_name("printscreen"));
        assert_eq!(key_display_name("printscreen"), "截屏");
        assert!(key_name_table().contains(&"printscreen".to_string()));
        // 不是修饰键：组合录制里不可当作修饰源。
        assert!(!is_modifier_key("printscreen"));
    }
}
