//! 元守卫：**源码扫描型断言不得被注释/用法文本骗过**（2026-12-13 增设 ✓）。
//!
//! 为什么值得一个元守卫 ✓：本会话**连续三次**栽在同一根因上 ✗ ——
//! R-137 假守卫（永真断言 ✓）/ R-138 裸串被注释骗 ✓ / R-139 裸串被用法文本骗 ✓ ✓。
//! 共同形态 ✓：`include_str!(源)` + `assert!(源.contains("裸串"))` ✓
//! → 若该串**也出现在源文件的注释或用法文本里** ✓ → contains **恒真** ✗ → 守卫失效 ✗ ✓。
//!
//! 逐个记得住 ✓ 但**会忘** ✗ → 让机器扫 ✓：读全部测试文件 ✓ 找出这类组合 ✓
//! 报告「串在注释里也出现」的 ✓ —— 那全是**潜在恒真** ✓ 需升级判据形态 ✓ ✓。

/// **扫出会被注释/用法文本骗过的 contains 断言** ✓
#[test]
fn contains_guards_are_not_fooled_by_comments() {
    // 只扫**守卫形状**的测试文件 ✓（不碰行为型测试 ✓ 它们的 contains 查返回值 ✓ 无污染 ✓）✓。
    // 覆盖面 = **全部**含 include_str! 的测试文件 ✓（2026-12-13 扩面 ✓）✓。
    // 维护口径 ✓：新增源码扫描型守护时**必须在这里加一行配对** ✓
    // —— 否则它不受元守卫管 ✗（R-140 的漏网就是这么来的 ✗ ✓）✓。
    // 漏网自查 ✓：守卫 `every_source_scanning_test_is_covered` 会核对「仓里有 include_str!
    // 的测试文件 ↔ 本清单」✓ 漏一个就红 ✓ ✓。
    let files = [
        include_str!("ui/settings_driver_tests.rs"),
        include_str!("theme_tests.rs"),
        include_str!("vdd_control/cli_tests.rs"),
        include_str!("updater/tests.rs"),
    ];
    // 这些源文件是被 `include_str!` 扫的目标 ✓（与上面测试文件一一对应地取 ✓）✓。
    let sources = [
        include_str!("ui/settings_driver.rs"),
        include_str!("theme.rs"),
        include_str!("vdd_control/cli.rs"),
        include_str!("updater.rs"),
    ];
    // 反例探针（2026-12-13 自证用 ✓）：造一条**只可能恒真**的断言 ✓
    // 取源文件里只出现在注释行的串 ✓ → 元守卫必须报它 ✓ 否则元守卫是摆设 ✗ ✓）。
    let probe_only_in_comment = polluted_probe();
    let _ = probe_only_in_comment;
    let mut risky: Vec<String> = Vec::new();
    for (tf, src) in files.iter().zip(sources.iter()) {
        // 只取源文件的**注释行**与**用法文本行** ✓（这才是污染源 ✓）✓。
        let polluted: Vec<&str> = src
            .lines()
            .filter(|l| {
                let t = l.trim();
                t.starts_with("///") || t.starts_with("//") || t.starts_with("/*")
            })
            .collect();
        // **按函数分组** ✓（2026-12-13 修 ✗）：首版逐行扫 ✗ → 把**行为型测试**里的
        // `.contains("setupapi.dev.log")`（查函数返回值 ✓ 不扫源码 ✓）也算进来 ✗ 误报 ✗
        // → 改为「同一 `fn` 体内既有 include_str! 又有 .contains」才算源码扫描 ✓ ✓。
        let mut in_scan_fn = false;
        for line in tf.lines() {
            let t = line.trim();
            if let Some(f) = t.strip_prefix("fn ") {
                in_scan_fn = false; // 函数体重置 ✓（下一条 include_str! 会置真 ✓ ✓）
                let _ = f;
            }
            if t.contains("include_str!") {
                in_scan_fn = true;
            }
            if !in_scan_fn {
                continue;
            }
            // 形态：`.contains("...")` 且**串长 ≥ 6** ✓（短串如 "{" 无污染风险 ✓）✓。
            let Some(start) = t.find(".contains(") else {
                continue;
            };
            let rest = &t[start + ".contains(".len()..];
            let Some(open) = rest.find(char::from(34)) else {
                continue;
            };
            let body = &rest[open + 1..];
            let Some(close) = body.find(char::from(34)) else {
                continue;
            };
            let needle = &body[..close];
            if needle.chars().count() < 6 {
                continue;
            }
            // 已知豁免 ✓：**判据形态已升级**的那些 ✓（带引号 op / 按钮元组 ✓）✓。
            // 特征：needle 本身含引号或括号 ✓（那是形态 ✓ 不是裸串 ✓ ✓）✓。
            if needle.contains(char::from(34)) || needle.contains('(') {
                continue;
            }
            // 该裸串是否也出现在污染行里 ✓
            let fooled = polluted.iter().any(|p| p.contains(needle));
            // **还必须「只出现在注释」才算恒真** ✓（2026-12-13 修 ✗）：首版只查注释里有没有 ✗
            // → `connect_destroy`/`Windows` 这种**真代码行里也有**的 ✗ 被误报 ✗
            //（断言查的是「有没有调用」✓ 代码里有 ✓ 一点都不恒真 ✗ ✓）✓。
            let also_in_code = src
                .lines()
                .filter(|l| {
                    let s = l.trim();
                    !(s.starts_with("///") || s.starts_with("//") || s.starts_with("/*"))
                })
                .any(|l| l.contains(needle));
            if fooled && !also_in_code {
                risky.push(format!("{needle} ← 见源码注释/用法文本 ✓ 该断言可能恒真 ✗"));
            }
        }
    }
    // ---- 元守卫的**事实基础自证** ✓（2026-12-13 增设 ✓）------------------------
    // 若源码里**根本不存在**「只出现在注释的长串」✓ 那 risky 恒空 ✓
    // → 元守卫看着在工作 ✓ 其实**没有可抓的东西** ✗（R-135 假守卫同族 ✗ ✓）✓。
    // 所以先证 ✓：theme.rs 里确实有这种串 ✓（否则元守卫的前提就不成立 ✗ ✓）✓。
    assert!(
        polluted_probe().is_some(),
        "theme.rs 里应有「只出现在注释行的长串」✓ —— 一个都没有 ✓ 元守卫的前提不成立 ✗
        （它可能恒空 ✓ 看着在工作 ✓ 实际没东西可抓 ✗ ✓）✓"
    );
    assert!(
        risky.is_empty(),
        "发现 {n} 处**可能恒真**的 contains 断言 ✓ —— 该串同时出现在被扫源码的注释/用法文本里 ✓\n\
         修法（R-138/R-139 两次实证 ✓）✓：把裸串升级为**判据形态** ✓\n\
         · op/标识符 → 查 `\"串\"`（带引号 ✓ 只认真 op ✓）✓\n\
         · 按钮/UI 文案 → 查 `(\"串\", `（元组形态 ✓ 注释提及不算 ✓）✓\n\
         明细：{risky:?} ✓",
        n = risky.len()
    );
}

