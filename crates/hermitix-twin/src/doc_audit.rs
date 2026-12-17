//! ## 为什么要有这个
//!
//! 的每条条款一个状态 + 证据。台账本身也会腐化：
//!
//! - 规格加了新一节 → 台账漏了对账 → **未兑现的承诺继续挂着没人知道**；
//! - 引用的测试被改名/删除 → 台账仍在声称「有证据」 → **撒谎**。
//!
//! 所以台账必须能被机器检查。本模块提供纯函数 `audit_ledger`（输入：台账文本、
//! 规格节号集合、源码标识符集合），以及跑真实文件的集成用例。
//!
//! 三项检查：
//!
//! 1. **覆盖**：规格的每一节都必须在台账里出现（漏一节 → 报错）；
//! 2. **证据文件存在**：台账里反引号引用的路径必须真实存在；
//! 3. **证据标识符存在**：台账里反引号引用的标识符必须能在源码树里找到。

use std::collections::BTreeSet;

/// 台账允许的状态词（与台账文档 §零 的口径表一致）。
pub const LEDGER_VERDICTS: [&str; 5] =
    ["已实现", "部分实现", "已被取代", "目标态未立项", "需用户定"];

/// 机检结果：问题清单（空 = 通过）。
pub type AuditProblems = Vec<String>;

/// 从台账文本里抽出反引号包裹的**路径**（含 `/` 且以已知前缀开头）。
fn cited_paths(ledger: &str) -> Vec<String> {
    ledger
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|s| s.contains('/') && (s.starts_with("crates/") || s.starts_with("docs/")))
        .map(|s| s.to_string())
        .collect()
}

/// 从台账文本里抽出反引号包裹的**标识符**（测试名/函数名/常量名）。
///
/// 口径：含下划线、且不含 `/`、空格、连字符（路径与句子排除）。
fn cited_identifiers(ledger: &str) -> Vec<String> {
    ledger
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|s| !s.contains('/') && !s.contains(' ') && s.contains('_') && !s.contains('-'))
        .map(|s| s.to_string())
        .collect()
}

fn identifier_appears_in_negation(evidence: &str, id: &str) -> bool {
    let tick = char::from(96);
    let needle = format!("{tick}{id}{tick}");
    if !evidence.contains(&needle) {
        return false;
    }
    const NEGATIONS: [&str; 6] = ["无", "没有", "未", "不", "缺", "尚无"];
    NEGATIONS.iter().any(|n| evidence.contains(n))
}

pub fn audit_version_chain(segments: &[String]) -> AuditProblems {
    let mut problems = AuditProblems::new();
    let mut versions: Vec<(u32, u32, u32)> = Vec::new();
    for seg in segments {
        let bytes: Vec<char> = seg.chars().collect();
        let mut found = None;
        let mut k = 0usize;
        while k + 1 < bytes.len() {
            if bytes[k] == 'v' || bytes[k] == 'V' {
                let mut num = String::new();
                let mut j = k + 1;
                while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == '.') {
                    num.push(bytes[j]);
                    j += 1;
                }
                if let Some(v) = parse_version_triplet(&num) {
                    found = Some(v);
                    break;
                }
            }
            k += 1;
        }
        if let Some(v) = found {
            if !versions.contains(&v) {
                versions.push(v);
            }
        } else {
            problems.push(format!("版本记录段标题里没有可解析的版本号：{seg}"));
        }
    }
    versions.sort_unstable();
    for pair in versions.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if a.0 == b.0 && a.1 == b.1 && b.2 != a.2 + 1 {
            problems.push(format!(
                "版本记录段断格：v{}.{}.{} 与 v{}.{}.{} 之间漏了修订号 
   （共同形态 = 补了新的、漏了中间的 ✓；请补中间版本的制品记录段 ✓）",
                a.0, a.1, a.2, b.0, b.1, b.2
            ));
        }
    }
    problems
}

pub fn bare_lock_unwrap_lines(src: &str) -> Vec<usize> {
    src.lines()
        .enumerate()
        .filter(|(_, l)| l.contains(".lock().unwrap()"))
        .map(|(i, _)| i + 1)
        .collect()
}

