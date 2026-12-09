//! 错误码机检（R-12）：文档口径 ↔ 实现登记表 ↔ 镜像源三者必须一致。
//!
//! ## 为什么要有这个
//!
//! 重构前，三份设计文档与 FFI 门面共用同一个错误码命名空间却互相撞号
//! （同一个数字两种含义），而且**没有任何机器检查**能发现——只有人肉比对才发现。
//! 本模块把「错误码不许漂」变成守门用例：
//!
//! 1. **一个数字一个含义**：同一码在不同文档里不得对应不同名字；
//! 2. **同名同码**：同一名字在不同文档里不得对应不同码；
//! 3. **文档码必须在已登记域内**，且不得占用泛化槽（泛化槽是约定，不是权威码）；
//! 4. **实现登记**：码的高 4 位必须等于声明域；无别名指向就必须落该域泛化槽；
//!    有别名指向则权威码表里必须有同名同码的登记；
//! 5. **镜像一致**：镜像源（如鸿蒙 NAPI 头文件）必须与实现登记一一对应且码值相同。

use std::collections::{BTreeMap, BTreeSet};

/// 一条「名字 ↔ 码」登记（从文档解析出来的）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorCodeRow {
    /// 登记名（原样，保留大小写与下划线风格）。
    pub name: String,
    /// 稳定 u16 码。
    pub code: u16,
}

/// 实现侧的变体登记（core 登记表 / FFI 门面共用同一张表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfiCodeRow {
    /// 变体名。
    pub name: String,
    /// 稳定 u16 码。
    pub code: u16,
    /// 声明的域（高 4 位）。
    pub domain: u16,
    /// 若复用某个权威码，指向权威码名；None = 用该域泛化槽。
    pub alias_of: Option<String>,
}

/// 镜像登记（如鸿蒙 NAPI 头文件的 HERMITIX_CODE_* 宏）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorCodeRow {
    /// 镜像里的名字（去掉前缀后的变体名）。
    pub name: String,
    /// 镜像里的码值。
    pub code: u16,
}

/// 已知域（高 4 位）。
pub const ERROR_CODE_DOMAINS: [u16; 11] = [
    0x1000, 0x2000, 0x3000, 0x4000, 0x5000, 0x6000, 0x7000, 0x8000, 0x9000, 0xA000, 0xB000,
];

/// 泛化槽偏移（各域 0xX00F）。
pub const ERROR_CODE_GENERIC_SLOT: u16 = 0x000F;

/// 名字归一：去下划线 + 转大写（PIN_MISMATCH 与 PinMismatch 视为同名）。
pub fn normalize_code_name(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '_')
        .flat_map(|c| c.to_uppercase())
        .collect()
}

/// 取码所属域（高 4 位）。
pub fn code_domain(code: u16) -> u16 {
    code & 0xF000
}

/// 是否为「某域的泛化槽」形态。
pub fn is_generic_slot(code: u16) -> bool {
    code & ERROR_CODE_GENERIC_SLOT == ERROR_CODE_GENERIC_SLOT
}

/// 判断一个串是不是合法的 4 位十六进制码字面量。
fn parse_hex4(text: &str) -> Option<u16> {
    let body = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))?;
    if body.len() != 4 || !body.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(body, 16).ok()
}

