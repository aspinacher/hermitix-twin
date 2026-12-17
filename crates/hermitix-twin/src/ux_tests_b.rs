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
                continue;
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
///
/// ② 每个 selected_host = None 行后 30 行内必须同时有 set_connect_form_enabled(false)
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
    let session = std::fs::read_to_string(ui_dir.join("app_session.rs")).unwrap();
    let fn_at = session
        .find("fn switch_nav_page")
        .expect("缺 switch_nav_page ✓");
    let window = &session[fn_at..(fn_at + 2000).min(session.len())];
    assert!(
        window.contains("PAGE_HOME") && window.contains("client_error.set_text"), // P10：首屏 = 首页磁贴
        "切回首页未清 client_error 残留 ✗（与设置页清错误不同口径 ✗ R-165 ✓）"
    );
    // P10 §3.3/§3.5：切页收配对卡 + 收错误药丸（错误驻留到下一次操作）。
    assert!(
        window.contains("hide_pair_card") && window.contains("hide_status_pill"),
        "切页未收配对卡/药丸 ✗ —— 跨页残留误导 ✗"
    );
    let mut bad: Vec<String> = Vec::new();
    for (name, src) in &sources {
        let lines: Vec<&str> = src.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if !l.contains("selected_host.borrow_mut() = None") {
                continue;
            }
            let window = lines[i..(i + 30).min(lines.len())].join("\n");
            let form_off = window.contains("set_connect_form_enabled(false)");
            // R203：反馈行唯一化——连接页 notice 或状态栏（跨页恒可见）都算反馈。
            let notice =
                window.contains("set_connect_notice") || window.contains("header_status.set_text");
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
    let i18n = std::fs::read_to_string(ui_dir.join("..").join("i18n.rs")).unwrap();
    assert!(
        i18n.contains("pub fn trf"),
        "缺 trf 带参模板查找 ✓（R-166 ✓）"
    );
}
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
    // 3000B 窗口收在字符边界上（字节切片落进多字节字符内会 panic——UTF-8 安全收口）。
    let mut close_end = (close_at + 3000).min(build.len());
    while close_end > close_at && !build.is_char_boundary(close_end) {
        close_end -= 1;
    }
    let close_body = &build[close_at..close_end];
    assert!(
        close_body.contains("write_window_size"),
        "close_request 真退出分支未落盘窗口尺寸 ✗（R-169 ✓）"
    );
    // 「退出后任务栏图标残留」根修：exit_app 必须走 win 直引用取 GApplication，
    // 不得再经 stack.root() 层级绕行（链中任一步 None → quit 静默落空且无日志）。
    assert!(
        exit_body.contains("self.win.application()"),
        "exit_app 未用窗口直引用取 GApplication ✗（任务栏图标残留根修）"
    );
    assert!(
        !exit_body.contains("stack") && !exit_body.contains("downcast"),
        "exit_app 仍走 stack.root() 绕行 ✗（任务栏图标残留根修）"
    );
    // 退化透明化：托盘不可用的 X 关闭分支必须留用户可见反馈（logsink 一行）。
    assert!(
        close_body.contains("minimize_to_taskbar_fallback"),
        "close_request 退化分支缺用户反馈 ✗（透明化：托盘不可用→最小化需留痕）"
    );
    let wp = include_str!("ui/watch_panel.rs");
    assert!(
        wp.contains("fn write_window_size"),
        "缺 write_window_size helper ✓（R-169 ✓）"
    );
}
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
#[test]
fn p10_new_copy_keys_present_in_both_tables() {
    // P10 Moonlight 风格化新文案：双表同键（i18n 通用对账之外单独点名，
    // 防磁贴/配对卡/图标轨/药丸的新键被单侧遗漏）。
    let zh = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("locales/zh-CN.json"),
    )
    .unwrap();
    let en = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("locales/en.json"),
    )
    .unwrap();
    for key in [
        "nav.watch",
        "nav.apps",
        "apps.title",
        "apps.subtitle",
        "apps.empty",
        // 二期②d：应用目录管理页新文案（双表同键）。
        "apps.list_title",
        "apps.add_title",
        "apps.name_label",
        "apps.ph.name",
        // P10-A（应用目录对齐 Moonlight）：command/工作目录表单文案。
        "apps.cmd_label",
        "apps.ph.cmd",
        "apps.wd_label",
        "apps.ph.wd",
        "apps.browse",
        "apps.hint_label",
        "apps.ph.hint",
        "apps.artwork_label",
        "apps.ph.artwork",
        "apps.artwork_clear",
        "apps.add_submit",
        "apps.added",
        "apps.removed",
        "apps.del_tip",
        // P10-A 编辑态文案（双表同键）。
        "apps.edit",
        "apps.edit_tip",
        "apps.save",
        "apps.updated",
        "apps.editing",
        "apps.row_wd",
        "apps.dlg.wd",
        "apps.artwork_missing",
        "apps.row_hint",
        "apps.list_failed",
        "apps.dlg.exe",
        "apps.dlg.art",
        "apps.filter.exe",
        "apps.filter.image",
        // 二期②e：AppTile 应用网格新文案（双表同键）。
        "grid.title",
        "grid.subtitle",
        "grid.desktop",
        "grid.querying",
        "grid.empty",
        "grid.fallback_pill",
        "grid.launching",
        "grid.launch_failed",
        "grid.launch_rejected",
        "grid.launch_timeout",
        "grid.launch_send_failed",
        "grid.catalog_loaded",
        "status.grid_picking",
        "pair.title",
        "btn.cancel",
        "sec.diag",
        "tip.stream_settings",
        "tile.tooltip",
        "tile.status.online",
        "tile.status.connected",
        "tile.status.offline",
    ] {
        let needle = format!("\"{key}\"");
        assert!(zh.contains(&needle), "zh-CN 缺新键 {key}");
        assert!(en.contains(&needle), "en 缺新键 {key}");
    }
}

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