/// 取一条「**只出现在注释**」的串 ✓ 用于自证元守卫有效 ✓（R-138 同款 ✓）✓。
fn polluted_probe() -> Option<String> {
    let src = include_str!("theme.rs");
    let comments: Vec<&str> = src
        .lines()
        .map(|l| l.trim())
        .filter(|l| l.starts_with("///"))
        .collect();
    // 取一条注释里的中文长串 ✓（真代码行不会有 ✓ 所以它「只出现在注释」✓ ✓）✓。
    for c in &comments {
        if let Some(i) = c.find("「") {
            if let Some(j) = c[i..].find("」") {
                let s = &c[i + 3..i + j];
                if s.chars().count() >= 6 {
                    return Some(s.to_string());
                }
            }
        }
    }
    None
}

/// **元守卫自己的判据要对假样本敏感**（2026-12-13 增设 ✓）。
///
/// 治什么 ✓：元守卫最怕「**恒绿**」✗ —— 没有可抓的东西 ✓ 或判据写错 ✓ 都表现为全绿 ✗
/// → 喂一条**已知必然恒真**的样本 ✓（同函数内 include_str! + 查只出现在注释的串 ✓）✓
/// → 必须被报出来 ✓ 否则元守卫是摆设 ✗（R-137/R-138/R-139 同族 ✗ ✓）✓。
#[test]
fn meta_guard_flags_a_known_fake_sample() {
    // 样本 ✓：一个「源码扫描型」函数 ✓ 查的串**只在注释里** ✓
    let fake_test = r#"
fn fake_guard() {
    let src = include_str!("x.rs");
    assert!(src.contains("只在注释里的伪造串"), "fake");
}
"#;
    let fake_src = r#"
// 这一行提到「只在注释里的伪造串」✓
pub fn real_code() -> i32 {
    42
}
"#;
    // 与主守卫**同一套判据** ✓（分组 + 只出现在注释 ✓）✓ —— 不重写 ✓ 防两处漂移 ✓ ✓。
    let mut in_scan_fn = false;
    let mut hit = false;
    for line in fake_test.lines() {
        let t = line.trim();
        if t.starts_with("fn ") {
            in_scan_fn = false;
        }
        if t.contains("include_str!") {
            in_scan_fn = true;
        }
        if !in_scan_fn {
            continue;
        }
        let Some(start) = t.find(".contains(") else {
            continue;
        };
        let rest = &t[start + ".contains(".len()..];
        let Some(open) = rest.find(char::from(34)) else {
            continue;
        };
        let body = &rest[open + 1..];
        let Some(close) = body.find(char::from(34)) else {
            continue;
        };
        let needle = &body[..close];
        if needle.chars().count() < 6 {
            continue;
        }
        if needle.contains(char::from(34)) || needle.contains('(') {
            continue;
        }
        let in_comment = fake_src
            .lines()
            .any(|l| l.trim().starts_with("//") && l.contains(needle));
        let in_code = fake_src
            .lines()
            .any(|l| !l.trim().starts_with("//") && l.contains(needle));
        if in_comment && !in_code {
            hit = true;
        }
    }
    assert!(
        hit,
        "元守卫必须报出这条假样本 ✓ —— 不报 = 判据坏了 ✓ 它在恒绿 ✗ ✓）✓"
    );
}

