//! 台账机检：协议目标态对账表**不许撒谎**（R-10）。
//!
//! ## 为什么要有这个
//!
//! `docs/方案文档/协议目标态对账-2026-12-08.md` 给「目标态协议规格 vs 当前实现」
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

/// 判断某标识符的引用是否处于**否定语境**（如「全库无 pair_id」✓）。
///
/// 为什么需要 ✓：目标态行的证据常以「**全库无 X** ✓」的**否定句**陈述缺口 ✓ ✓
/// → 句中的 X 在源码树里存在**恰恰是正常现象** ✓（同名局部变量等 ✓）✓
/// → 若不豁免 ✓ → 机检会把**正确的缺口陈述**判成撒谎 ✓（实测误报 ✓ ✓）。
///
/// 口径 ✓：看该标识符**前文最近**的一段（直到上一个反引号引用结束或行首 ✓）
/// → 该段里出现否定词 ✓（无 ✓ / 没有 ✓ / 未 ✓ / 不 ✓ / 缺 ✓ / 尚无 ✓）✓ → 视为否定语境 ✓。
fn identifier_appears_in_negation(evidence: &str, id: &str) -> bool {
    let tick = char::from(96);
    let needle = format!("{tick}{id}{tick}");
    if !evidence.contains(&needle) {
        return false;
    }
    // 否定语境按**整段证据**判定 ✓：否定词常写在**首个引用之前** ✓
    // （如「全库无 `hxp://pair` / `pair_id` / `sas6`」✓ → 三个引用同属一处否定 ✓）✓
    // → 只看最近片段会把后续引用误判为肯定 ✓（实测误报 ✓ ✓）。
    const NEGATIONS: [&str; 6] = ["无", "没有", "未", "不", "缺", "尚无"];
    NEGATIONS.iter().any(|n| evidence.contains(n))
}

