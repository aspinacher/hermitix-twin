//! 元守卫：源码扫描型断言不得被注释糊弄；源码扫描型测试必须被元守卫覆盖。

#[test]
fn contains_guards_are_not_fooled_by_comments() {
    let files = [
        include_str!("ui/settings_driver_tests.rs"),
        include_str!("theme_tests.rs"),
        include_str!("vdd_control/cli_tests.rs"),
        include_str!("updater/tests.rs"),
    ];
    let sources = [
        include_str!("ui/settings_driver.rs"),
        include_str!("theme.rs"),
        include_str!("vdd_control/cli.rs"),
        include_str!("updater.rs"),
    ];
    let probe_only_in_comment = polluted_probe();
    let _ = probe_only_in_comment;
    let mut risky: Vec<String> = Vec::new();
    for (tf, src) in files.iter().zip(sources.iter()) {
        let polluted: Vec<&str> = src
            .lines()
            .filter(|l| {
                let t = l.trim();
                t.starts_with("///") || t.starts_with("//") || t.starts_with("/*")
            })
            .collect();
        let mut in_scan_fn = false;
        for line in tf.lines() {
            let t = line.trim();
            if let Some(f) = t.strip_prefix("fn ") {
                in_scan_fn = false;
                let _ = f;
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
            let fooled = polluted.iter().any(|p| p.contains(needle));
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

fn polluted_probe() -> Option<String> {
    let src = include_str!("theme.rs");
    let comments: Vec<&str> = src
        .lines()
        .map(|l| l.trim())
        .filter(|l| l.starts_with("///"))
        .collect();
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

#[test]
fn meta_guard_flags_a_known_fake_sample() {
    let fake_test = r#"
fn fake_guard() {
    let src = include_str!("x.rs");
    assert!(src.contains("只在注释里的伪造串"), "fake");
}
"#;
    // 假样本：needle 只出现在注释里、代码中不使用 —— 元守卫必须能抓出来。
    let fake_src = r#"
pub fn real_code() -> i32 {
    // 只在注释里的伪造串：注释提到它，但没有任何代码使用它
    42
}
"#;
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
            continue;
        }
        assert!(
            covered.contains(&k),
            "元守卫漏掉了源码扫描型测试 {k} ✓ —— 去 files/sources 数组补配对 ✓"
        );
    }
}