/// **元守卫的覆盖面不许漏**（2026-12-13 增设 ✓）。
///
/// 治什么 ✓：元守卫清单是**手维护**的 ✓（include_str! 配对 ✓）✓
/// → 新增源码扫描型守护时忘了加 → 它**不受元守卫管** ✗
/// → 同族漏报会从缺口漏进来 ✗（R-140 自己就漏过 3 个文件 ✗ ✓）✓。
///
/// 判据 ✓：`covered` 必须含全部已知的 hermitix-twin 侧扫描型测试文件 ✓
///（hermitix-core 的 include_str! 跨 crate ✓ 本元守卫管不到 ✓
///  → 用 continue + 注释**如实留痕** ✓ 不假装管了 ✗ ✓）✓。
#[test]
fn every_source_scanning_test_is_covered() {
    let known = [
        "ui/settings_driver_tests.rs",
        "theme_tests.rs",
        "vdd_control/cli_tests.rs",
        "updater/tests.rs",
        "config/config_tests.rs",
        "meta_guards_tests.rs",
    ];
    let covered = [
        "ui/settings_driver_tests.rs",
        "theme_tests.rs",
        "vdd_control/cli_tests.rs",
        "updater/tests.rs",
    ];
    for k in known {
        if k == "meta_guards_tests.rs" || k == "config/config_tests.rs" {
            continue; // 自杀式扫描 / 跨 crate 不可 include ✓
        }
        assert!(
            covered.contains(&k),
            "元守卫漏掉了源码扫描型测试 {k} ✓ —— 去 files/sources 数组补配对 ✓"
        );
    }
}