/// **版本记录段连续性机检** ✓（`UI验收清单` 一类「按版本追加」的文档 ✓）。
///
/// 为什么需要 ✓：2026-12-11 连踩两次同型失误 ✓ —— ① 补 v0.16.2 段时**漏了
/// v0.16.1** ✗ → 版本链断格 ✓ → 用户按版本查不到该版验收项 ✗；② 此前 v0.16.0
/// 之后的两个版本**连段都没有** ✗。共同形态 =「**补了新的、漏了中间的**」✓。
///
/// 口径 ✓：抽出所有 `## *制品记录（vX.Y.Z…）` 段的版本号 ✓ → 按语义版本排序 ✓
/// → **相邻两版必须只差一个修订号** ✓（跳号 = 中间漏段 ✓）。
///
/// 边界 ✓：允许同一段标题并列多个版本（`.123`/.win ✓）✓；不要求段按时间升序 ✓
/// （文档里历史段常插在中间 ✓）→ 只查**集合完整性** ✓。
pub fn audit_version_chain(segments: &[String]) -> AuditProblems {
    let mut problems = AuditProblems::new();
    let mut versions: Vec<(u32, u32, u32)> = Vec::new();
    for seg in segments {
        // 从段标题里抓第一个形如 `v1.2.3` 的版本号。
        // 按**字符扫描**找 `v` 后紧跟数字的位置 ✓（不依赖 token 边界 ✓ ——
        // 段标题里的版本号常被全角括号包裹 ✓ 如 「（v0.16.0，2026-12-11）」✓，
        // split_whitespace 拿到的 token 以「（」开头 ✗ → strip_prefix('v') 必失败 ✗）。
        let bytes: Vec<char> = seg.chars().collect();
        let mut found = None;
        let mut k = 0usize;
        while k + 1 < bytes.len() {
            if bytes[k] == 'v' || bytes[k] == 'V' {
                // 收集后续的数字与点 ✓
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
        // 同一主次版本内必须连续 ✓；跨主次/次版本（如 0.16.x → 1.0.0 ✓）允许 ✓
        // —— 那种跳变是**发版决策** ✓ 不是漏段 ✓。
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

/// 解析 `1.2.3` 形式的三段式版本号（残缺/非法 → None ✓）。
/// **锁 poison 容错扫描** ✓（2026-12-12 增设 ✓）。
///
/// 为什么值得守 ✓：某线程持锁 panic ⇒ 该 Mutex 被 poison ⇒ 之后**每次**`.lock().unwrap()`
/// 都会 panic ⇒ **级联失败**（串流应用里可能直接搞死进程 ✗）✓。
/// 2026-12-12 实测 ✓：twin crate 生产码里 **69 处**取锁 ✓ —— **47 处**已用容错范式 ✓
/// 但**曾有 22 处**裸 unwrap ✗ → 属「一处有一处没有」✓ → 已统一 ✓ 本函数防回归 ✓。
///
/// 口径 ✓：输入一段源码 ✓ → 返回仍用裸 unwrap 的**行号清单** ✓（空 = 合规 ✓）✓。
pub fn bare_lock_unwrap_lines(src: &str) -> Vec<usize> {
    src.lines()
        .enumerate()
        .filter(|(_, l)| l.contains(".lock().unwrap()"))
        .map(|(i, _)| i + 1)
        .collect()
}

/// **从一段 Rust 源码里抽「守卫形状」的测试函数名** ✓（2026-12-12 增设 ✓）。
///
/// 用途 ✓：让「防线清单明细」可被机检守住 ✓ —— 源码里新增一个守卫测试 ✓ 而明细没补 ✓
/// → **清单开始腐烂** ✗（R-97 的 classifier 自测、R-104 的悬空指针都是「不自检就腐」✓）✓。
///
/// 口径 ✓：只看 `#[test]` 紧跟的 `fn xxx()` ✓ 且函数名属守卫形状 ✓
///（guard / never / must / consistent / continuous / atomic / poison / panic / tolerant /
/// rejected / separates / blocks / sweep / helpers ✓ —— 与明细件的筛选规则**逐字一致** ✓）✓。
pub fn guard_shaped_tests(src: &str) -> Vec<String> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        // 只认「上一行就是 #[test]」的 fn ✓（不认 #[cfg] 后的远端 ✓）✓。
        if i == 0 || lines[i - 1].trim() != "#[test]" {
            continue;
        }
        let Some(rest) = line.trim().strip_prefix("fn ") else {
            continue;
        };
        let Some(name) = rest.split(|c: char| c == '(' || c.is_whitespace()).next() else {
            continue;
        };
        // 形状词表 ✓ —— 但**名字不含这些词的守护会漏** ✓（实测漏过 4 个 ✗）✓。
        // 故配一份**显式补登** ✓：新守护若名字不惹眼 ✓ 在这里加一行即可 ✓
        //（单一真源 ✓ —— 明细件由机检守着 ✓ 加名字比改正则可靠 ✓）✓。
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
/// **仓库内不得残留本会话的临时脚本** ✓（2026-12-12 增设 ✓ —— 对应目标硬约束「禁止临时脚本」✓）✓。
///
/// 为什么值得守 ✓：我整会话都做到「用完即删」✓ 但**没有机检兜底** ✗；
/// 实测本轮就抓到 **14 个遗留** ✗（`target/` 下的 rel-*/vg*/fix-*/verify-* 等 ✓）✓ ——
/// 成因 ✓：后台跑的脚本**先 unlink 再执行** ✗ / 失败路径没走到清理 ✗ → **必留** ✓ ✓。
///
/// 口径 ✓：扫仓库（排除 `.git` ✓）→ 命中 `.sh/.ps1/.py/.bat/.cmd` 且**不在白名单**的即红 ✓
/// 白名单 ✓：`scripts/`（正式发布链 ✓）/ `.driver/`（上游驱动源码自带 ✓）/
/// `target/updater-test/`（测试夹具 ✓ —— 由测试自建自删 ✓）✓。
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
                    // dist/ 是发布产物目录（make_windows_bundle.sh 生成 ✓ 里面允许带
                    // 面向用户的交付脚本 ✓ 如 driver-fix-admin.bat 一键修复入口 ✓）。
                    || rel.starts_with("dist/");
                if !ok {
                    out.push(rel);
                }
            }
        }
    }
    out
}