/// 判断一个串是不是「登记名」形态（字母开头，含字母/数字/下划线）。
fn is_code_name(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 从码字面量往前回溯找登记名（支持 Name = 0xXXXX、反引号包名 0xXXXX、Name（0xXXXX））。
fn name_before_code(chars: &[char], code_start: usize) -> Option<String> {
    let mut i = code_start;
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    for _ in 0..3 {
        if i == 0 {
            return None;
        }
        match chars[i - 1] {
            '=' | '(' | '（' => {
                i -= 1;
                while i > 0 && chars[i - 1].is_whitespace() {
                    i -= 1;
                }
            }
            '`' => {
                i -= 1;
                break;
            }
            _ => break,
        }
    }
    let mut name: Vec<char> = Vec::new();
    while i > 0 {
        let c = chars[i - 1];
        if c.is_ascii_alphanumeric() || c == '_' {
            name.push(c);
            i -= 1;
        } else {
            break;
        }
    }
    if name.is_empty() || !name[name.len() - 1].is_ascii_alphabetic() {
        return None;
    }
    name.reverse();
    Some(name.into_iter().collect())
}

/// 解析文档里的错误码登记，返回「名字 ↔ 码」列表。
///
/// 支持三种形态：枚举式（Name = 0xXXXX）、行内式（反引号包名 + 码、Name（码））、
/// 表格式（| 0x1001 | PEER_NOT_FOUND |）。
pub fn parse_doc_code_pairs(doc: &str) -> Vec<ErrorCodeRow> {
    let chars: Vec<char> = doc.chars().collect();
    let mut rows: Vec<ErrorCodeRow> = Vec::new();
    let mut i = 0usize;
    while i + 1 < chars.len() {
        if chars[i] == '0' && (chars[i + 1] == 'x' || chars[i + 1] == 'X') {
            let body_start = i + 2;
            let mut digits = String::new();
            let mut j = body_start;
            while j < chars.len() && chars[j].is_ascii_hexdigit() && digits.len() < 4 {
                digits.push(chars[j]);
                j += 1;
            }
            let tail_ok = chars
                .get(j)
                .map(|c| !c.is_ascii_hexdigit() && *c != '_')
                .unwrap_or(true);
            if digits.len() == 4 && tail_ok {
                if let Ok(code) = u16::from_str_radix(&digits, 16) {
                    if let Some(name) = name_before_code(&chars, i) {
                        rows.push(ErrorCodeRow { name, code });
                    }
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
    for line in doc.lines() {
        let cells: Vec<&str> = line.split('|').map(|c| c.trim()).collect();
        for (idx, cell) in cells.iter().enumerate() {
            let Some(code) = parse_hex4(cell) else {
                continue;
            };
            let Some(next) = cells.get(idx + 1) else {
                continue;
            };
            if is_code_name(next) {
                rows.push(ErrorCodeRow {
                    name: (*next).to_string(),
                    code,
                });
            }
        }
    }
    rows
}

/// 解析 C 头文件里的 #define PREFIX_NAME 0xXXXX，返回镜像登记。
pub fn parse_define_codes(text: &str, prefix: &str) -> Vec<MirrorCodeRow> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("#define ") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let (Some(name), Some(value)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Some(suffix) = name.strip_prefix(prefix) else {
            continue;
        };
        let Some(code) = parse_hex4(value) else {
            continue;
        };
        rows.push(MirrorCodeRow {
            name: suffix.to_string(),
            code,
        });
    }
    rows
}

/// 反馈通道错误码机检（R-18）。
///
/// 反馈通道（输入回执 / 主机指令回执）携带的码**不得私造数字**：
/// 每个码必须是**权威码**，或**已知域的泛化槽** `0xX00F`。
pub fn audit_feedback_codes(feedback: &[(&str, u16)], authority: &[(&str, u16)]) -> Vec<String> {
    let mut problems = Vec::new();
    let authority_codes: std::collections::BTreeSet<u16> =
        authority.iter().map(|(_, code)| *code).collect();
    for (name, code) in feedback {
        if authority_codes.contains(code) {
            continue;
        }
        let domain = code_domain(*code);
        if is_generic_slot(*code) && ERROR_CODE_DOMAINS.contains(&domain) {
            continue;
        }
        problems.push(format!(
            "反馈码 {name}={code:#06X} 既不是权威码，也不是已知域的泛化槽（反馈通道不得私造数字）"
        ));
    }
    problems
}
/// 错误码机检：文档口径 ↔ 实现登记表 ↔ 镜像源三者必须一致。
pub fn audit_error_codes(
    docs: &[(&str, &str)],
    ffi_rows: &[FfiCodeRow],
    mirror_rows: &[MirrorCodeRow],
) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();

    // 文档侧：撞号 / 同名不同码 / 越域 / 占泛化槽
    let mut code_to_names: BTreeMap<u16, BTreeSet<String>> = BTreeMap::new();
    let mut name_to_codes: BTreeMap<String, BTreeSet<u16>> = BTreeMap::new();
    let mut code_to_docs: BTreeMap<u16, BTreeSet<String>> = BTreeMap::new();
    for (label, text) in docs {
        for row in parse_doc_code_pairs(text) {
            let norm = normalize_code_name(&row.name);
            code_to_names
                .entry(row.code)
                .or_default()
                .insert(norm.clone());
            name_to_codes.entry(norm).or_default().insert(row.code);
            code_to_docs
                .entry(row.code)
                .or_default()
                .insert((*label).to_string());
            if row.code != 0x0000 && !ERROR_CODE_DOMAINS.contains(&code_domain(row.code)) {
                problems.push(format!(
                    "{label}: 码 {:#06X}（{}）不在任何已登记域内",
                    row.code, row.name
                ));
            }
            if row.code != 0x0000 && is_generic_slot(row.code) {
                problems.push(format!(
                    "{label}: {} 占了泛化槽 {:#06X}（泛化槽是约定，不是权威码）",
                    row.name, row.code
                ));
            }
        }
    }
    for (code, names) in &code_to_names {
        if names.len() > 1 {
            let docs_hit: Vec<&str> = code_to_docs
                .get(code)
                .map(|s| s.iter().map(|x| x.as_str()).collect())
                .unwrap_or_default();
            problems.push(format!(
                "码 {code:#06X} 有多个含义：{}（出现在 {}）",
                names.iter().cloned().collect::<Vec<_>>().join(" / "),
                docs_hit.join("、")
            ));
        }
    }
    for (name, codes) in &name_to_codes {
        if codes.len() > 1 {
            problems.push(format!(
                "同名不同码：{} 在文档里对应了 {}",
                name,
                codes
                    .iter()
                    .map(|c| format!("{c:#06X}"))
                    .collect::<Vec<_>>()
                    .join(" / ")
            ));
        }
    }

    // 实现登记
    let authority: BTreeMap<String, u16> = name_to_codes
        .iter()
        .filter_map(|(name, codes)| {
            if codes.len() == 1 {
                codes.iter().next().map(|code| (name.clone(), *code))
            } else {
                None
            }
        })
        .collect();
    for row in ffi_rows {
        if code_domain(row.code) != row.domain {
            problems.push(format!(
                "实现登记 {}：码 {:#06X} 与声明域 {:#06X} 不符",
                row.name, row.code, row.domain
            ));
        }
        match &row.alias_of {
            Some(alias) => {
                let alias_norm = normalize_code_name(alias);
                match authority.get(&alias_norm) {
                    Some(expected) if *expected == row.code => {}
                    Some(expected) => problems.push(format!(
                        "实现登记 {} 复用 {}，但权威码是 {:#06X}，实现用了 {:#06X}",
                        row.name, alias, expected, row.code
                    )),
                    None => problems.push(format!(
                        "实现登记 {} 指向的权威码 {} 在文档里不存在",
                        row.name, alias
                    )),
                }
            }
            None => {
                let generic = row.domain | ERROR_CODE_GENERIC_SLOT;
                if row.code != generic {
                    problems.push(format!(
                        "实现登记 {} 既无别名指向，就必须是该域泛化槽 {:#06X}，实际是 {:#06X}",
                        row.name, generic, row.code
                    ));
                }
            }
        }
        let norm = normalize_code_name(&row.name);
        if let Some(expected) = authority.get(&norm) {
            if *expected != row.code {
                problems.push(format!(
                    "实现登记 {} 的码 {:#06X} 与文档同名登记 {:#06X} 不一致",
                    row.name, row.code, expected
                ));
            }
        }
    }

    // 镜像一致
    for mirror in mirror_rows {
        let norm = normalize_code_name(&mirror.name);
        match ffi_rows
            .iter()
            .find(|row| normalize_code_name(&row.name) == norm)
        {
            Some(row) => {
                if row.code != mirror.code {
                    problems.push(format!(
                        "镜像 {} 的码 {:#06X} 与实现登记 {} 的 {:#06X} 不一致",
                        mirror.name, mirror.code, row.name, row.code
                    ));
                }
            }
            None => problems.push(format!(
                "镜像 {} 在实现登记表里没有对应变体（码 {:#06X}）",
                mirror.name, mirror.code
            )),
        }
    }
    for row in ffi_rows {
        let norm = normalize_code_name(&row.name);
        if !mirror_rows
            .iter()
            .any(|m| normalize_code_name(&m.name) == norm)
        {
            problems.push(format!("实现登记 {} 在镜像源里没有对应条目", row.name));
        }
    }

    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 构造一份「文档 + 实现登记 + 镜像」的对齐样例。
    fn aligned() -> (
        Vec<(&'static str, String)>,
        Vec<FfiCodeRow>,
        Vec<MirrorCodeRow>,
    ) {
        let docs = vec![(
            "权威表",
            "| 0x1003 | PIN_MISMATCH |\n| 0x9002 | DEVICE_REVOKED |\n".to_string(),
        )];
        let ffi = vec![
            FfiCodeRow {
                name: "PinMismatch".into(),
                code: 0x1003,
                domain: 0x1000,
                alias_of: Some("PIN_MISMATCH".into()),
            },
            FfiCodeRow {
                name: "Protocol".into(),
                code: 0x200F,
                domain: 0x2000,
                alias_of: None,
            },
        ];
        let mirrors = vec![
            MirrorCodeRow {
                name: "PIN_MISMATCH".into(),
                code: 0x1003,
            },
            MirrorCodeRow {
                name: "PROTOCOL".into(),
                code: 0x200F,
            },
        ];
        (docs, ffi, mirrors)
    }

    /// 正例：反馈通道的码来自权威表/泛化槽 → 不该报错。
    #[test]
    fn feedback_codes_accept_authority_and_generic_slot() {
        let problems = audit_feedback_codes(
            &[("PERMISSION_DENIED", 0xA002), ("SYS_GENERIC", 0xA00F)],
            &[("PERMISSION_DENIED", 0xA002)],
        );
        assert!(problems.is_empty(), "权威码与泛化槽都该放行：{problems:?}");
    }

    /// 反例：反馈通道私造数字（既非权威码也非泛化槽）→ 必须报错。
    #[test]
    fn feedback_codes_reject_private_numbers() {
        let problems =
            audit_feedback_codes(&[("MYSTERY", 0x1234)], &[("PERMISSION_DENIED", 0xA002)]);
        assert!(
            problems.iter().any(|p| p.contains("私造数字")),
            "私造数字必须被报出来：{problems:?}"
        );
    }
    /// 正例：对齐的登记表不该报错。
    #[test]
    fn audit_error_codes_accepts_aligned_registries() {
        let (docs, ffi, mirrors) = aligned();
        let doc_refs: Vec<(&str, &str)> = docs
            .iter()
            .map(|(label, text)| (*label, text.as_str()))
            .collect();
        let problems = audit_error_codes(&doc_refs, &ffi, &mirrors);
        assert!(problems.is_empty(), "对齐的登记表不该报错：{problems:?}");
    }

    /// 反例：同一码在两份文档里含义不同（重构前的 0x2002 撞号）→ 必须报错。
    #[test]
    fn audit_error_codes_detects_one_number_two_meanings() {
        let docs = vec![
            ("协议文档", "| 0x2002 | SESSION_EXPIRED |\n"),
            ("需求文档", "| 0x2002 | GENERIC_PROTOCOL |\n"),
        ];
        let problems = audit_error_codes(&docs, &[], &[]);
        assert!(
            problems.iter().any(|p| p.contains("多个含义")),
            "撞号必须被报出来：{problems:?}"
        );
    }

    /// 反例：同名不同码（PinMismatch 一处 0x1003 一处 0x2003）→ 必须报错。
    #[test]
    fn audit_error_codes_detects_same_name_different_code() {
        let docs = vec![
            (
                "协议文档",
                "PairTimeout = 0x1002, PinMismatch = 0x1003, // DIS\n",
            ),
            ("需求文档", "| 0x2003 | PIN_MISMATCH |\n"),
        ];
        let problems = audit_error_codes(&docs, &[], &[]);
        assert!(
            problems.iter().any(|p| p.contains("同名不同码")),
            "同名不同码必须被报出来：{problems:?}"
        );
    }

    /// 反例：实现登记私造数字（既不是权威码也不是泛化槽）→ 必须报错。
    #[test]
    fn audit_error_codes_detects_private_number_in_implementation() {
        let (docs, _, _) = aligned();
        let doc_refs: Vec<(&str, &str)> = docs
            .iter()
            .map(|(label, text)| (*label, text.as_str()))
            .collect();
        let ffi = vec![FfiCodeRow {
            name: "Protocol".into(),
            code: 0x1234,
            domain: 0x2000,
            alias_of: None,
        }];
        let problems = audit_error_codes(&doc_refs, &ffi, &[]);
        assert!(
            problems.iter().any(|p| p.contains("泛化槽")),
            "私造数字必须被报出来：{problems:?}"
        );
    }

    /// 反例：码的域与声明域不符（DIS 域的码挂在 SES 变体上）→ 必须报错。
    #[test]
    fn audit_error_codes_detects_cross_domain_code() {
        let (docs, _, _) = aligned();
        let doc_refs: Vec<(&str, &str)> = docs
            .iter()
            .map(|(label, text)| (*label, text.as_str()))
            .collect();
        let ffi = vec![FfiCodeRow {
            name: "PinMismatch".into(),
            code: 0x2003,
            domain: 0x1000,
            alias_of: Some("PIN_MISMATCH".into()),
        }];
        let problems = audit_error_codes(&doc_refs, &ffi, &[]);
        assert!(
            problems.iter().any(|p| p.contains("声明域")),
            "跨域必须被报出来：{problems:?}"
        );
    }

    /// 反例：镜像源（鸿蒙头文件）与实现登记漂了 → 必须报错。
    #[test]
    fn audit_error_codes_detects_mirror_drift() {
        let (docs, _, _) = aligned();
        let doc_refs: Vec<(&str, &str)> = docs
            .iter()
            .map(|(label, text)| (*label, text.as_str()))
            .collect();
        let ffi = vec![FfiCodeRow {
            name: "PinMismatch".into(),
            code: 0x1003,
            domain: 0x1000,
            alias_of: Some("PIN_MISMATCH".into()),
        }];
        let mirrors = vec![MirrorCodeRow {
            name: "PIN_MISMATCH".into(),
            code: 0x2003,
        }];
        let problems = audit_error_codes(&doc_refs, &ffi, &mirrors);
        assert!(
            problems.iter().any(|p| p.contains("镜像")),
            "镜像漂移必须被报出来：{problems:?}"
        );
    }

    /// 反例：文档码落在未登记域（重构前的 0x0002 InvalidArgument）→ 必须报错。
    #[test]
    fn audit_error_codes_detects_code_outside_known_domains() {
        let docs = vec![("旧门面", "const CODE_INVALID_ARGUMENT: u16 = 0x0002;\n")];
        let problems = audit_error_codes(&docs, &[], &[]);
        assert!(
            problems.iter().any(|p| p.contains("不在任何已登记域内")),
            "越域码必须被报出来：{problems:?}"
        );
    }
}
