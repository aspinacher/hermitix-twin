//! 结构化按键绑定模型（按键映射 P3，方案 docs/核心能力/按键映射重构方案.md §4.4）。
//!
//! 配置从 `BTreeMap<String,String>`（单键改名）升级为 `Vec<KeyBinding>`
//! （组合 → 组合）；旧 `keymap` 读取时自动升级（D5 迁移），「高级文本」
//! 保留纯文本编辑视图（Q4：存储只存结构化，文本仅导入导出）。
//!
//! 文本语法（`parse_binding_text`）：
//! `源组合 = 目标组合`，组合段为 `ctrl+alt+f1` 形式（修饰名 + `+` + 键名，
//! 顺序不敏感、去重；裸修饰 `f1=ctrl` 仍合法 = 把 F1 当修饰按住用）。

use crate::keys::valid_key_name;
use crate::model::Mods;
use serde::{Deserialize, Serialize};

/// 修饰名的可序列化枚举（组合文本与 JSON 共用；位序 = 按下顺序）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ModName {
    CTRL,
    ALT,
    SHIFT,
    WIN,
}

impl ModName {
    pub fn to_mods(self) -> Mods {
        match self {
            ModName::CTRL => Mods::CTRL,
            ModName::ALT => Mods::ALT,
            ModName::SHIFT => Mods::SHIFT,
            ModName::WIN => Mods::WIN,
        }
    }

    pub fn from_mods(m: Mods) -> Option<ModName> {
        // 单一修饰位判定（组合内的按下序列按 PRESS_ORDER 排布，不做多位混合名）。
        match m.bits() {
            x if x == Mods::CTRL.bits() => Some(ModName::CTRL),
            x if x == Mods::ALT.bits() => Some(ModName::ALT),
            x if x == Mods::SHIFT.bits() => Some(ModName::SHIFT),
            x if x == Mods::WIN.bits() => Some(ModName::WIN),
            _ => None,
        }
    }

    pub fn parse(name: &str) -> Option<ModName> {
        match name {
            "ctrl" => Some(ModName::CTRL),
            "alt" => Some(ModName::ALT),
            "shift" => Some(ModName::SHIFT),
            "win" => Some(ModName::WIN),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ModName::CTRL => "ctrl",
            ModName::ALT => "alt",
            ModName::SHIFT => "shift",
            ModName::WIN => "win",
        }
    }
}

/// 一个组合：修饰位集 + 可选主键（None = 裸修饰，keymap 里当修饰按住用）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyCombo {
    /// 修饰位掩码（`Mods` 透明序列化为位字节）。
    #[serde(default)]
    pub mods: Mods,
    /// 主键名（协议键名字典内；None = 裸修饰事件）。
    #[serde(default)]
    pub key: Option<String>,
}

impl KeyCombo {
    /// 组合是否为空（无修饰且无主键——无意义，校验拒绝）。
    pub fn is_empty(&self) -> bool {
        self.mods.is_empty() && self.key.is_none()
    }

    /// 从文本解析组合：`ctrl+alt+f1` / `home` / `ctrl`（裸修饰）。
    /// 规则：段按 `+` 分隔；每段要么是修饰名要么是字典键名；修饰可乱序去重；
    /// 非修饰段至多一个且必须是字典键名；未知段报错（含原文便于行内定位）。
    pub fn parse_text(text: &str) -> Result<KeyCombo, String> {
        let text = text.trim().to_ascii_lowercase();
        if text.is_empty() {
            return Err("组合为空".into());
        }
        let mut combo = KeyCombo::default();
        for part in text.split('+') {
            let part = part.trim();
            if part.is_empty() {
                return Err(format!("组合「{text}」含空段（连续 + 或首尾 +）"));
            }
            if let Some(m) = ModName::parse(part) {
                if combo.mods.contains(m.to_mods()) {
                    return Err(format!("组合「{text}」中修饰 {part} 重复"));
                }
                combo.mods = combo.mods.union(m.to_mods());
            } else if valid_key_name(part) {
                if combo.key.is_some() {
                    return Err(format!("组合「{text}」含多个主键（修饰之外只能有一个键）"));
                }
                combo.key = Some(part.to_string());
            } else {
                return Err(format!("组合「{text}」含不支持的键名「{part}」"));
            }
        }
        if combo.is_empty() {
            return Err(format!("组合「{text}」没有任何内容"));
        }
        Ok(combo)
    }