/// P10 v2.1（规范 §3.1 视图切换，用户要求 2026-12-17）：首页设备列表
/// 平铺 ⇄ 列表——入口分段在位、双模式渲染接线、config 持久化 + 启动恢复、
/// 双语词条在位。色板/布局口径由 theme_palette_tests 与静态 CSS 钉死；本测试
/// 钉 twin 侧接线（源码文本断言，循主题分段测试同款风格）。
#[test]
fn device_list_view_toggle_segment_and_wiring() {
    let cp = include_str!("ui/connect_panel.rs");
    // ① 入口在位：页头右侧与刷新同行的两态分段（网格/列表字形 + 胶囊形态）。
    assert!(
        cp.contains("view_seg_tile") && cp.contains("view_seg_list"),
        "首页缺视图切换分段（view_seg_tile/view_seg_list）✓"
    );
    assert!(
        cp.contains("head.append(&view_seg)"),
        "视图切换分段未置页头右侧（与刷新同行）✓"
    );
    assert!(
        cp.contains("seg-btn-on")
            && cp.contains("VIEW_TILE_GLYPH")
            && cp.contains("VIEW_LIST_GLYPH"),
        "分段未循 §3.4 胶囊形态（seg-btn-on）或缺网格/列表字形 ✓"
    );
    // ② 双模式渲染：stack 切换平铺 FlowBox / 行容器；模式进重建签名。
    assert!(
        cp.contains("device_view_stack") && cp.contains("device_rows"),
        "首页缺平铺/列表双容器（device_view_stack/device_rows）✓"
    );
    assert!(
        cp.contains("set_visible_child_name") && cp.contains("child_by_name(\"device_rows\")"),
        "重建未按模式切换视图容器 ✓"
    );
    assert!(
        cp.contains("host_row") && cp.contains("\"host-row\"") && cp.contains("row-entry"),
        "列表模式缺行式控件（状态点+名称+地址+入口）✓"
    );
    // ③ 持久化接线：点击 → 写 config.device_list_tile + save（失败告警）+ 即时
    //    重渲染；高亮单一事实源 = config（无第二份状态）；模式进签名（切换必重渲染）。
    assert!(
        cp.contains("cfg.device_list_tile = tile")
            && cp.contains("cfg.save()")
            && cp.contains("log.view_save_failed"),
        "视图切换未写 config 或缺持久化失败提示 ✓"
    );
    assert!(
        cp.contains("app_hl.config.borrow().device_list_tile"),
        "分段高亮未由 config.device_list_tile 驱动 ✓"
    );
    assert!(
        cp.contains("if list_mode { \"list\" } else { \"tile\" }"),
        "重建签名未含视图模式（切换将不触发重渲染）✓"
    );
    // ④ 启动恢复：首轮重建读 config.device_list_tile 定初始模式；core 侧 serde
    //    默认（旧配置缺字段 = 平铺）由 core config 测试钉死（缺字段默认 true）。
    let core_cfg = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../crates/hermitix-core/src/config.rs"),
    )
    .unwrap();
    assert!(
        core_cfg.contains("pub device_list_tile: bool")
            && core_cfg.contains("default_device_list_tile"),
        "core config 缺 device_list_tile 字段或默认函数 ✓"
    );
    let core_test = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../crates/hermitix-core/src/config/config_tests.rs"),
    )
    .unwrap();
    assert!(
        core_test.contains("device_list_view_defaults_to_tile_and_roundtrips"),
        "core 缺旧配置默认平铺测试 ✓"
    );
    // ⑤ zh+en 双表词条在位。
    let zh = include_str!("../locales/zh-CN.json");
    let en = include_str!("../locales/en.json");
    for key in ["view.grid", "view.list", "log.view_save_failed"] {
        assert!(zh.contains(&format!("\"{key}\"")), "zh 表缺 {key} ✓");
        assert!(en.contains(&format!("\"{key}\"")), "en 表缺 {key} ✓");
    }
}

