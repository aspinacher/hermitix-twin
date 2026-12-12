//! UX 守卫 · 续篇（按规则 22 从 ux_tests.rs 拆出：单文件 ≤800 行 ✓）。
//! R-163/R-164 起的新守卫落在本文件 ✓（ux_tests.rs 只许 append 到拆分时点 ✓）。

/// **构建期静态文案必须走 tr! 词条**（2026-12-13 增设 ✓ R-163 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：R2 P1 承诺「静态 chrome（导航/页头/分区标题/按钮）语言切换即时变」✓
/// 但 40+ 处 with_label / Label::new(Some(...)) / set_placeholder_text(Some(...)) 硬编码中文 ✗
/// 切到 English 后这些仍是中文 ✗（R-163 全量收口 ✓ 本守卫防退化 ✓）✓。
/// 判据 ✓：扫描 ui 源（排除 tests）✗ with_label(" / Label::new(Some(" / set_placeholder_text(Some("
/// 的字符串字面量含中文即红 ✗ —— 品牌名 Hermitix Twin 豁免（i18n.rs 术语豁免 ✓）✓；
/// 注释行跳过 ✓ 含 tr! 的行不算 ✓ 动态 set_text 状态行属 P2 分期不扫 ✓。
#[test]
fn static_ui_copy_must_use_tr_entries() {
    let ui_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("ui");
    let mut sources: Vec<(String, String)> = Vec::new();
    sources.push((
        "ui.rs".to_string(),
        std::fs::read_to_string(ui_dir.join("..").join("ui.rs")).unwrap(),
    ));
    for e in std::fs::read_dir(&ui_dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with(".rs") && !name.contains("tests") {
            sources.push((
                format!("ui/{name}"),
                std::fs::read_to_string(e.path()).unwrap(),
            ));
        }
    }
    let mut bad: Vec<String> = Vec::new();
    for (name, src) in &sources {
        for (i, line) in src.lines().enumerate() {
            let t = line.trim();
            if t.starts_with("//") || t.contains("tr!") {
                continue;
            }
            for kw in [
                "with_label(\"",
                "Label::new(Some(\"",
                "set_placeholder_text(Some(\"",
            ] {
                if let Some(at) = t.find(kw) {
                    let rest = &t[at + kw.len()..];
                    if let Some(close) = rest.find('"') {
                        let s = &rest[..close];
                        let has_zh = s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
                        if has_zh && !s.contains("Hermitix Twin") {
                            bad.push(format!(
                                "{name}:{} {}{}\" —— 静态文案须走 tr! 词条 ✓",
                                i + 1,
                                kw,
                                s
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "构建期静态中文文案未走 tr! {n} 处 {bad:?}（R-163 ✓ 品牌名豁免 ✓）",
        n = bad.len()
    );
}
/// **一次性反馈还原计时器必须带世代号**（2026-12-13 增设 ✓ R-164 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：R-130 给 combo toast 加了世代号 ✓ 但「已复制」/「已保存」/撤销确认窗/沉浸提示/
/// 接管超时仍是裸 timer ✗ —— 连点/连续触发时旧计时器会把新反馈提前还原 ✗
/// （用户以为操作没生效 ✗ 重复操作 ✗）✓。
/// 判据 ✓：扫描 ui 源（排除 tests）✗ 每个 timeout_add 之后 14 行窗口内若有还原动作
/// （set_label( / set_visible(false) / set_sensitive(true) ✓）则窗口内必须含 feedback_serial ✓。
#[test]
fn feedback_restore_timers_must_have_generation_guard() {
    let ui_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("ui");
    let mut sources: Vec<(String, String)> = Vec::new();
    sources.push((
        "ui.rs".to_string(),
        std::fs::read_to_string(ui_dir.join("..").join("ui.rs")).unwrap(),
    ));
    for e in std::fs::read_dir(&ui_dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with(".rs") && !name.contains("tests") {
            sources.push((
                format!("ui/{name}"),
                std::fs::read_to_string(e.path()).unwrap(),
            ));
        }
    }
    let restore_kw = ["set_label(", "set_visible(false)", "set_sensitive(true)"];
    let mut bad: Vec<String> = Vec::new();
    for (name, src) in &sources {
        let lines: Vec<&str> = src.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if !l.contains("timeout_add") {
                continue;
            }
            let window_lines: Vec<String> = lines[i..(i + 14).min(lines.len())]
                .iter()
                .filter(|l| !l.trim_start().starts_with("//"))
                .map(|l| l.to_string())
                .collect();
            let window = window_lines.join("\n");
            if window.contains("ControlFlow::Continue") {
                continue; // 轮询泛 timer 非一次性还原 ✓
            }
            if restore_kw.iter().any(|k| window.contains(k)) && !window.contains("serial") {
                bad.push(format!("{name}:{} 还原计时器无世代号 ✓", i + 1));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "一次性反馈还原计时器缺世代号 {n} 处 {bad:?} —— 连点会被旧计时器提前还原 ✗（R-164 ✓）",
        n = bad.len()
    );
}