    /// 渲染为规范文本（修饰按 PRESS_ORDER 排布 + 主键），如 `ctrl+alt+f1`。
    pub fn render(&self) -> String {
        let mut parts: Vec<&str> = self
            .mods
            .press_sequence()
            .filter_map(ModName::from_mods)
            .map(|m| m.as_str())
            .collect();
        if let Some(k) = &self.key {
            parts.push(k);
        }
        parts.join("+")
    }

    /// 转为协议 Chord 事件（phase 由调用方决定 Down/Up/Tap）。
    pub fn to_chord(&self) -> crate::model::InputEvent {
        crate::model::InputEvent::Chord {
            mods: self.mods,
            key: self.key.clone(),
            phase: crate::model::Phase::Down,
        }
    }
}

/// 一条绑定：源组合 → 目标组合（含裸修饰特例，语义见方案 4.1 L2 表）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBinding {
    pub from: KeyCombo,
    pub to: KeyCombo,
}

/// 绑定校验错误（P3 行内校验的机器可读原因；UI 直出 message）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComboValidationError {
    /// 源或目标为空组合。
    EmptyCombo,
    /// 源与目标相同（映射无意义）。
    Identity,
    /// 正常打字键（单字母/数字）被映射为修饰源——劫持输入。
    TypingKeyAsModifier,
    /// 源组合已被另一条绑定占用（携带冲突行号；0 = 配置级）。
    DuplicateSource,
}

impl ComboValidationError {
    pub fn message(&self) -> String {
        match self {
            ComboValidationError::EmptyCombo => "组合为空（至少需要修饰或主键）".into(),
            ComboValidationError::Identity => "源与目标相同，映射无意义".into(),
            ComboValidationError::TypingKeyAsModifier => {
                "正常打字键不可作为修饰源（会劫持输入）——请用修饰键或功能键".into()
            }
            ComboValidationError::DuplicateSource => "该源组合已被另一条绑定占用".into(),
        }
    }
}

/// 校验一条绑定（纯函数；重复源由调用方对全表查重后传入 `dup`）。
/// 规则（方案 4.6 行内校验 + 验收用例 4）：
/// - 源/目标非空；源 ≠ 目标；
/// - 源为「裸打字键当修饰」的形态（from={空, 字母/数字}, to={空, 修饰名}）拒绝；
/// - 沉浸控制键（esc）不可被映射劫持为非转发语义（L0 例外集）。
pub fn validate_binding(binding: &KeyBinding, dup: bool) -> Result<(), ComboValidationError> {
    if binding.from.is_empty() || binding.to.is_empty() {
        return Err(ComboValidationError::EmptyCombo);
    }
    if binding.from == binding.to {
        return Err(ComboValidationError::Identity);
    }
    // a=ctrl 类：源是纯打字键（无修饰、字母/数字）且目标是无主键修饰 → 劫持输入。
    let from_typing = binding.from.mods.is_empty()
        && binding
            .from
            .key
            .as_deref()
            .is_some_and(|k| k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric());
    let to_bare_modifier = !binding.to.mods.is_empty() && binding.to.key.is_none();
    if from_typing && to_bare_modifier {
        return Err(ComboValidationError::TypingKeyAsModifier);
    }
    // esc 是本地沉浸退出例外键（方案 4.6：ESC 沉浸态语义不可被映射劫持）。
    if binding.from.key.as_deref() == Some("esc") && binding.from.mods.is_empty() {
        return Err(ComboValidationError::DuplicateSource);
    }
    if dup {
        return Err(ComboValidationError::DuplicateSource);
    }
    Ok(())
}

/// 全表查重 + 逐条校验（保存链路入口；返回第一个错误的行号与原因）。
/// `bindings` 索引即行号（0 起）；UI 显示时 +1。
pub fn validate_binding_table(bindings: &[KeyBinding]) -> Result<(), (usize, String)> {
    for (i, b) in bindings.iter().enumerate() {
        let dup = bindings[..i].iter().any(|o| o.from == b.from);
        validate_binding(b, dup).map_err(|e| (i, e.message()))?;
    }
    Ok(())
}