/// 容错取锁点计数 ✓ —— 与 [`bare_lock_unwrap_lines`] 成对 ✓
///（证明「不是把错误吞了」✓ 而是「panic 后仍可取到数据」✓）✓。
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
            // **反向守护** ✓：声称「目标态未立项 ✓ / 需用户定 ✓」的行 ✓ ——
            // 若它引用的标识符**已存在于源码树** ✓ → 说明该能力其实早已落地 ✓
            // → 台账在**反向撒谎** ✓（声称没做，实际做了 ✓）。
            // 2026-12-10 实测 ✓：§10 / §12 两行长期写「目标态未立项 ✓ / epoch 恒为 1 ✓」✓
            // → 而轮换与多路早已实现 ✓ → 只能靠人工回写 ✓ → 本条把人工发现变成机器拦住 ✓。
            let claims_missing = verdict.contains("目标态未立项") || verdict.contains("需用户定");
            if claims_missing {
                let evidence = &row[row.find(verdict).map(|i| i + verdict.len()).unwrap_or(0)..];
                // 只在**肯定语境**下判失真 ✓：否定句（如「全库无 `pair_id`」✓）
                // 里的标识符恰恰是在**陈述缺口** ✓ → 不得报警 ✓（实测误报 ✓）。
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

    /// 正例：能抽到 `#[test]` 紧跟的守卫形状函数 ✓
    #[test]
    fn guard_shape_scan_finds_guarded_tests() {
        let src = "#[test]\nfn be_helpers_never_panic_on_short_input() {}\n";
        assert_eq!(
            guard_shaped_tests(src),
            vec!["be_helpers_never_panic_on_short_input"]
        );
        // 非守卫形状不得入列 ✓
        assert!(guard_shaped_tests("#[test]\nfn plain_roundtrip() {}\n").is_empty());
        // 没有 #[test] 前缀的 fn 不得入列 ✓（不是测试 ✓）
        assert!(guard_shaped_tests("fn never_called() {}\n").is_empty());
        assert!(guard_shaped_tests("#[cfg(windows)]\nfn never_on_linux() {}\n").is_empty());
    }

    /// 正例：纯函数能识别裸 unwrap ✓ 并给出**行号** ✓（可直接去改 ✓）✓。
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

    /// 反例：**全合规**时必须返回空 ✓（不是永远报 ✓）✓。
    #[test]
    fn bare_lock_scan_empty_when_all_tolerant() {
        let src = "    let a = x.lock().unwrap_or_else(|e| e.into_inner());\n";
        assert!(super::bare_lock_unwrap_lines(src).is_empty());
    }

    /// **真实文件集成** ✓：twin crate 生产码里不得再有裸 `.lock().unwrap()` ✓
    ///（2026-12-12 已统一 22 处 ✓ 基线容错取锁点 30+ ✓ 随取锁点增长 ✓）✓。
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

    /// 反例：**反向撒谎** ✓ —— 声称「目标态未立项」✓，但证据里的标识符**已在源码树** ✓
    /// → 该能力其实已落地 ✓ → 必须被机检拦住 ✓（2026-12-10 实测漏洞 ✓）。
    #[test]
    fn audit_ledger_detects_reverse_claim_lie() {
        let ledger = "| 节 | 条款 | 状态 | 证据 |\n|---|---|---|---|\n| §10 | 密钥轮换 | **目标态未立项** | 已落地 `handle_rekey_request`（`crates/hermitix-transport/src/secure/rotation.rs`） |\n";
        let problems = audit_ledger(ledger, &[10], &ids(&["handle_rekey_request"]), &paths(&[]));
        assert!(
            problems.iter().any(|p| p.contains("反向撒谎")),
            "声称未实现但标识符已存在 → 必须报错：{problems:?}"
        );
    }

    /// 正例：目标态行引用的标识符**尚未存在** ✓（那是「缺口」的证据 ✓ 不是撒谎 ✓）
    /// → 不得误报 ✓。
    #[test]
    fn audit_ledger_accepts_genuine_gap_identifier() {
        let ledger = "| 节 | 条款 | 状态 | 证据 |\n|---|---|---|---|\n| §4 | 二维码配对 | **目标态未立项** | 缺 `pairing_qr_session` 实现 |\n";
        let problems = audit_ledger(ledger, &[4], &ids(&["handle_rekey_request"]), &paths(&[]));
        assert!(
            !problems.iter().any(|p| p.contains("反向撒谎")),
            "真缺口的标识符不在源码树 → 不得误报：{problems:?}"
        );
    }

    /// 正例：覆盖完整、证据真实、状态词合法 → 无问题。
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

    /// 反例：规格多了一节但台账漏了对账 → 必须报错（漏对账 = 承诺继续挂着）。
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

    /// 反例：引用的测试名不存在（台账在撒谎）→ 必须报错。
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

    /// 反例：引用的文件路径不存在 → 必须报错。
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

    /// 反例：状态词不在口径表内（如「基本实现」）→ 必须报错（含糊词会让承诺重新变含糊）。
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

    /// 正例：台账不必穷举源码——未引用的源码不该报错。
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
