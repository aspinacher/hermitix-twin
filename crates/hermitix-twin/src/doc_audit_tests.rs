//! 台账机检的**真实文件**集成用例（R-10）。
//!
//! 纯函数的正反例在 `doc_audit.rs` 的单测里；这里跑真实台账与真实规格文档，
//! 保证「台账与规格同步」不是纸面约定。
//!
//! 失败信息必须说清**怎么修**：改台账（补对账/改证据），或改规格（加勘误说明）。

use crate::doc_audit::{audit_ledger, audit_version_chain, AuditProblems};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// 工作区根（crate 目录的上两级：`crates/<pkg>` → `crates` → 根）。
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crate 目录应能上溯到工作区根")
        .to_path_buf()
}

/// 台账路径（相对工作区根）。
const LEDGER_REL: &str = "docs/方案文档/协议目标态对账-2026-12-08.md";
/// 被对账的规格：前半册（§1–§8）+ 后半册（§9–§15）。
const SPEC_RELS: [&str; 2] = [
    "docs/协议安全/配对与加密.md",
    "docs/协议安全/配对与加密-信任与部署-2026-12-08.md",
];

/// 递归收集 `crates/` 下的所有 `.rs` 文本（拼成一个大字符串供标识符检索）。
fn sources_blob(root: &Path) -> String {
    let mut blob = String::new();
    let mut stack = vec![root.join("crates")];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().map(|e| e == "rs").unwrap_or(false) {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    blob.push_str(&text);
                    blob.push('\n');
                }
            }
        }
    }
    blob
}

/// 收集 `crates/` 与 `docs/` 下真实存在的相对路径集合。
fn existing_paths(root: &Path) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for top in ["crates", "docs"] {
        let mut stack = vec![root.join(top)];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(rel) = path.strip_prefix(root) {
                    set.insert(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    set
}

/// 从规格文档里解析出节号（形如 `## 8. 重放防护`）。
fn spec_sections(root: &Path) -> Vec<u32> {
    let mut sections = Vec::new();
    for rel in SPEC_RELS {
        let text = std::fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("读规格 {rel} 失败：{e}"));
        for line in text.lines() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("## ") {
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(n) = digits.parse::<u32>() {
                    if !sections.contains(&n) {
                        sections.push(n);
                    }
                }
            }
        }
    }
    sections.sort_unstable();
    sections
}

/// 机检：`UI验收清单` 的版本记录段必须**连续** ✓（2026-12-11 连踩两次
/// 「补了新的、漏了中间的」✓ → 用机器拦住 ✓）。
///
/// 口径 ✓：相邻两版若同主次版本 ✓ 则修订号必须 +1 ✓；跨主次/次版本的跳变
/// 是**发版决策** ✓ 不算漏段 ✓。
#[test]
fn ui_acceptance_version_segments_are_continuous() {
    let root = workspace_root();
    let rel = "docs/研发实施/UI验收清单.md";
    let text =
        std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("读 {rel} 失败：{e}"));
    // 抽出所有 `## *制品记录…` 段标题行 ✓（历史段也抽 ✓ —— 漏的正是历史段 ✗）。
    let segments: Vec<String> = text
        .lines()
        .filter(|l| l.trim_start().starts_with("## ") && l.contains("制品记录"))
        .map(|l| l.to_string())
        .collect();
    assert!(
        segments.len() >= 3,
        "至少应有 3 个版本记录段（v0.16.0 / v0.16.1 / v0.16.2 ✓）→ 实得 {}",
        segments.len()
    );
    let problems = audit_version_chain(&segments);
    assert!(
        problems.is_empty(),
        "版本记录段断格（{problems:?}）。\n         修法：① 发了新版却漏补中间版本段 → 补上（含制品 sha/ProductCode/Release id ✓）；\n         ② 段标题里没有版本号 → 按 `（vX.Y.Z，日期）` 格式补 ✓。"
    );
}

/// 正例：版本链连续 ✓ → 不报 ✓。
#[test]
fn version_chain_accepts_consecutive_segments() {
    let segs: Vec<String> = [
        "## 历史制品记录（v0.16.0，2026-12-10）",
        "## 历史制品记录（v0.16.1，2026-12-11）",
        "## 本轮制品记录（v0.16.2，2026-12-11）",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert!(audit_version_chain(&segs).is_empty());
}

/// 反例：**中间漏段**必须报 ✓（2026-12-11 实踩 ✓）。
#[test]
fn version_chain_rejects_gap_in_the_middle() {
    let segs: Vec<String> = [
        "## 历史制品记录（v0.16.0，2026-12-10）",
        "## 本轮制品记录（v0.16.2，2026-12-11）",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let problems = audit_version_chain(&segs);
    assert!(
        problems.iter().any(|p| p.contains("断格")),
        "漏 v0.16.1 必须报断格 ✓：{problems:?}"
    );
}

/// 反例：跨**主次版本**的跳变不算漏段 ✓（那是发版决策 ✓）→ 不得误报 ✓。
#[test]
fn version_chain_allows_major_minor_jumps() {
    let segs: Vec<String> = [
        "## 历史制品记录（v0.16.2，2026-12-11）",
        "## 本轮制品记录（v1.0.0，2026-12-12）",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert!(audit_version_chain(&segs).is_empty());
}
/// 校验真实台账：覆盖全部规格节、证据路径存在、证据标识符存在、状态词合法。
///
/// 这是「台账不许撒谎」的守门用例——台账与规格不同步时**测试变红**。
#[test]
fn real_protocol_ledger_is_in_sync_with_spec() {
    let root = workspace_root();
    let ledger_rel = LEDGER_REL;
    let ledger = std::fs::read_to_string(root.join(ledger_rel))
        .unwrap_or_else(|e| panic!("读台账 {ledger_rel} 失败：{e}"));

    let sections = spec_sections(&root);
    assert!(
        !sections.is_empty(),
        "规格里应能解析出节号（§1–§15）；解析失败说明规格格式变了"
    );

    let blob = sources_blob(&root);
    let known: BTreeSet<String> = blob
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    let paths = existing_paths(&root);

    let problems: AuditProblems = audit_ledger(&ledger, &sections, &known, &paths);
    assert!(
        problems.is_empty(),
        "协议目标态对账台账与规格/实现不同步（{problems:?}）。\n         修法：① 规格新增/删除条款 → 同步台账（补对账行或标勘误）；\n         ② 台账引用的测试被改名 → 更新台账里的证据名；\n         ③ 台账引用的路径已移动 → 更新路径。"
    );
}
