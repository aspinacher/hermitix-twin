//! 错误码机检的**真实文件**集成用例（R-12）。
//!
//! 纯函数的正反例在 `error_code_audit.rs` 的单测里；这里跑真实文档 + 真实 core
//! 登记表 + 真实鸿蒙 NAPI 头文件，保证「错误码口径统一」不是纸面约定。
//!
//! 失败信息必须说清**怎么修**：改文档（登记/勘误）、改 core 登记表，或改镜像源。

use crate::error_code_audit::{
    audit_error_codes, audit_feedback_codes, parse_define_codes, FfiCodeRow, MirrorCodeRow,
};

/// 工作区根（crate 目录的上两级：crates/<pkg> → crates → 根）。
fn workspace_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crate 目录应能上溯到工作区根")
        .to_path_buf()
}

/// 参与口径比对的文档（权威码表 + 两处重述 + 配对与加密两册 + 系统架构枚举）。
const DOC_RELS: [&str; 6] = [
    "docs/需求细化/功能点清单-卷一-公共约定与发现会话-分1-0. 公共约定（全篇引用）.md",
    "docs/协议安全/通信协议-分1-1. 设计原则.md",
    "docs/总体纲要/方案总览-分1-1. 文档目的与适用范围.md",
    "docs/协议安全/配对与加密.md",
    "docs/协议安全/配对与加密-信任与部署-2026-12-08.md",
    "docs/系统架构/模块与接口-分1-1. Workspace 与依赖关系.md",
];

/// 鸿蒙 NAPI 头文件（镜像源）。
const MIRROR_REL: &str = "platforms/harmony/napi/hermitix_ffi.h";

/// 读真实文件并跑机检：文档口径 ↔ core 登记表 ↔ 鸿蒙头文件。
#[test]
fn real_error_codes_stay_aligned_across_docs_and_napi() {
    let root = workspace_root();
    let mut docs: Vec<(String, String)> = Vec::new();
    for rel in DOC_RELS {
        let text = std::fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("读文档 {rel} 失败：{e}"));
        docs.push((rel.to_string(), text));
    }
    let doc_refs: Vec<(&str, &str)> = docs
        .iter()
        .map(|(label, text)| (label.as_str(), text.as_str()))
        .collect();

    // 实现登记：core 的唯一真相源（FFI 门面与鸿蒙头文件都从它取值）。
    let ffi_rows: Vec<FfiCodeRow> = hermitix_core::error_codes::ERROR_CODES
        .iter()
        .map(|entry| FfiCodeRow {
            name: entry.name.to_string(),
            code: entry.code,
            domain: entry.domain,
            alias_of: entry.alias_of.map(|a| a.to_string()),
        })
        .collect();
    assert!(
        !ffi_rows.is_empty(),
        "core 错误码登记表不应为空（空集 = 门禁失效）"
    );

    // 镜像源：鸿蒙 NAPI 头文件的 HERMITIX_CODE_* 宏。
    let mirror_text = std::fs::read_to_string(root.join(MIRROR_REL))
        .unwrap_or_else(|e| panic!("读镜像源 {MIRROR_REL} 失败：{e}"));
    let mirror_rows: Vec<MirrorCodeRow> = parse_define_codes(&mirror_text, "HERMITIX_CODE_");
    assert!(
        !mirror_rows.is_empty(),
        "鸿蒙头文件里应能解析出 HERMITIX_CODE_* 宏（解析失效 = 门禁失效）"
    );

    let problems = audit_error_codes(&doc_refs, &ffi_rows, &mirror_rows);
    assert!(
        problems.is_empty(),
        "错误码口径与文档/镜像不同步（{problems:?}）。\n         修法：① 文档登记的码值改了 → 同步 core 登记表；\n         ② core 登记表改了 → 同步三处文档（功能点清单 §0 / 通信协议 §6 / 方案总览 §4.2）；\n         ③ 新增/删除变体 → 同步鸿蒙 NAPI 头文件与 UDL。"
    );

    // 反馈通道（输入回执 / 主机指令回执）用的码也不许私造数字。
    let feedback_problems = audit_feedback_codes(
        hermitix_core::error_codes::FEEDBACK_CODES,
        hermitix_core::error_codes::AUTHORITY_CODES,
    );
    assert!(
        feedback_problems.is_empty(),
        "反馈通道错误码越界（{feedback_problems:?}）：只能用权威码或该域泛化槽 0xX00F。"
    );
}