///
///（guard / never / must / consistent / continuous / atomic / poison / panic / tolerant /
pub fn guard_shaped_tests(src: &str) -> Vec<String> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i == 0 || lines[i - 1].trim() != "#[test]" {
            continue;
        }
        let Some(rest) = line.trim().strip_prefix("fn ") else {
            continue;
        };
        let Some(name) = rest.split(|c: char| c == '(' || c.is_whitespace()).next() else {
            continue;
        };
        const SHAPE: [&str; 14] = [
            "guard",
            "never",
            "must",
            "consistent",
            "continuous",
            "atomic",
            "poison",
            "panic",
            "tolerant",
            "rejected",
            "separates",
            "blocks",
            "sweep",
            "helpers",
        ];
        const EXTRA: [&str; 4] = [
            "release_manifest_matches_cargo_version",
            "real_protocol_ledger_is_in_sync_with_spec",
            "secret_word_list_actually_matches_secret_like_keys",
            "twin_production_code_has_no_bare_lock_unwrap",
        ];
        if SHAPE.iter().any(|s| name.contains(s)) || EXTRA.contains(&name) {
            out.push(name.to_string());
        }
    }
    out
}
pub fn stray_script_files(root: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name == ".git" {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if p
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ["sh", "ps1", "py", "bat", "cmd"].contains(&ext))
            {
                let rel = p
                    .strip_prefix(root)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .replace("\\", "/");
                let ok = rel.starts_with("scripts/")
                    || rel.starts_with(".driver/")
                    || rel.starts_with("target/updater-test/")
                    || rel.starts_with("dist/")
                    // 2026-12-17：.localdata/ = gitignore 的调试/工具链区（规则认可落点；
                    // Android SDK/NDK/gradle dist 及其自带 .py/.sh 落此——审计跳过；
                    // 调试脚本「用完即删」维持为操作纪律：任务书+验收双重把关）。
                    || rel.starts_with(".localdata/")
                    // gradle wrapper 官方入库件（gradle 约定：gradlew/gradlew.bat 必须在工程根）。
                    || rel == "platforms/android/gradlew.bat";
                if !ok {
                    out.push(rel);
                }
            }
        }
    }
    out
}

pub fn poison_tolerant_lock_count(src: &str) -> usize {
    src.lines()
        .filter(|l| l.contains(".lock().unwrap_or_else(|e| e.into_inner())"))
        .count()
}
fn parse_version_triplet(s: &str) -> Option<(u32, u32, u32)> {
    let mut it = s.split('.');
    let a = it.next()?.parse::<u32>().ok()?;
    let b = it.next()?.parse::<u32>().ok()?;
    let c = it.next()?.parse::<u32>().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((a, b, c))
}