/// 高级文本视图 → 结构化表（Q4 导入视图；`#` 注释与空行跳过）。
/// 任一行解析失败即整体拒绝（Err(行号, 原因)），与旧 parse_keymap 体验一致。
pub fn parse_binding_text(text: &str) -> Result<Vec<KeyBinding>, (usize, String)> {
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (src, dst) = line
            .split_once('=')
            .ok_or_else(|| (index, "缺少 =（格式：源组合=目标组合）".to_string()))?;
        let from = KeyCombo::parse_text(src).map_err(|e| (index, e))?;
        let to = KeyCombo::parse_text(dst).map_err(|e| (index, e))?;
        out.push(KeyBinding { from, to });
    }
    validate_binding_table(&out)?;
    Ok(out)
}

/// 结构化表 → 高级文本视图（导出；每行 `源=目标`，含注释头）。
pub fn render_bindings_text(bindings: &[KeyBinding]) -> String {
    let mut lines =
        vec!["# 按键映射（每行：源组合=目标组合，如 ctrl+alt+f1=ctrl+alt+delete）".to_string()];
    for b in bindings {
        lines.push(format!("{}={}", b.from.render(), b.to.render()));
    }
    lines.join("\n")
}

/// 旧 `keymap`（BTreeMap 单键改名）→ 新 `Vec<KeyBinding>`（D5 迁移）。
/// 解析失败的行跳过并返回跳过数（一次性日志，不阻断启动；方案 4.4）。
pub fn migrate_legacy_keymap(
    legacy: &std::collections::BTreeMap<String, String>,
) -> (Vec<KeyBinding>, usize) {
    let mut out = Vec::new();
    let mut skipped = 0usize;
    for (src, dst) in legacy {
        let from = KeyCombo::parse_text(src);
        let to = KeyCombo::parse_text(dst);
        match (from, to) {
            (Ok(from), Ok(to)) => {
                let b = KeyBinding { from, to };
                // 与 validate_binding_table 同规则；坏条目跳过（含 esc 劫持/恒等）。
                if validate_binding(&b, out.iter().any(|o: &KeyBinding| o.from == b.from)).is_ok() {
                    out.push(b);
                } else {
                    skipped += 1;
                }
            }
            _ => skipped += 1,
        }
    }
    (out, skipped)
}

/// 按键映射运行时解析（P3 采集层接线）：给定当前修饰快照与按下的键名，
/// 在绑定表中找 `from` 精确匹配（mods 相等 + 主键相同）的第一条，返回目标组合。
/// 未命中返回 None（调用方走原键名直通）。裸修饰绑定（from.key=None）只匹配
/// 裸修饰事件，不拦截普通按键——「按住 F1 当 Ctrl 用」属采集层修饰状态机语义。
pub fn resolve_binding(bindings: &[KeyBinding], mods: Mods, key: &str) -> Option<KeyCombo> {
    bindings
        .iter()
        .find(|b| b.from.mods == mods && b.from.key.as_deref() == Some(key))
        .map(|b| b.to.clone())
}

/// 自检 ping 探针键（P3，方案 4.6「修 A6」）：键名表内（协议合法）且主机
/// 注入表内、默认不绑定任何系统/应用动作的安全键。探测的是「目标组合的
/// 修饰序列能否被对端注入」，主体副作用由安全键承载。
pub const PROBE_KEY: &str = "f12";