/// P10 v3.1（规范 §3.6 背景图片，用户要求 2026-12-17）：首页背景图片——设置入口行、
/// 复制/清除接线、首页 .home-bg 渲染层、主题联动 scrim 更新、双语词条在位
///（源码文本断言，循视图切换测试同款风格纪律）。
#[test]
fn home_background_image_entry_wiring() {
    let sg = include_str!("ui/settings_general.rs");
    // ① 入口在位：通用组背景图片行（标题 + 状态行 + 选择/清除两钮）。
    assert!(
        sg.contains("lbl.bg_image")
            && sg.contains("btn.bg_pick")
            && sg.contains("btn.bg_clear")
            && sg.contains("bg_image_status"),
        "设置通用组缺背景图片行（标题/状态/选择/清除）✓"
    );
    // ② 存储 = 复制入应用数据目录（非移动、无 config 字段）；清除 = 删文件。
    assert!(
        sg.contains("background::install(&path)") && sg.contains("background::clear()"),
        "背景图片行缺复制/清除接线 ✓"
    );
    // ③ 文件选择 = 原生对话框异步（FileChooserNative run_async——gtk4-rs 0.11
    //    v4_6+v4_8 未导出 FileDialog，与 apps_panel pick_file 同选型）。
    assert!(
        sg.contains("FileChooserNative::new") && sg.contains("run_async"),
        "选图未走原生对话框异步 ✓"
    );
    // ④ 渲染层：首页根容器 .home-bg（background.rs 物化 cover + scrim）；
    //    无图 = 空 CSS = 零回归。
    let cp = include_str!("ui/connect_panel.rs");
    assert!(
        cp.contains("add_css_class(\"home-bg\")") && cp.contains("home_bg_root"),
        "首页根容器未挂背景层（.home-bg）✓"
    );
    let bg = include_str!("ui/background.rs");
    assert!(
        bg.contains("home-background")
            && bg.contains("background-size: cover")
            && bg.contains("file:///"),
        "背景模块缺复制干名/cover 语义/文件 url ✓"
    );
    assert!(
        bg.contains("return String::new();"),
        "无图必须产出空 CSS（零回归口径）✓"
    );
    // ⑤ 主题联动：apply_theme 回调 background::apply（scrim 随亮暗板更新）。
    let th = include_str!("theme.rs");
    assert!(
        th.contains("crate::ui::background::apply();"),
        "apply_theme 未刷新背景层 scrim ✓"
    );
    // ⑥ zh+en 双表词条在位。
    let zh = include_str!("../locales/zh-CN.json");
    let en = include_str!("../locales/en.json");
    for key in [
        "lbl.bg_image",
        "btn.bg_pick",
        "btn.bg_clear",
        "status.bg_none",
        "status.bg_set",
        "tip.bg_image",
        "dlg.bg_pick_title",
        "dlg.bg_pick_filter",
        "notice.bg_saved",
        "notice.bg_cleared",
        "err.bg_install_failed",
    ] {
        assert!(zh.contains(&format!("\"{key}\"")), "zh 表缺 {key} ✓");
        assert!(en.contains(&format!("\"{key}\"")), "en 表缺 {key} ✓");
    }
}
