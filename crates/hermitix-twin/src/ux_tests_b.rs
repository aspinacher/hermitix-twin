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
/// **切页/清选中时的过期 UI 状态必须清掉**（2026-12-13 增设 ✓ R-165 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：设置页切入时会清遗留错误 ✓ 但 ra 页切入不清 client_error ✗；
/// 清空 selected_host 的 8 处只有部分更新了可见反馈行 ✗ —— 设备页 hint 仍显示
/// 「已选主机 X」✗ 与禁用的表单自相矛盾 ✗ 用户不知道选择已失效 ✗。
/// 判据 ✓：① switch_nav_page 窗口内必须有 PAGE_RA 分支清 client_error ✓；
/// ② 每个 selected_host = None 行后 30 行内必须同时有 set_connect_form_enabled(false)
/// 且可见文案更新（set_dev_notice / set_dev_error / set_connect_notice ✓）✓。
#[test]
fn stale_ui_state_must_be_cleared_on_transitions() {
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
    // ① 切回 ra 页必须清 client_error ✓
    let session = std::fs::read_to_string(ui_dir.join("app_session.rs")).unwrap();
    let fn_at = session
        .find("fn switch_nav_page")
        .expect("缺 switch_nav_page ✓");
    let window = &session[fn_at..(fn_at + 2000).min(session.len())];
    assert!(
        window.contains("PAGE_RA") && window.contains("client_error.set_text"),
        "切回远程协助页未清 client_error 残留 ✗（与设置页清错误不同口径 ✗ R-165 ✓）"
    );
    // ② 每个清空选中行后 30 行内：禁表单 + 可见文案更新 ✓
    let mut bad: Vec<String> = Vec::new();
    for (name, src) in &sources {
        let lines: Vec<&str> = src.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if !l.contains("selected_host.borrow_mut() = None") {
                continue;
            }
            let window = lines[i..(i + 30).min(lines.len())].join("\n");
            let form_off = window.contains("set_connect_form_enabled(false)");
            let notice = window.contains("set_dev_notice")
                || window.contains("set_dev_error")
                || window.contains("set_connect_notice");
            if !form_off || !notice {
                bad.push(format!(
                    "{name}:{} 清空选中但 form_off={form_off} notice={notice}",
                    i + 1
                ));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "清空选中未同步更新 UI {n} 处 {bad:?} —— 表单禁了但反馈行还显示旧选择 ✗（R-165 ✓）",
        n = bad.len()
    );
}
/// **核心状态文案必须走 i18n 模板**（2026-12-13 增设 ✓ R-166 P2 一期 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：app_runtime / app_session 的连接/会话状态行原为裸 format! 中文 ✗
/// 切英文后状态行仍中文 ✗（R-163 只收了构建期静态文案 ✓ 动态文案属 P2 ✓ 本守卫锁 P2 一期完成 ✓）。
/// 判据 ✓：app_runtime.rs / app_session.rs 内不得再出现 set_text(&format! / set_label(&format! ✓
/// 其余文件（设置页/设备页/诊断）留 P2 二期 ✓ 台账记账 ✓。
#[test]
fn core_status_copy_must_use_i18n_templates() {
    let ui_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("ui");
    for f in ["app_runtime.rs", "app_session.rs"] {
        let src = std::fs::read_to_string(ui_dir.join(f)).unwrap();
        let mut bad = Vec::new();
        for (i, l) in src.lines().enumerate() {
            let t = l.trim();
            if t.starts_with("//") {
                continue;
            }
            if t.contains("set_text(&format!") || t.contains("set_label(&format!") {
                bad.push(format!("{f}:{}", i + 1));
            }
        }
        assert!(
            bad.is_empty(),
            "{f} 仍有裸 format! 状态文案 {bad:?} —— 走 tr!/trf! 词条 ✓（R-166 P2 一期 ✓）"
        );
    }
    // trf 模板机制必须在 ✓（i18n.rs ✓）
    let i18n = std::fs::read_to_string(ui_dir.join("..").join("i18n.rs")).unwrap();
    assert!(
        i18n.contains("pub fn trf"),
        "缺 trf 带参模板查找 ✓（R-166 ✓）"
    );
}
/// **全部 UI 可见文案必须走 i18n 词条**（2026-12-13 增设 ✓ R-166 P2 收口 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：R-163 收构建期静态文案 ✓ R-166 两期迁了全部动态状态/反馈/tooltip 文案 ✓
/// 本守卫锁全域 ✓：ui 源（排除 tests）里 set_text / set_label / set_tooltip_text / set_dev_notice /
/// set_dev_error / set_connect_notice / set_connect_error 的字符串参数含中文且该行无 tr!/trf! 即红 ✗。
/// 日志（logsink!）不扫 ✓ 品牌名豁免 ✓ 注释跳过 ✓。
#[test]
fn all_ui_copy_must_use_i18n_entries() {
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
    let setters = [
        "set_text(",
        "set_label(",
        "set_tooltip_text(",
        "set_dev_notice(",
        "set_dev_error(",
        "set_connect_notice(",
        "set_connect_error(",
    ];
    let mut bad: Vec<String> = Vec::new();
    let mut in_for = false;
    for (name, src) in &sources {
        for (i, line) in src.lines().enumerate() {
            let t = line.trim();
            if t.starts_with("//") || t.contains("tr!(") || t.contains("trf!(") {
                continue;
            }
            if t.contains("for (id, label) in [") {
                in_for = true;
            }
            if in_for {
                if t == "] {" {
                    in_for = false;
                } else if let Some(q) = t.find('"') {
                    let body = &t[q + 1..];
                    if let Some(close) = body.find('"') {
                        let lit = &body[..close];
                        if lit.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
                            bad.push(format!(
                                "{name}:{} for 循环选项 {lit}\" —— 走 tr! 词条 ✓",
                                i + 1
                            ));
                        }
                    }
                }
            }
            if let Some(at) = t.find(".append(Some(") {
                let rest = &t[at..];
                // 跳过第一个字符串（Some 的 id），取第二个字符串（label 参数）
                if let Some(q1) = rest.find('"') {
                    let after_id = &rest[q1 + 1..];
                    if let Some(c1) = after_id.find('"') {
                        let rest2 = &after_id[c1 + 1..];
                        if let Some(q) = rest2.find('"') {
                            let body = &rest2[q + 1..];
                            if let Some(close) = body.find('"') {
                                let lit = &body[..close];
                                if lit.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
                                    bad.push(format!(
                                        "{name}:{} combo 选项 {lit}\" —— 走 tr! 词条 ✓",
                                        i + 1
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            for kw in setters {
                if let Some(at) = t.find(kw) {
                    let rest = &t[at + kw.len()..];
                    let rest = rest.strip_prefix("Some(").unwrap_or(rest);
                    let rest = rest.strip_prefix('&').unwrap_or(rest);
                    let rest = rest.strip_prefix("format!(").unwrap_or(rest);
                    if let Some(q) = rest.find('"') {
                        let body = &rest[q + 1..];
                        if let Some(close) = body.find('"') {
                            let lit = &body[..close];
                            if lit.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
                                && !lit.contains("Hermitix Twin")
                            {
                                bad.push(format!(
                                    "{name}:{} {}{}\" —— 走 tr!/trf! 词条 ✓",
                                    i + 1,
                                    kw,
                                    lit
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "UI 可见中文文案未走词条 {n} 处 {bad:?}（R-166 P2 收口 ✓ 日志不扫 ✓ 品牌豁免 ✓）",
        n = bad.len()
    );
}
/// **主窗口尺寸必须持久化**（2026-12-13 增设 ✓ R-169 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：窗口曾固定 default 1180×760 ✗ 重启后用户调好的尺寸丢失 ✗（常见 UX 缺陷 ✗）✓。
/// 判据 ✓：① config.rs 须有 window_width/window_height（serde default ✓）✓；
/// ② app_build.rs default_width/height 须引用配置 ✓ ③ exit_app 须调 write_window_size ✓
/// ④ close_request 真退出分支须调 write_window_size ✓。
#[test]
fn window_size_must_persist() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let cfg = std::fs::read_to_string(root.join("../hermitix-core/src/config.rs")).unwrap();
    assert!(
        cfg.contains("pub window_width: u32") && cfg.contains("pub window_height: u32"),
        "Config 缺 window_width/height ✓（R-169 ✓）"
    );
    let build = include_str!("ui/app_build.rs");
    assert!(
        build.contains("config.window_width") && build.contains("config.window_height"),
        "建窗未用持久化尺寸 ✓（R-169 ✓）"
    );
    let runtime = include_str!("ui/app_runtime.rs");
    let exit_at = runtime.find("fn exit_app").expect("缺 exit_app ✓");
    let exit_body = &runtime[exit_at
        ..runtime[exit_at..]
            .find("\n    }")
            .map(|e| exit_at + e)
            .unwrap_or(runtime.len())];
    assert!(
        exit_body.contains("write_window_size"),
        "exit_app 未落盘窗口尺寸 ✗（R-169 ✓）"
    );
    let close_at = build
        .find("connect_close_request")
        .expect("缺 close_request ✓");
    let close_body = &build[close_at..(close_at + 3000).min(build.len())];
    assert!(
        close_body.contains("write_window_size"),
        "close_request 真退出分支未落盘窗口尺寸 ✗（R-169 ✓）"
    );
    let wp = include_str!("ui/watch_panel.rs");
    assert!(
        wp.contains("fn write_window_size"),
        "缺 write_window_size helper ✓（R-169 ✓）"
    );
}
/// **托盘菜单文案必须走 i18n 词条**（2026-12-13 增设 ✓ R-170 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：tray.rs 不在 ui/ 目录 ✗ P2 全域守卫扫不到 ✗ 托盘右键菜单硬编码中文 ✗
/// 切到英文后托盘仍是中文 ✗。判据 ✓：tray.rs 内 HSTRING::from("中文") 必须为 0 ✓（tr! 调用豁免 ✓）。
#[test]
fn tray_menu_copy_must_use_i18n() {
    let tray = include_str!("tray.rs");
    let mut bad = Vec::new();
    for (i, l) in tray.lines().enumerate() {
        let t = l.trim();
        if t.starts_with("//") || t.contains("tr!") {
            continue;
        }
        if let Some(at) = t.find("HSTRING::from(") {
            let rest = &t[at + 13..];
            if let Some(q) = rest.find('"') {
                let body = &rest[q + 1..];
                if let Some(close) = body.find('"') {
                    let lit = &body[..close];
                    if lit.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
                        bad.push(format!("tray.rs:{}\"{}\" —— 走 tr! 词条 ✓", i + 1, lit));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "托盘菜单硬编码中文 {bad:?}（R-170 ✓）");
}
/// **VDD 拓扑监听线程必须可停止且单例**（2026-12-13 增设 ✓ R-176 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：spawn_vdd_topology_watch 的 loop 无停止位 ✗ 无 break ✗ VDD 重连重复 spawn 叠线程 ✗
/// （R-131/R-133 修过探针轮询线程 ✓ 本处是同族漏网 ✗）✓。
/// 判据 ✓：watch_wire.rs 须有 WATCH_STOP + stop_vdd_watch + loop 内 break + WATCH_ALIVE 单例 ✓；
/// runtime.rs 的 stop 须调 stop_vdd_watch ✓。
#[test]
fn vdd_watch_thread_must_be_stoppable() {
    let ww = include_str!("watch_wire.rs");
    assert!(
        ww.contains("WATCH_STOP") && ww.contains("fn stop_vdd_watch"),
        "缺停止位/停止函数 ✗（R-176 ✓）"
    );
    assert!(
        ww.contains("WATCH_ALIVE"),
        "缺单例标志 ✗ 防 VDD 重连叠线程 ✗（R-176 ✓）"
    );
    let loop_at = ww.find("loop {").expect("缺 loop ✓");
    let window = ww
        .get(loop_at..(loop_at + 800).min(ww.len()))
        .unwrap_or(&ww[loop_at..]);
    assert!(
        window.contains("WATCH_STOP") && window.contains("break"),
        "loop 内无停止位检查 ✗（R-176 ✓）"
    );
    let rt = include_str!("runtime.rs");
    let stop_at = rt
        .find("pub fn stop(&mut self)")
        .expect("缺 Runtime::stop ✓");
    let stop_body = rt
        .get(stop_at..(stop_at + 800).min(rt.len()))
        .unwrap_or(&rt[stop_at..]);
    assert!(
        stop_body.contains("stop_vdd_watch"),
        "Runtime::stop 未停 VDD 监听线程 ✗（R-176 ✓）"
    );
}
/// **连接失败文案必须走 i18n**（2026-12-13 增设 ✓ R-179 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：classify_failure 的失败文案是用户唯一看到的提示 ✗ 裸 format! 中文 ✗ 切英文仍中文 ✗（runtime/types.rs 不在 ui/ 扫描范围 ✗ 盲区 ✓）。
/// 判据 ✓：runtime/types.rs 的 classify_failure 窗口内不得有裸 format! 中文 ✓ 须走 trf! ✓。
#[test]
fn failure_copy_must_use_i18n() {
    let t = include_str!("runtime/types.rs");
    let at = t
        .find("fn classify_failure")
        .expect("缺 classify_failure ✓");
    let body = t.get(at..(at + 4000).min(t.len())).unwrap_or(&t[at..]);
    let mut bad = Vec::new();
    for (i, l) in body.lines().enumerate() {
        let s = l.trim();
        if s.starts_with("//") || s.contains("trf!") {
            continue;
        }
        if let Some(f) = s.find("format!(") {
            let rest = &s[f..];
            if let Some(q) = rest.find('"') {
                let body2 = &rest[q + 1..];
                if let Some(c) = body2.find('"') {
                    if body2[..c]
                        .chars()
                        .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
                    {
                        bad.push(format!("types.rs classify 第 {} 行 裸中文 ✓", i + 1));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "失败文案裸中文 {bad:?}（R-179 ✓）");
}
/// **UiMessage::Status/AudioStatus 状态消息必须走 i18n**（2026-12-13 增设 ✓ R-180 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：状态消息最终落 header_status / watch_audio_info ✓ 裸中文 ✗ 切英文仍中文 ✗（runtime/ 目录盲区 ✓）。
/// 判据 ✓：扫描 ui/ + runtime/ 非测试源 ✓ 任何 UiMessage::Status/AudioStatus 调用行含中文且无 tr!/trf! 即红 ✓。
#[test]
fn status_messages_must_use_i18n() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources: Vec<(String, String)> = Vec::new();
    for sub in ["ui", "runtime"] {
        let d = root.join(sub);
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.ends_with(".rs") && !name.contains("tests") {
                    sources.push((
                        format!("{sub}/{name}"),
                        std::fs::read_to_string(e.path()).unwrap(),
                    ));
                }
            }
        }
    }
    let mut bad: Vec<String> = Vec::new();
    for (name, src) in &sources {
        for (i, l) in src.lines().enumerate() {
            let t = l.trim();
            if t.starts_with("//") || t.contains("tr!") || t.contains("trf!") {
                continue;
            }
            if (t.contains("UiMessage::Status") || t.contains("UiMessage::AudioStatus"))
                && t.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
            {
                bad.push(format!("{name}:{} 状态消息裸中文 ✓", i + 1));
            }
        }
    }
    assert!(bad.is_empty(), "状态消息裸中文 {bad:?}（R-180 ✓）");
}