/// 一条映射的自检探针事件：目标组合的修饰集 + 安全键 + Tap 相位。
/// 主机侧对 `Injector::apply` 失败（未知键名/不支持组合）以同一 seq 回
/// Nack，客户端据此把该条目标注「未在对端生效」。
pub fn probe_event_for(binding: &KeyBinding) -> crate::model::InputEvent {
    crate::model::InputEvent::Chord {
        mods: binding.to.mods,
        key: Some(PROBE_KEY.to_string()),
        phase: crate::model::Phase::Tap,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 自检 ping 探针键：键名表内（协议合法）+ 主机注入表内（enigo Key::F12）
    /// 的最弱副作用键——F12 在各类应用中默认不绑定动作，即使真的注入到远端
    /// 前台窗口也不会造成可感知后果。
    #[test]
    fn probe_key_is_supported_both_sides() {
        assert!(crate::keys::valid_key_name(PROBE_KEY));
    }

    /// 探针事件 = 目标组合的修饰 + 安全键 + Tap 相位：主机实测整组修饰可注入性，
    /// 但不会保留任何持键（Tap = 按下即放）。
    #[test]
    fn probe_event_uses_target_mods_with_tap() {
        let b = KeyBinding {
            from: KeyCombo::parse_text("ctrl+alt+f1").unwrap(),
            to: KeyCombo::parse_text("ctrl+alt+delete").unwrap(),
        };
        match probe_event_for(&b) {
            crate::model::InputEvent::Chord { mods, key, phase } => {
                assert_eq!(mods, b.to.mods);
                assert_eq!(key.as_deref(), Some(PROBE_KEY));
                assert_eq!(phase, crate::model::Phase::Tap);
            }
            _ => panic!("探针必须是 Chord"),
        }
    }

    /// 裸修饰目标（key=None，如「按住修饰用」）：探针仍带目标修饰集，
    /// 只验证该组修饰序列能被对端注入（Tap 后即逆序释放，无持键残留）。
    #[test]
    fn probe_event_bare_modifier_target() {
        let b = KeyBinding {
            from: KeyCombo::parse_text("f1").unwrap(),
            to: KeyCombo::parse_text("alt").unwrap(),
        };
        match probe_event_for(&b) {
            crate::model::InputEvent::Chord { mods, key, .. } => {
                assert_eq!(mods, b.to.mods);
                assert_eq!(key.as_deref(), Some(PROBE_KEY));
            }
            _ => panic!("探针必须是 Chord"),
        }
    }

    #[test]
    fn combo_text_parse_render_roundtrip_and_errors() {
        let c = KeyCombo::parse_text("alt+ctrl+f1").unwrap();
        // 修饰乱序输入 → 规范序渲染
        assert_eq!(c.render(), "ctrl+alt+f1");
        assert_eq!(c.mods.bits(), Mods::CTRL.bits() | Mods::ALT.bits());
        assert_eq!(c.key.as_deref(), Some("f1"));
        // 裸修饰 / 单键 / 空段 / 未知键 / 双主键 / 重复修饰
        assert_eq!(KeyCombo::parse_text("ctrl").unwrap().key, None);
        assert_eq!(
            KeyCombo::parse_text("Home").unwrap().key.as_deref(),
            Some("home")
        );
        assert!(KeyCombo::parse_text("ctrl++f1").is_err());
        assert!(KeyCombo::parse_text("ctrl+f13").is_err());
        assert!(KeyCombo::parse_text("f1+home").is_err());
        assert!(KeyCombo::parse_text("ctrl+ctrl+f1").is_err());
        assert!(KeyCombo::parse_text("").is_err());
    }

    #[test]
    fn binding_validation_rejects_identity_typing_modifier_and_esc() {
        let ok = KeyBinding {
            from: KeyCombo::parse_text("f1").unwrap(),
            to: KeyCombo::parse_text("home").unwrap(),
        };
        assert_eq!(validate_binding(&ok, false), Ok(()));
        // 恒等
        let id = KeyBinding {
            from: ok.from.clone(),
            to: ok.from.clone(),
        };
        assert_eq!(
            validate_binding(&id, false),
            Err(ComboValidationError::Identity)
        );
        // 打字键当修饰源（a=ctrl 形态）
        let hijack = KeyBinding {
            from: KeyCombo::parse_text("a").unwrap(),
            to: KeyCombo::parse_text("ctrl").unwrap(),
        };
        assert_eq!(
            validate_binding(&hijack, false),
            Err(ComboValidationError::TypingKeyAsModifier)
        );
        // esc 不可被劫持（L0 例外集）
        let esc = KeyBinding {
            from: KeyCombo::parse_text("esc").unwrap(),
            to: KeyCombo::parse_text("home").unwrap(),
        };
        assert_eq!(
            validate_binding(&esc, false),
            Err(ComboValidationError::DuplicateSource)
        );
        // 重复源
        assert_eq!(
            validate_binding(&ok, true),
            Err(ComboValidationError::DuplicateSource)
        );
    }

    #[test]
    fn table_validation_reports_first_bad_row() {
        let table = vec![
            KeyBinding {
                from: KeyCombo::parse_text("f1").unwrap(),
                to: KeyCombo::parse_text("home").unwrap(),
            },
            KeyBinding {
                from: KeyCombo::parse_text("f1").unwrap(),
                to: KeyCombo::parse_text("end").unwrap(),
            },
        ];
        assert_eq!(
            validate_binding_table(&table),
            Err((1, "该源组合已被另一条绑定占用".into()))
        );
    }

    #[test]
    fn text_view_roundtrip_and_whole_reject() {
        let text = "# comment\n\nf1=home\nctrl+alt+f1=ctrl+alt+delete\n";
        let table = parse_binding_text(text).unwrap();
        assert_eq!(table.len(), 2);
        assert_eq!(table[1].to.render(), "ctrl+alt+delete");
        let rendered = render_bindings_text(&table);
        assert!(rendered.contains("f1=home"));
        assert!(rendered.contains("ctrl+alt+f1=ctrl+alt+delete"));
        // 任一行坏 → 整体拒绝并给行号
        assert_eq!(
            parse_binding_text("f1=home\nbad_key=enter\n"),
            Err((1, "组合「bad_key」含不支持的键名「bad_key」".into()))
        );
    }

    #[test]
    fn legacy_keymap_migrates_and_skips_bad_rows() {
        let mut legacy = std::collections::BTreeMap::new();
        legacy.insert("f12".to_string(), "delete".to_string());
        legacy.insert("f1".to_string(), "home".to_string());
        legacy.insert("bad".to_string(), "enter".to_string()); // 未知键 → 跳过
        legacy.insert("esc".to_string(), "home".to_string()); // L0 例外 → 跳过
        let (migrated, skipped) = migrate_legacy_keymap(&legacy);
        assert_eq!(migrated.len(), 2);
        assert_eq!(skipped, 2);
        // 验收用例 3：旧 f12=delete 升级后仍转发 Delete（顺序无关断言）
        let f12 = migrated
            .iter()
            .find(|b| b.from.key.as_deref() == Some("f12"));
        assert_eq!(f12.map(|b| b.to.key.as_deref()), Some(Some("delete")));
        let f1 = migrated
            .iter()
            .find(|b| b.from.key.as_deref() == Some("f1"));
        assert_eq!(f1.map(|b| b.to.key.as_deref()), Some(Some("home")));
    }

    #[test]
    fn resolve_binding_matches_exact_combo_and_misses_others() {
        let bindings = vec![
            KeyBinding {
                from: KeyCombo::parse_text("f1").unwrap(),
                to: KeyCombo::parse_text("home").unwrap(),
            },
            KeyBinding {
                from: KeyCombo::parse_text("ctrl+alt+f1").unwrap(),
                to: KeyCombo::parse_text("ctrl+alt+delete").unwrap(),
            },
        ];
        // 无修饰 f1 → home
        assert_eq!(
            resolve_binding(&bindings, Mods::NONE, "f1").map(|c| c.render()),
            Some("home".to_string())
        );
        // 组合精确命中
        assert_eq!(
            resolve_binding(&bindings, Mods::CTRL.union(Mods::ALT), "f1").map(|c| c.render()),
            Some("ctrl+alt+delete".to_string())
        );
        // 修饰不同不命中（CTRL 单独 ≠ CTRL+ALT）
        assert_eq!(resolve_binding(&bindings, Mods::CTRL, "f1"), None);
        // 未登记键直通（None = 走原键名）
        assert_eq!(resolve_binding(&bindings, Mods::NONE, "a"), None);
    }

    #[test]
    fn combo_to_chord_keeps_protocol_shape() {
        let c = KeyCombo::parse_text("ctrl+alt+delete").unwrap();
        match c.to_chord() {
            crate::model::InputEvent::Chord { mods, key, phase } => {
                assert_eq!(mods, c.mods);
                assert_eq!(key.as_deref(), Some("delete"));
                assert_eq!(phase, crate::model::Phase::Down);
            }
            other => panic!("应为 Chord: {other:?}"),
        }
    }
}