/// 对台账做机检。
///
/// - `ledger`：台账全文；
/// - `spec_sections`：规格文档里出现的节号（1、2、…）；
/// - `known_identifiers`：源码树里出现过的标识符集合；
/// - `existing_paths`：源码/文档树里真实存在的相对路径集合。
pub fn audit_ledger(
    ledger: &str,
    spec_sections: &[u32],
    known_identifiers: &BTreeSet<String>,
    existing_paths: &BTreeSet<String>,
) -> AuditProblems {
    let mut problems = AuditProblems::new();

    // ① 覆盖：规格每一节都必须在台账里出现（§N 形式）。
    for sec in spec_sections {
        if !ledger.contains(&format!("§{sec}")) {
            problems.push(format!(
                "规格 §{sec} 未在台账中对账（漏对账 = 承诺继续挂着）"
            ));
        }
    }

    // ② 对账表逐行检查：状态词合法；**声称已有实现的行**，其引用的路径与标识符必须真实存在。
    //
    // 为什么按行检查而不是全文检查：目标态行（目标态未立项 / 已被取代）**本来就要引用
    // 尚不存在的标识符**（如 §4 的 `pair_id`）——那是「缺口」的证据，不是撒谎。
    // 只有「已实现 / 部分实现」行才拿得出**现存**证据。
    for row in ledger.lines().filter(|l| l.trim_start().starts_with('|')) {
        // 表格行首尾各有一个空单元（`|` 分隔），先剥掉再按「节 | 条款 | 状态 | 证据」定位。
        let mut cells: Vec<&str> = row.split('|').map(|c| c.trim()).collect();
        while cells.first().map(|c| c.is_empty()).unwrap_or(false) {
            cells.remove(0);
        }
        while cells.last().map(|c| c.is_empty()).unwrap_or(false) {
            cells.pop();
        }
        // 表格行至少要有「节 | 条款 | 状态 | 证据」四列（跳过表头/分隔行）。
        if cells.len() < 4 || cells[0].starts_with("---") || cells[1] == "条款（摘要）" {
            continue;
        }
        if !cells[0].starts_with('§') {
            continue;
        }
        let section = cells[0];
        let verdict = cells[2];
        if !LEDGER_VERDICTS.iter().any(|v| verdict.contains(v)) {
            problems.push(format!("{section} 行的状态词不在口径表内：{verdict}"));
            continue;
        }
        // 只有「声称已有实现」的行才要求证据真实存在。
        let claims_implemented = verdict.contains("已实现") || verdict.contains("部分实现");
        if !claims_implemented {
            let claims_missing = verdict.contains("目标态未立项") || verdict.contains("需用户定");
            if claims_missing {
                let evidence = &row[row.find(verdict).map(|i| i + verdict.len()).unwrap_or(0)..];
                for id in cited_identifiers(evidence) {
                    if !known_identifiers.contains(&id) {
                        continue;
                    }
                    if identifier_appears_in_negation(evidence, &id) {
                        continue;
                    }
                    problems.push(format!(
                        "{section} 行声称「{verdict}」，但证据里的标识符 `{id}` **已存在于源码树** —— \n  该能力其实已落地 ✓ → 台账在反向撒谎 ✓（请改为已实现 ✓ / 部分实现 ✓ 并补真实证据 ✓）"
                    ));
                }
            }
            continue;
        }
        let evidence = &row[row.find(verdict).map(|i| i + verdict.len()).unwrap_or(0)..];
        for p in cited_paths(evidence) {
            if !existing_paths.contains(&p) {
                problems.push(format!("{section} 行引用的路径不存在：{p}"));
            }
        }
        for id in cited_identifiers(evidence) {
            if !known_identifiers.contains(&id) {
                problems.push(format!("{section} 行引用的标识符在源码树里找不到：{id}"));
            }
        }
    }

    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_shape_scan_finds_guarded_tests() {
        let src = "#[test]\nfn be_helpers_never_panic_on_short_input() {}\n";
        assert_eq!(
            guard_shaped_tests(src),
            vec!["be_helpers_never_panic_on_short_input"]
        );
        assert!(guard_shaped_tests("#[test]\nfn plain_roundtrip() {}\n").is_empty());
        assert!(guard_shaped_tests("fn never_called() {}\n").is_empty());
        assert!(guard_shaped_tests("#[cfg(windows)]\nfn never_on_linux() {}\n").is_empty());
    }

    #[test]
    fn bare_lock_scan_reports_line_numbers() {
        let src = [
            "    let a = x.lock().unwrap_or_else(|e| e.into_inner());",
            "    let b = y.lock().unwrap();",
            "    let _ = 1;",
        ]
        .join("\n");
        assert_eq!(super::bare_lock_unwrap_lines(&src), vec![2]);
        assert_eq!(super::poison_tolerant_lock_count(&src), 1);
    }

    #[test]
    fn bare_lock_scan_empty_when_all_tolerant() {
        let src = "    let a = x.lock().unwrap_or_else(|e| e.into_inner());\n";
        assert!(super::bare_lock_unwrap_lines(src).is_empty());
    }

    #[test]
    fn twin_production_code_has_no_bare_lock_unwrap() {
        const SOURCES: [(&str, &str); 3] = [
            ("runtime.rs", include_str!("runtime.rs")),
            (
                "runtime/client_start.rs",
                include_str!("runtime/client_start.rs"),
            ),
            ("runtime/rotation.rs", include_str!("runtime/rotation.rs")),
        ];
        let mut bare: Vec<String> = Vec::new();
        let mut tolerant = 0usize;
        for (name, src) in SOURCES {
            let prod = match src.find("mod tests") {
                Some(i) => &src[..i],
                None => src,
            };
            for l in super::bare_lock_unwrap_lines(prod) {
                bare.push(format!("{name}:{l}"));
            }
            tolerant += super::poison_tolerant_lock_count(prod);
        }
        assert!(
            bare.is_empty(),
            "仍有裸 `.lock().unwrap()`（panic 后会级联 ✗）：{bare:?} —— 改成 `.lock().unwrap_or_else(|e| e.into_inner())`"
        );
        assert!(
            tolerant >= 10,
            "容错取锁点应 ≥ 10 ✓（三文件 2026-12-12 基线 30+ ✓）实测 {tolerant}"
        );
    }

    fn ids(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn paths(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn audit_ledger_detects_reverse_claim_lie() {
        let ledger = "| 节 | 条款 | 状态 | 证据 |\n|---|---|---|---|\n| §10 | 密钥轮换 | **目标态未立项** | 已落地 `handle_rekey_request`（`crates/hermitix-transport/src/secure/rotation.rs`） |\n";
        let problems = audit_ledger(ledger, &[10], &ids(&["handle_rekey_request"]), &paths(&[]));
        assert!(
            problems.iter().any(|p| p.contains("反向撒谎")),
            "声称未实现但标识符已存在 → 必须报错：{problems:?}"
        );
    }

    #[test]
    fn audit_ledger_accepts_genuine_gap_identifier() {
        let ledger = "| 节 | 条款 | 状态 | 证据 |\n|---|---|---|---|\n| §4 | 二维码配对 | **目标态未立项** | 缺 `pairing_qr_session` 实现 |\n";
        let problems = audit_ledger(ledger, &[4], &ids(&["handle_rekey_request"]), &paths(&[]));
        assert!(
            !problems.iter().any(|p| p.contains("反向撒谎")),
            "真缺口的标识符不在源码树 → 不得误报：{problems:?}"
        );
    }

    #[test]
    fn audit_ledger_accepts_a_truthful_ledger() {
        let ledger = "| 节 | 条款 | 状态 | 证据 |\n|---|---|---|---|\n| §1 | 抗重放 | **已实现** | `nack_stream_still_rejects_replay`（`crates/hermitix-transport/src/secure.rs`） |\n";
        let problems = audit_ledger(
            ledger,
            &[1],
            &ids(&["nack_stream_still_rejects_replay"]),
            &paths(&["crates/hermitix-transport/src/secure.rs"]),
        );
        assert!(problems.is_empty(), "真实台账不该报错：{problems:?}");
    }

    #[test]
    fn audit_ledger_detects_missing_section_coverage() {
        let ledger = "| §1 | 抗重放 | **已实现** | `nack_stream_still_rejects_replay` |\n";
        let problems = audit_ledger(
            ledger,
            &[1, 10],
            &ids(&["nack_stream_still_rejects_replay"]),
            &paths(&[]),
        );
        assert!(
            problems.iter().any(|p| p.contains("§10")),
            "漏对账的节必须被报出来：{problems:?}"
        );
    }

    #[test]
    fn audit_ledger_detects_unknown_evidence_identifier() {
        let ledger = "| §1 | 抗重放 | **已实现** | `this_test_does_not_exist` |\n";
        let problems = audit_ledger(ledger, &[1], &ids(&[]), &paths(&[]));
        assert!(
            problems
                .iter()
                .any(|p| p.contains("this_test_does_not_exist")),
            "引用不存在的测试必须被报出来：{problems:?}"
        );
    }

    #[test]
    fn audit_ledger_detects_missing_evidence_path() {
        let ledger =
            "| §1 | 抗重放 | **已实现** | `crates/hermitix-transport/src/not_a_real_file.rs` |\n";
        let problems = audit_ledger(ledger, &[1], &ids(&[]), &paths(&[]));
        assert!(
            problems.iter().any(|p| p.contains("not_a_real_file")),
            "引用不存在的路径必须被报出来：{problems:?}"
        );
    }

    #[test]
    fn audit_ledger_detects_ambiguous_verdict() {
        let ledger = "| §1 | 抗重放 | **基本实现** | `nack_stream_still_rejects_replay` |\n";
        let problems = audit_ledger(
            ledger,
            &[1],
            &ids(&["nack_stream_still_rejects_replay"]),
            &paths(&[]),
        );
        assert!(
            problems.iter().any(|p| p.contains("状态词")),
            "含糊状态词必须被报出来：{problems:?}"
        );
    }

    #[test]
    fn audit_ledger_ignores_unreferenced_sources() {
        let ledger = "| §1 | 抗重放 | **已实现** | `nack_stream_still_rejects_replay` |\n";
        let problems = audit_ledger(
            ledger,
            &[1],
            &ids(&["nack_stream_still_rejects_replay", "some_unrelated_symbol"]),
            &paths(&[]),
        );
        assert!(problems.is_empty(), "未引用的源码不该报错：{problems:?}");
    }
}
