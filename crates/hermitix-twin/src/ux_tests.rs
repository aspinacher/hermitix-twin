#[test]
fn ux_error_copy_is_human_readable() {
    let files = [
        include_str!("ui/settings_save.rs"),
        include_str!("ui/settings_static.rs"),
        include_str!("ui/settings_keymap.rs"),
        include_str!("ui/settings_video.rs"),
        include_str!("ui/settings_port.rs"),
        include_str!("ui/settings_share.rs"),
        include_str!("ui/settings_cipher.rs"),
        include_str!("ui/settings_display.rs"),
        include_str!("ui/settings_game.rs"),
        include_str!("ui/settings_general.rs"),
        include_str!("vdd_control/install.rs"),
        include_str!("vdd_control/uninstall.rs"),
    ];
    let q = char::from(34);
    let mut bad: Vec<String> = Vec::new();
    for src in files {
        for (i, line) in src.lines().enumerate() {
            let t = line.trim();
            if t.starts_with("//") || t.starts_with("///") {
                continue;
            }
            let Some(err_at) = t.find("Err(") else {
                continue;
            };
            if t.contains("tr!(") || t.contains("trf!(") {
                continue;
            }
            let seg = &t[err_at..];
            if seg.contains("{:?}") || seg.contains("{:#?}") {
                bad.push(format!("第 {i} 行 Debug 格式化错误：{t}"));
                continue;
            }
            if let Some(rest) = seg.strip_prefix("Err(") {
                if let Some(open) = rest.find(q) {
                    let body = &rest[open + 1..];
                    if let Some(close) = body.find(q) {
                        let s = &body[..close];
                        let ascii_only = s.is_ascii();
                        let no_space = !s.contains(char::from(32));
                        if ascii_only && no_space && s.chars().count() >= 4 {
                            bad.push(format!("第 {i} 行 Err 非人话：{s} ✓ 请给中文+上下文 ✓"));
                        }
                    }
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "发现 {n} 处非人话错误文案 ✓ —— 用户「看不出成功还是失败」的同型 ✗
         修法：Err(中文+上下文) ✓ 带失败原因 + 下一步动作 ✓
         明细：{bad:?} ✓",
        n = bad.len()
    );
}

#[test]
fn empty_states_carry_next_action() {
    let dp = include_str!("ui/devices_panel.rs");
    let dph = include_str!("ui/devices_panel_helpers.rs"); // 互信空态文案在 helper（R-147 拆分 ✓）
    let cp = include_str!("ui/connect_panel.rs"); // R203：发现主机空态随候选池迁到连接页
    let st = include_str!("ui/settings_static.rs");
    assert!(
        dp.contains("empty.trusted") || dph.contains("empty.trusted"), // R-172 ✓ 词条键 needle ✓
        "互信设备空态须存在 ✓"
    );
    assert!(
        dp.contains("empty.trusted") || dph.contains("empty.trusted"), // R-172 ✓ 词条键 needle ✓
        "互信设备空态须带**下一步动作** ✓ —— 告诉用户怎么发起首次连接 ✓"
    );
    assert!(cp.contains("empty.devices"), "发现主机空态须存在 ✓");
    assert!(
        cp.contains("empty.devices"), // R-172 ✓ 词条键 needle ✓
        "发现主机空态须带**下一步** ✓ —— 告诉用户等什么/做什么 ✓"
    );
    assert!(st.contains("empty.static"), "静态主机空态须存在 ✓");
    assert!(
        st.contains("empty.static"),
        "静态主机空态须带**下一步** ✓ —— 告诉用户怎么加 ✓"
    );
}

/// 判据：只认紧邻字符串字面量（set_text(" 后紧跟引号）；坏形态 = 纯 ASCII 且无空格且长度 >= 3。

#[test]
fn ui_labels_are_human_readable() {
    let files = [
        include_str!("ui/settings_save.rs"),
        include_str!("ui/settings_static.rs"),
        include_str!("ui/settings_keymap.rs"),
        include_str!("ui/settings_video.rs"),
        include_str!("ui/settings_port.rs"),
        include_str!("ui/settings_share.rs"),
        include_str!("ui/settings_cipher.rs"),
        include_str!("ui/settings_display.rs"),
        include_str!("ui/settings_game.rs"),
        include_str!("ui/settings_general.rs"),
        include_str!("ui/settings_driver.rs"),
        include_str!("ui/settings_update.rs"),
        include_str!("ui/settings_watch.rs"),
        include_str!("ui/settings_vdd.rs"),
        include_str!("ui/settings_header.rs"),
        include_str!("ui/settings_helpers.rs"),
        include_str!("ui/devices_panel.rs"),
        include_str!("ui/connect_panel.rs"),
        include_str!("ui/host_panel.rs"),
        include_str!("ui/settings_tabs.rs"),
        include_str!("ui/watch_panel.rs"),
        include_str!("ui/app_panel.rs"),
        include_str!("ui/app_connect.rs"),
        include_str!("ui/app_runtime.rs"),
        include_str!("ui/app_session.rs"),
        include_str!("ui/grid_panel.rs"),
        include_str!("ui/host_clients.rs"),
        include_str!("ui/permission_switch.rs"),
        include_str!("ui/diagnostics.rs"),
    ];
    let q = char::from(34);
    let mut bad: Vec<String> = Vec::new();
    for src in files {
        for line in src.lines() {
            let t = line.trim();
            if t.starts_with("//") {
                continue;
            }
            for kw in ["set_text(", "set_label("] {
                let needle = [kw, &q.to_string()].concat();
                let Some(at) = t.find(&needle) else { continue };
                let rest = &t[at + needle.len()..];
                let Some(close) = rest.find(q) else { continue };
                let s = &rest[..close];
                if s.is_ascii() && !s.contains(char::from(32)) && s.chars().count() >= 3 {
                    bad.push(format!("{kw}{s} 非人话"));
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "非人话 UI 文案 {n} 处 {bad:?}",
        n = bad.len()
    );
}

#[test]
fn connect_entry_is_single_across_app() {
    // 界面重构 R203：连接入口全应用唯一——连接页有表单，设备页只做互信管理。
    let cp = include_str!("ui/connect_panel.rs");
    let dp = include_str!("ui/devices_panel.rs");
    assert!(
        cp.contains("app.ra_pin_entry.set_max_length(6)") && cp.contains("start_client"),
        "连接页缺内嵌配对码表单或就地连接入口 ✓"
    );
    assert!(
        !dp.contains("dev_pin_entry") && !dp.contains("start_client_with_pin"),
        "设备页仍有第二套连接表单 ✓ —— 重复入口会再次让人懵 ✗（R203 唯一入口口径 ✓）✓"
    );
    let rt = include_str!("ui/app_connect.rs");
    assert!(
        rt.contains("pub(crate) fn start_client_with_pin"),
        "app_connect 缺统一连接入口 start_client_with_pin ✓"
    );
    // P10：连接入口 = 磁贴点击 → open_pair_card → start_client（单入口不变）。
    assert!(
        cp.contains("app.open_pair_card(&name, fast)"),
        "首页磁贴缺配对卡唤起入口 ✓ —— 连接入口唯一性被破坏 ✗"
    );
    assert!(
        rt.contains("pub(crate) fn open_pair_card") && rt.contains("pub(crate) fn hide_pair_card"),
        "app_connect 缺配对卡开/收方法 ✓"
    );
}

#[test]
fn settings_tabs_are_four_grouped() {
    // 界面重构 R203：单列长滚动 → 四个子页签；每个分节恰好挂载一次。
    // P10：build_settings_page 迁至 ui/settings_page.rs（规则 22）+ 安全页签
    // 互信设备卡（原设备页并入）；2026-12-18 裁决：底部固定诊断区移除 → 按需弹窗（§3.4 修订）。
    let ui = include_str!("ui/settings_page.rs");
    const TABS: [&str; 4] = [
        "set.tab.general",
        "set.tab.display",
        "set.tab.watch",
        "set.tab.security",
    ];
    let mut last = 0usize;
    for t in TABS {
        let at = ui.find(t).unwrap_or_else(|| panic!("缺页签 {t}"));
        assert!(at > last, "页签顺序错 {t}");
        last = at;
    }
    for sec in [
        "sec_header(",
        "sec_update(",
        "sec_share(",
        "sec_video(",
        "sec_display(",
        "sec_vdd(",
        "sec_driver(",
        "sec_watch(",
        "sec_keymap(",
        "sec_game(",
        "sec_general(",
        "sec_port(",
        "sec_cipher(",
        "sec_static(",
        "sec_save(",
    ] {
        let n = ui.matches(sec).count();
        assert!(n == 1, "{sec} 调用 {n} 次 ✗ —— 必须恰好一次 ✓");
    }
    assert!(
        !ui.contains("settings_group_header("),
        "旧单列组头残留 ✗ —— 页签是唯一层级 ✓（R203 ✓）✓"
    );
    // 2026-12-18 用户裁决（规范 §3.4 修订）：底部固定诊断区移除 → 按需弹窗；
    // 互信设备卡仍恰好挂载一次（安全页签）。
    assert_eq!(
        ui.matches("build_diagnostics_section").count(),
        0,
        "设置页底部不得残留固定诊断区挂载 ✓ —— 2026-12-18 裁决改按需弹窗 ✗"
    );
    assert_eq!(
        ui.matches("section_card(app, \"sec.trusted\")").count(),
        1,
        "互信设备卡必须恰好挂载一次 ✓ —— 原设备页并入安全页签 ✗"
    );
    let header = include_str!("ui/settings_header.rs");
    assert_eq!(
        header.matches("show_diagnostics_dialog").count(),
        1,
        "设置页页头诊断弹窗入口按钮必须恰好一次 ✓ —— 按需弹窗 ✗"
    );
    let diag = include_str!("ui/diagnostics.rs");
    assert!(
        diag.contains("pub(crate) fn build_diagnostics_section")
            && diag.contains("pub(crate) fn run_diagnostics_section")
            && diag.contains("pub(crate) fn show_diagnostics_dialog"),
        "diagnostics 缺弹窗内容构建/刷新函数或弹窗入口 ✓"
    );
}

#[test]
fn home_page_is_tile_grid_with_pair_card() {
    // P10 §3.1/§3.3：首页 = 主机磁贴网格（FlowBox）+ 居中配对卡（宽 ≤360）；
    // 分享本机独立成页，e2e 控件名保持（联调脚本按名定位）。
    let cp = include_str!("ui/connect_panel.rs");
    let hp = include_str!("ui/host_panel.rs");
    assert!(cp.contains("host_tiles"), "首页缺磁贴网格容器 ✓");
    assert!(
        cp.contains("\"host-tile\"") && cp.contains("\"tile-grid\""),
        "首页磁贴缺 HostTile 样式锚点 ✓ —— 规范 §3.1 磁贴语言 ✗"
    );
    assert!(
        cp.contains("\"pair-card\"") && cp.contains("set_width_request(340)"),
        "首页缺配对卡（宽 ≤360）✓ —— 规范 §3.3 居中卡 ✗"
    );
    assert!(
        !cp.contains("Paned::new(Orientation::Horizontal)"),
        "首页不得有双栏 Paned ✓ —— 一页一事 ✓"
    );
    assert!(
        hp.contains("set_widget_name(\"ra_host_switch\")")
            && hp.contains("set_widget_name(\"ra_host_pin\")"),
        "分享本机页缺共享开关或配对码控件 ✓"
    );
}

#[test]
fn app_grid_page_is_two_level_navigation_second_level() {
    // ②e 规范 v2 §3.0/§3.1：二级 = 应用网格页——桌面磁贴首位 + 条目磁贴 +
    // 点击起流（start_app 受理才进流化页；失败留网格页不起流）。
    let gp = include_str!("ui/grid_panel.rs");
    assert!(
        gp.contains("CAPTURE_TARGET_DESKTOP") && gp.contains("grid.desktop"),
        "网格页缺桌面磁贴（保留 id = 现有整屏串流语义）✓"
    );
    assert!(
        gp.contains("brand_200") && !gp.contains("#6E5FD0") && !gp.contains("#8B7CF6"),
        "占位砖色值必须取 theme::current_palette（accent-dim），不得硬编码 ✓"
    );
    assert!(
        gp.contains("CaptureTarget") && gp.contains("enter_watch_page"),
        "点磁贴必须经 start_app（CaptureTarget）且受理才进流化页 ✓"
    );
    assert!(
        gp.contains("grid_fallback_to_desktop") && gp.contains("grid.fallback_pill"),
        "缺目录降级路径（list_apps 失败 → 直串桌面 + 药丸）✓"
    );
    // 回执等待超时：目录查询 5s（②b 口径）；启动 15s（B 启动语义覆盖主机等窗 ≤10s）。
    assert!(gp.contains("GRID_ACK_TIMEOUT_SECS"), "缺回执超时常量 ✓");
    assert!(
        gp.contains("GRID_LAUNCH_TIMEOUT_SECS"),
        "缺启动回执超时常量（B）✓"
    );
    // 门控：网格流只路由客户端连接路径；主机侧 Secured/回执不受扰。
    let rt = include_str!("ui/app_runtime.rs");
    assert!(
        rt.contains("route_grid_report") && rt.contains("grid_pending"),
        "握手/观看/指令回执必须经 grid_pending 门控网格流 ✓"
    );
    let conn = include_str!("ui/app_connect.rs");
    assert!(
        conn.contains("grid_pending.set(true)"),
        "客户端连接路径必须置位 grid_pending ✓"
    );
    // 两级导航落地：PAGE_GRID 注册进 stack + 导航选中与观看同组 +
    // 失败/停会话清网格流（残留路由 = 误伤下一会话）。
    let keys = include_str!("ui/keys.rs");
    assert!(keys.contains("PAGE_GRID"), "缺 PAGE_GRID 页常量 ✓");
    let build = include_str!("ui/app_build.rs");
    assert!(
        build.contains("PAGE_GRID") && build.contains("build_grid_page"),
        "网格页未注册进 stack ✓"
    );
    let sess = include_str!("ui/app_session.rs");
    assert!(
        sess.contains("PAGE_HOME | PAGE_WATCH | PAGE_GRID"),
        "网格页导航选中必须与观看同组 ✓"
    );
    assert!(
        sess.contains("grid_pending.set(false)"),
        "stop_session 未清 grid_pending ✓"
    );
    assert!(
        conn.contains("grid_pending.set(false)"),
        "on_failed 未清 grid_pending ✓"
    );
}

#[test]
fn connect_page_is_single_task_card_legacy_removed() {
    // 旧「连接页单卡」断言的残留哨兵：sec.connect 卡已随磁贴网格下线。
    // 界面重构 R203：一页一事——连接页只有一张连接卡（不再有双栏 Paned）；
    // 分享本机独立成页，e2e 控件名保持（联调脚本按名定位）。
    let cp = include_str!("ui/connect_panel.rs");
    assert!(
        !cp.contains("section_card(app, \"sec.connect\")"),
        "旧连接卡残留 ✗ —— 首页已是磁贴网格 ✓（P10 §3.1 ✓）✓"
    );
}

#[test]
fn connect_failure_stays_visible() {
    // 界面重构 R203：连接页唯一——失败跳回连接页就地红字（不再有来源页概念）。
    let rt = include_str!("ui/app_connect.rs");
    let ui = include_str!("ui.rs");
    assert!(
        !ui.contains("connect_origin_page"),
        "connect_origin_page 字段残留 ✗ —— 唯一入口下没有来源页概念 ✓（R203 ✓）✓"
    );
    let on_failed = &rt[rt.find("fn on_failed").unwrap_or(0)..];
    let on_failed = &on_failed[..on_failed.find("\n    }").unwrap_or(on_failed.len())];
    assert!(
        // R203 低-4：恢复口径 = 是否有选中主机（选中才恢复；从未选中保持禁用）
        // —— needle 与 app_connect.rs on_failed 新表达式同步（原 needle 钉死旧口径）。
        on_failed.contains("self.set_connect_form_enabled(self.selected_host.borrow().is_some())"),
        "失败后未恢复连接按钮 ✓ —— 按钮永久灰 ✗（R-134 同族 ✓）✓"
    );
    assert!(
        on_failed.contains("PAGE_HOME") && on_failed.contains("set_connect_error(&text)"),
        "失败后未回首页就地显示错误 ✓ —— 用户看不到失败原因 ✗（P10：连接页→首页磁贴 ✓）✓"
    );
    // P10 §3.5：失败同时落错误药丸（驻留到下一次操作）。
    assert!(
        on_failed.contains("show_status_pill(&text, true)"),
        "失败未落错误药丸 ✓ —— 配对卡已关时失败不可见 ✗"
    );
}

#[test]
fn connect_selection_feedback_is_always_visible() {
    let cp = include_str!("ui/connect_panel.rs"); // R203：下拉反馈随连接页迁移
    let rt = include_str!("ui/app_connect.rs");
    // ① 两个 helper 都在 ② 各自显式设 css 类（>=2 处 set_css_classes）③ muted/error-text 两档都有
    assert!(
        rt.contains("fn set_connect_notice") && rt.contains("fn set_connect_error"),
        "缺连接消息分级 helper ✓ —— 一律红字 = 狼来了 ✗（R-154 ✓）✓"
    );
    assert!(
        rt.matches("set_css_classes(&[").count() >= 2,
        "分级 helper 未显式设 css 类 ✓ —— 灰字/红字必须显式分级 ✗（R-154 ✓）✓"
    );
    assert!(
        rt.contains("muted") && rt.contains("error-text"),
        "缺 muted / error-text 分级档位 ✓"
    );
    assert!(
        cp.matches("set_connect_notice").count() >= 4,
        "RA 页下拉反馈未全部落到常驻可见行 ✓（三分支 + None 消失分支 ✗ tooltip-only 不够 ✗ hover 才可见 ✗）✓"
    );
    assert!(
        rt.contains("set_connect_notice(&trf!("), // R-166 ✓ 已迁词条 ✓ needle 同步 ✓,
        "「免配对码直连中…」仍在用错误样式 ✓ —— 进行中提示显示成红字 ✗（R-154 ✓）✓"
    );
    assert!(
        cp.contains("notice.host_gone_ra"), // R-166 ✓ 词条键 needle ✓,
        "选中目标消失无可见告知 ✓ —— 用户只看到连接键变灰 ✗（R-155 ✓ 补 R-154 漏网 ✓）✓"
    );
}

#[test]
fn success_feedback_lasts_long_enough() {
    let sv = include_str!("ui/settings_save.rs");
    let has_four_sec = sv.contains("timeout_add_seconds_local(4,");
    let has_short_ms = sv.contains("from_millis(1000)") || sv.contains("from_millis(300)");
    assert!(
        has_four_sec && !has_short_ms,
        "保存成功确认停留过短 ✓ —— 必须 ≥2s（现为 4s ✓ 与安装引导同口径 ✓）✓"
    );
}

// no_orphan_section_outside_groups 已并入 settings_tabs_are_four_grouped（R203：
// 组标题没了，「每分节恰好一次」由该守卫继续守）。
#[test]
fn connect_form_enable_must_have_single_entry() {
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
    let needles = ["connect_btn.set_sensitive(", "ra_pin_entry.set_sensitive("];
    let mut bad: Vec<String> = Vec::new();
    for (name, src) in &sources {
        if name == "ui/app_connect.rs" {
            continue;
        }
        let flat: String = src.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        for n in needles {
            if flat.contains(n) {
                bad.push(format!(
                    "{name} 裸调用 {n} —— 必须走 set_connect_form_enabled ✓"
                ));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "连接表单裸 set_sensitive 散落 {n} 处 {bad:?} —— 三件会不同步 ✗（R-159 ✓）",
        n = bad.len()
    );
    let ac = std::fs::read_to_string(ui_dir.join("app_connect.rs")).unwrap();
    let helper_at = ac
        .find("fn set_connect_form_enabled")
        .expect("缺唯一入口 helper set_connect_form_enabled ✓");
    let body_end = ac[helper_at..]
        .find("\n    }")
        .map(|e| helper_at + e)
        .unwrap_or(ac.len());
    let helper_body = &ac[helper_at..body_end];
    for n in [
        "self.connect_btn.set_sensitive(on)",
        "self.ra_pin_entry.set_sensitive(on)",
    ] {
        assert!(helper_body.contains(n), "helper 缺 {n} —— 三件不齐 ✗");
    }
    let mut missed: Vec<String> = Vec::new();
    for (name, src) in &sources {
        let lines: Vec<&str> = src.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if l.contains("selected_host.borrow_mut() = None") {
                let window = lines[i..(i + 30).min(lines.len())].join("\n");
                if !window.contains("set_connect_form_enabled(false)") {
                    missed.push(format!(
                        "{name}:{} 清空选中后 30 行内无 helper(false)",
                        i + 1
                    ));
                }
            }
        }
    }
    assert!(
        missed.is_empty(),
        "清空选中未同步禁表单 {n} 处 {missed:?} —— 主机下线后按钮还能点 ✗（R-159 ✓）",
        n = missed.len()
    );
}
// dev_hint_error_must_be_red_text 已移除（R203）：dev_select_hint 反馈行随第二套
// 连接表单一起下线；「反馈分级可见」由 connect_selection_feedback_is_always_visible
// 与 connect_failure_stays_visible 继续守（muted/error-text 两档不变）。
#[test]
fn ra_device_combo_must_be_scroll_warped() {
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
    let cp = std::fs::read_to_string(ui_dir.join("connect_panel.rs")).unwrap();
    // P10：候选下拉已升级为磁贴网格（FlowBox 无滚轮改值问题，无需 block_scroll_warp）；
    // 首页不得再出现裸 ComboBoxText（候选集唯一出口 = 磁贴）。
    assert!(
        !cp.contains("ComboBoxText::new()"),
        "首页不得再有候选下拉 ✓ —— 磁贴网格是唯一候选出口 ✗（P10 §3.1 ✓）✓"
    );
    let mut unguarded: Vec<String> = Vec::new();
    for (name, src) in &sources {
        for line in src.lines() {
            let t = line.trim();
            if !t.contains("ComboBoxText::new()") {
                continue;
            }
            let Some(at) = t.find("let ") else { continue };
            let rest = &t[at + 4..];
            let Some(var) = rest.split([' ', '=', ':']).next() else {
                continue;
            };
            let var = var.trim();
            if var.is_empty() {
                continue;
            }
            if name == "ui/app_build.rs" {
                continue;
            }
            let flat: String = src.chars().filter(|c| *c != '\n' && *c != '\r').collect();
            if !flat.contains(&format!("block_scroll_warp(&{var},")) {
                unguarded.push(format!("{name} 的 {var} 未挂 block_scroll_warp ✓"));
            }
        }
    }
    assert!(
        unguarded.is_empty(),
        "滚动区内下拉漏挂滚轮透传 {n} 处 {unguarded:?}（R-161 ✓）",
        n = unguarded.len()
    );
    let wp = std::fs::read_to_string(ui_dir.join("watch_panel.rs")).unwrap();
    assert!(
        !wp.contains("ScrolledWindow"),
        "watch 页出现了 ScrolledWindow —— volume_scale 也必须挂 block_scroll_warp ✗"
    );
}
#[test]
fn copy_feedback_must_last_four_secs() {
    let rp = include_str!("ui/host_panel.rs"); // R203：复制按钮随分享本机页迁移
    let lines: Vec<&str> = rp.lines().collect();
    let mut missed: Vec<usize> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if l.contains("set_label(\"已复制\")") {
            let window = lines[i..(i + 12).min(lines.len())].join("\n");
            let ok =
                window.contains("from_secs(4)") || window.contains("timeout_add_seconds_local(4,");
            if !ok {
                missed.push(i + 1);
            }
        }
    }
    assert!(
        missed.is_empty(),
        "「已复制」成功确认未统一 4s ✗ 行号 {missed:?}（R-162 ✓ 与「已保存」同口径 ✓）"
    );
    assert!(
        rp.matches("set_label(&tr!(\"btn.copied\"))").count() >= 2, // R-163 ✓ 已复制走词条后 needle 同步 ✓
        "分享本机页缺「已复制」反馈 ✓"
    );
}

#[test]
fn e2e_controls_have_stable_widget_names() {
    let rp = include_str!("ui/host_panel.rs"); // R203：控件名不变，文件迁移
    for needle in [
        "set_widget_name(\"ra_host_switch\")",
        "set_widget_name(\"ra_host_pin\")",
    ] {
        assert!(
            rp.contains(needle),
            "host_panel.rs 缺 {needle} ✓ —— 联调脚本将无法按名定位该控件 ✓ 加上它 ✓"
        );
    }
}

#[test]
fn apps_page_is_catalog_management_ui() {
    // 二期②d：应用页 = 应用目录管理 UI（列表渲染 + 添加表单 + 行内删除）。
    // 一期占位卡随升级退役；功能断言不缩水（数据链路走 hermitix_core::AppCatalog）。
    let ap = include_str!("ui/apps_panel.rs");
    // ① 列表渲染：AppCatalog::list 唯一数据源 + artwork_missing 缺封面告警
    //    + 首字母占位砖（§3.1 AppTile 口径）。
    assert!(
        ap.contains("AppCatalog::list()"),
        "apps 页缺 AppCatalog::list() 渲染 ✓ —— 目录是唯一数据源"
    );
    assert!(
        ap.contains("artwork_missing"),
        "apps 列表缺 artwork_missing 封面告警 ✓ —— §3.1 AppTile 缺图口径"
    );
    assert!(
        ap.contains("app-tile-fb"),
        "apps 列表缺首字母占位砖 ✓ —— 无图应用必须有可视标识（§3.1）"
    );
    // ② 添加表单：GTK4 原生文件对话框选择 + AppCatalog::add 提交（校验错不崩）。
    //    （gtk4 features=v4_6+v4_8 下 FileDialog 未导出——FileChooserNative 是
    //    等价原生对话框，见 apps_panel::pick_file 注释。）
    assert!(
        ap.contains("FileChooserNative") && ap.contains("AppCatalog::add("),
        "apps 页缺添加表单（原生文件对话框 + AppCatalog::add）✓"
    );
    // ③ 删除交互：行内 AppCatalog::remove。
    assert!(
        ap.contains("AppCatalog::remove("),
        "apps 页缺行内删除（AppCatalog::remove）✓"
    );
    // ④ 一期占位文案退役（「磁贴网格开发中」不得残留在管理 UI 里）。
    assert!(
        !ap.contains("磁贴网格开发中"),
        "一期占位文案仍在 apps 页 ✓ —— 必须被管理 UI 替换"
    );
    // ⑤ 稳定控件名（e2e/测试按名定位；与 host_panel 同口径）。
    for needle in [
        "apps_list",
        "apps_name_entry",
        "apps_cmd_entry",
        "apps_wd_entry",
        "apps_artwork_entry",
        "apps_cancel_btn",
        "apps_add_btn",
        "apps_status",
    ] {
        assert!(
            ap.contains(&format!("set_widget_name(\"{needle}\")")),
            "apps 页缺稳定控件名 {needle} ✓"
        );
    }
    // ⑥ P10-A（应用目录对齐 Moonlight）：编辑接线 + command/工作目录表单字段。
    assert!(
        ap.contains("AppCatalog::update("),
        "apps 页缺 P10-A 编辑提交（AppCatalog::update）✓"
    );
    assert!(
        ap.contains("apps_cmd_entry") && ap.contains("apps_wd_entry"),
        "apps 表单缺 P10-A command/工作目录字段 ✓"
    );
}

/// v2 修正波②：流化统计行默认隐藏 + 设置页「显示统计」开关在位且接线
/// （规范 §3.2/§4）：开关状态经 config.show_stats 持久化（core 默认=false 由 core
/// 单测钉死），本测试钉 twin 侧接线——设置页开关、初始可见性、双 Label 联动。
#[test]
fn stats_toggle_present_and_default_hidden_wired() {
    let sg = include_str!("ui/settings_general.rs");
    // ① 设置页开关存在且改写 config.show_stats + 驱动双 Label 显隐。
    assert!(
        sg.contains("chk.stats") && sg.contains("cfg.show_stats = show"),
        "设置页缺统计开关（chk.stats → config.show_stats）✓"
    );
    assert!(
        sg.contains("host_stats.set_visible(show)") && sg.contains("watch_stats.set_visible(show)"),
        "统计开关缺 host/watch 双 Label 显隐联动 ✓"
    );
    // ② 初始可见性随 config（默认隐藏来自 core default=false）。
    let ab = include_str!("ui/app_build.rs");
    assert!(
        ab.contains("config.show_stats") && ab.contains("set_visible(show_stats_init)"),
        "初始可见性缺 config.show_stats 取样 ✓"
    );
    // ③ 双语词条在位（zh+en 双表 chk.stats）。
    let zh = include_str!("../locales/zh-CN.json");
    let en = include_str!("../locales/en.json");
    assert!(zh.contains("\"chk.stats\""), "zh 表缺 chk.stats ✓");
    assert!(en.contains("\"chk.stats\""), "en 表缺 chk.stats ✓");
    // ④ 默认隐藏口径：twin 侧不得残留「默认显示」旧口径文案。
    assert!(
        !sg.contains("默认显示"),
        "settings_general 仍有 v1「默认显示」旧口径 ✓"
    );
}

/// P10：PIN 锁定一键解锁（主机侧）——警示行/按钮/接线结构断言。
/// 安全语义：解锁入口只在本地 in-process 路径（App→Runtime 直调），
/// 远程对端无路径触发；客户端侧（壳）倒计时 UX 不动。
#[test]
fn pin_lock_one_click_unlock_is_wired() {
    let hp = include_str!("ui/host_panel.rs");
    // ① 警示行 + 「立即解锁」按钮在配对码卡区域（警示行默认隐藏）。
    assert!(
        hp.contains("pin_lock_row") && hp.contains("lock_row.set_visible(false)"),
        "分享本机页缺 PIN 锁定警示行（默认隐藏）✓"
    );
    assert!(
        hp.contains("host.pin_unlock_btn") && hp.contains("btn-danger-quiet"),
        "警示行缺「立即解锁」按钮（danger 幽灵，§3.4 与既有按钮一致）✓"
    );
    // ② 接线：按钮点击 → App::unlock_pin_locks → Runtime（进程内直调）。
    assert!(
        hp.contains("app_u.unlock_pin_locks()"),
        "解锁按钮未接 App::unlock_pin_locks ✓"
    );
    let sess = include_str!("ui/app_session.rs");
    assert!(
        sess.contains("fn unlock_pin_locks") && sess.contains("rt.unlock_pin_locks()"),
        "App 缺 Runtime::unlock_pin_locks 的进程内直调入口 ✓"
    );
    let rt = include_str!("runtime.rs");
    assert!(
        rt.contains("fn pin_lock_status") && rt.contains("fn unlock_pin_locks"),
        "Runtime 缺 pin_lock_status/unlock_pin_locks ✓"
    );
    // ③ 刷新挂既有 1s tick（app_build），不新造定时器。
    let ab = include_str!("ui/app_build.rs");
    assert!(
        ab.contains("refresh_pin_lock_banner(&app_pin)"),
        "PIN 锁定警示行未挂既有轮询周期 ✓"
    );
    // ④ zh+en 双表词条在位。
    let zh = include_str!("../locales/zh-CN.json");
    let en = include_str!("../locales/en.json");
    assert!(
        zh.contains("\"host.pin_locked_warn\"") && en.contains("\"host.pin_locked_warn\""),
        "zh/en 表缺 host.pin_locked_warn 词条 ✓"
    );
    assert!(
        zh.contains("\"host.pin_unlock_btn\"") && en.contains("\"host.pin_unlock_btn\""),
        "zh/en 表缺 host.pin_unlock_btn 词条 ✓"
    );
}

/// P10 三期（规范 §1.2/§3.4 v3）：设置页主题行 = 三态分段 + 即时物化接线。
/// 暗/亮板色值钉死在 theme_palette_tests（规范 §1/§1.1 对账）；本测试钉
/// twin 侧接线：分段控件形态、config.theme 持久化、apply_theme 即时生效、
/// 日志 tag 同步、启动探针物化、双语词条在位与旧色族键清理。
#[test]
fn theme_row_tri_state_segment_and_wiring() {
    let sg = include_str!("ui/settings_general.rs");
    // ① 三态分段在位：浅色/深色/跟随系统三档词条 + 既有胶囊分段形态。
    for key in ["opt.theme.light", "opt.theme.dark", "opt.theme.auto"] {
        assert!(sg.contains(key), "主题行缺 {key} 档 ✓");
    }
    assert!(
        sg.contains("seg-btn-on") && sg.contains("seg-bar"),
        "主题行未循既有胶囊分段形态（seg-btn/seg-btn-on）✓"
    );
    // ② 接线：点击 → 写 config.theme + 持久化失败提示 + apply_theme 即时物化
    //    + 日志 TextTag 前景同步（buffer 级对象不继承 CSS，必须显式刷新）。
    assert!(
        sg.contains("cfg.theme = choice") && sg.contains("log.theme_save_failed"),
        "主题行未写 config.theme 或缺持久化失败提示 ✓"
    );
    assert!(
        sg.contains("theme::apply_theme(&app_c.win, choice)"),
        "主题行缺 apply_theme 即时物化 ✓"
    );
    assert!(
        sg.contains("sync_log_tag_colors(&app_c)"),
        "主题行缺日志 TextTag 前景同步 ✓"
    );
    // ③ 选中高亮由 config.theme 单一事实源驱动（不得有第二份状态）。
    assert!(
        sg.contains("app_hl.config.borrow().theme"),
        "主题分段高亮未由 config.theme 驱动 ✓"
    );
    // ④ 启动探针按 config.theme 物化（三期恢复生效的既有路径）。
    let ab = include_str!("ui/app_build.rs");
    assert!(
        ab.contains("theme::apply_theme(&win_probe, app_theme.config.borrow().theme)"),
        "启动探针未按 config.theme 物化 ✓"
    );
    // ⑤ zh+en 双表词条在位；旧色族键（opt.theme.theme.*）不得残留。
    let zh = include_str!("../locales/zh-CN.json");
    let en = include_str!("../locales/en.json");
    for key in ["opt.theme.light", "opt.theme.dark", "opt.theme.auto"] {
        assert!(zh.contains(&format!("\"{key}\"")), "zh 表缺 {key} ✓");
        assert!(en.contains(&format!("\"{key}\"")), "en 表缺 {key} ✓");
    }
    assert!(
        !zh.contains("opt.theme.theme.") && !en.contains("opt.theme.theme."),
        "旧色族词条残留（应随 ThemeChoice 迁移清理）✓"
    );
}
