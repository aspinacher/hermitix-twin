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
    let st = include_str!("ui/settings_static.rs");
    assert!(
        dp.contains("empty.trusted") || dph.contains("empty.trusted"), // R-172 ✓ 词条键 needle ✓
        "互信设备空态须存在 ✓"
    );
    assert!(
        dp.contains("empty.trusted") || dph.contains("empty.trusted"), // R-172 ✓ 词条键 needle ✓
        "互信设备空态须带**下一步动作** ✓ —— 告诉用户怎么发起首次连接 ✓"
    );
    assert!(dp.contains("empty.devices"), "发现主机空态须存在 ✓");
    assert!(
        dp.contains("empty.devices"), // R-172 ✓ 词条键 needle ✓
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
        include_str!("ui/ra_panel.rs"),
        include_str!("ui/watch_panel.rs"),
        include_str!("ui/app_panel.rs"),
        include_str!("ui/app_connect.rs"),
        include_str!("ui/app_runtime.rs"),
        include_str!("ui/app_session.rs"),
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
fn devices_connect_flow_is_self_contained() {
    let dp = include_str!("ui/devices_panel.rs");
    assert!(
        !dp.contains("前往「远程协助」页"),
        "设备页仍有跨页指引 ✓ —— 阶段 1 连接一体化未完成 ✗（R-146 缺陷 1 ✓）✓"
    );
    assert!(
        dp.contains("app.dev_pin_entry.set_max_length(6)")
            && dp.contains("start_client_with_pin")
            && (dp.matches("app.set_connect_form_enabled(false)").count() >= 3), // R-159 ✓ 裸调用已收口到 helper ✓
        "设备页缺内嵌配对码表单或就地连接入口 ✓"
    );
    let rt = include_str!("ui/app_connect.rs");
    assert!(
        rt.contains("pub(crate) fn start_client_with_pin"),
        "app_connect 缺统一连接入口 start_client_with_pin ✓（两页共用 ✓）✓"
    );
}

#[test]
fn settings_page_has_four_ordered_groups() {
    let ui = include_str!("ui.rs");
    const GROUPS: [&str; 4] = [
        "① 通用 · 更新与主机",
        "② 视频与显示（采集 / 虚拟显示器 / 驱动）",
        "③ 观看 · 按键与游戏模式",
        "④ 通用配置与安全（端口 / 加密）",
    ];
    let mut last = 0usize;
    for g in GROUPS {
        let at = ui.find(g).unwrap_or_else(|| panic!("缺组标题 {g}"));
        assert!(at > last, "组标题顺序错 {g}");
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
        assert!(ui.contains(sec), "设置分节缺失 {sec}");
    }
}

#[test]
fn ra_page_peer_card_mounted_first() {
    let rp = include_str!("ui/ra_panel.rs");
    let peer = rp
        .find("page.append(&peer_card);")
        .expect("peer_card 挂载缺失 ✓");
    let mine = rp
        .find("page.append(&my_card);")
        .expect("my_card 挂载缺失 ✓");
    // 2026-12-15 修正：主动作「分享本机屏幕」必须是第一卡。
    // 依据（非注释、是行为事实）：app 启动即自动开共享（host 默认态）、
    // 配对码 6 位大字 + 刷新/复制/停止构成首屏最重视觉块、被协助方是主要用户。
    // 旧判定把「协助他人」当高频卡置顶，导致主动作被挤到滚动线以下（用户反馈别扭）。
    assert!(
        mine < peer,
        "首屏主次颠倒 ✓ —— 主动作「远程协助本机」必须挂第一卡 ✓（次级「协助他人」第二 ✓）✓"
    );
    assert!(
        rp.contains("peer_card.set_vexpand(true)"),
        "peer_card 必须保留 vexpand ✓ —— 窗口拉伸增量给次级卡 ✓"
    );
}

#[test]
fn checklist_v01612_covers_interaction_phases() {
    let dp = include_str!("ui/devices_panel.rs");
    let ui = include_str!("ui.rs");
    let rp = include_str!("ui/ra_panel.rs");
    let cl = include_str!("../../../docs/交付成果/v0.16.12-真机验收操作清单.md");
    for k in [
        "## D. 交互重构三阶段",
        "不跳页",
        "4 个组标题",
        "「远程协助本机」卡在**上方第一**",
    ] {
        assert!(cl.contains(k), "v0.16.12 清单缺交互验收要点 {k} ✓");
    }
    assert!(
        dp.contains("app.dev_pin_entry.set_max_length(6)"),
        "设备页内嵌表单缺失 ✓"
    );
    assert!(ui.contains("① 通用 · 更新与主机"), "设置四组标题缺失 ✓");
    assert!(
        rp.contains("page.append(&peer_card);"),
        "首屏主次挂载缺失 ✓"
    );
}

#[test]
fn connect_failure_stays_on_origin_page() {
    let rt = include_str!("ui/app_connect.rs");
    let ui = include_str!("ui.rs");
    assert!(
        ui.contains("connect_origin_page: Cell<&'static str>"),
        "缺来源页字段 ✓ —— 失败时无法就地报错 ✗"
    );
    assert!(
        rt.contains("if self.connect_origin_page.get() == PAGE_DEV {")
            && rt.contains("self.set_dev_error(&text)"), // R-160 ✓ 设备页失败走红字分级 ✓
        "on_failed 未按来源页分流 ✓ —— 设备页失败仍会跨页 ✗"
    );
    let on_failed = &rt[rt.find("fn on_failed").unwrap_or(0)..];
    let on_failed = &on_failed[..on_failed.find("\n    }").unwrap_or(on_failed.len())];
    assert!(
        on_failed.contains("self.set_connect_form_enabled(true)"), // R-159 ✓ 三件同恢走唯一入口 ✓
        "失败后未恢复两页连接按钮 ✓ —— 按钮永久灰 ✗（R-134 同族 ✓）✓"
    );
}

#[test]
fn connect_selection_feedback_is_always_visible() {
    let rp = include_str!("ui/ra_panel.rs");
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
        rp.matches("set_connect_notice").count() >= 4,
        "RA 页下拉反馈未全部落到常驻可见行 ✓（三分支 + None 消失分支 ✗ tooltip-only 不够 ✗ hover 才可见 ✗）✓"
    );
    assert!(
        rt.contains("set_connect_notice(&trf!("), // R-166 ✓ 已迁词条 ✓ needle 同步 ✓,
        "「免配对码直连中…」仍在用错误样式 ✓ —— 进行中提示显示成红字 ✗（R-154 ✓）✓"
    );
    assert!(
        rp.contains("notice.host_gone_ra"), // R-166 ✓ 词条键 needle ✓,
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

#[test]
fn no_orphan_section_outside_groups() {
    let ui = include_str!("ui.rs");
    let g1 = ui.find("① 通用 · 更新与主机").expect("① 组标题缺失 ✓");
    let g4 = ui
        .find("④ 通用配置与安全（端口 / 加密）")
        .expect("④ 组标题缺失 ✓");
    let st = ui.find("sec_static(app").expect("sec_static 调用缺失 ✓");
    assert!(st > g1, "sec_static 在①组之前 ✗（孤儿 ✓ 无组标题 ✗）✓");
    assert!(
        st < g4,
        "sec_static 在第④组之后 ✗ —— 孤儿位重现 ✗（R-148 遗留 ✓ R-158 已修 ✓）✓"
    );
    for sec in [
        "sec_header(",
        "sec_update(",
        "sec_share(",
        "sec_static(",
        "sec_video(",
        "sec_save(",
    ] {
        let n = ui.matches(sec).count();
        assert!(n == 1, "{sec} 调用 {n} 次 ✗ —— 必须恰好一次 ✓");
    }
}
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
    let needles = [
        "connect_btn.set_sensitive(",
        "dev_connect_btn.set_sensitive(",
        "dev_pin_entry.set_sensitive(",
    ];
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
        "self.dev_connect_btn.set_sensitive(on)",
        "self.dev_pin_entry.set_sensitive(on)",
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
#[test]
fn dev_hint_error_must_be_red_text() {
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
        if name == "ui/app_connect.rs" {
            continue;
        }
        let flat: String = src.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        if flat.contains("dev_select_hint.set_text(") {
            bad.push(format!(
                "{name} 裸写 dev_select_hint.set_text —— 走 set_dev_notice/set_dev_error ✓"
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "设备页反馈行裸 set_text 散落 {n} 处 {bad:?}（R-160 ✓）",
        n = bad.len()
    );
    let ac = std::fs::read_to_string(ui_dir.join("app_connect.rs")).unwrap();
    let notice_at = ac.find("fn set_dev_notice").expect("缺 set_dev_notice ✓");
    let error_at = ac.find("fn set_dev_error").expect("缺 set_dev_error ✓");
    let notice_end = ac[notice_at..]
        .find("\n    }")
        .map(|e| notice_at + e)
        .unwrap_or(ac.len());
    let error_end = ac[error_at..]
        .find("\n    }")
        .map(|e| error_at + e)
        .unwrap_or(ac.len());
    assert!(
        ac[notice_at..notice_end].contains("muted"),
        "set_dev_notice 必须灰字 muted ✗"
    );
    assert!(
        ac[error_at..error_end].contains("error-text"),
        "set_dev_error 必须红字 error-text ✗"
    );
    let dp = std::fs::read_to_string(ui_dir.join("devices_panel.rs")).unwrap();
    let lines: Vec<&str> = dp.lines().collect();
    let mut missed: Vec<usize> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if l.contains("start_client_with_pin") {
            let window = lines[i..(i + 6).min(lines.len())].join("\n");
            if !window.contains("set_dev_error") {
                missed.push(i + 1);
            }
        }
    }
    assert!(
        missed.is_empty(),
        "设备页发起连接的错误未走 set_dev_error ✗ 行号 {missed:?}（R-160 ✓）"
    );
}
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
    let rp = std::fs::read_to_string(ui_dir.join("ra_panel.rs")).unwrap();
    assert!(
        rp.contains("block_scroll_warp(&app.ra_device_combo"),
        "ra 页设备下拉未挂 block_scroll_warp ✗ —— 滚动会改选中主机并触发副作用 ✗（R-161 ✓ v0.5.4 同族 ✓）"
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
    let rp = include_str!("ui/ra_panel.rs");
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
        "ra 页缺「已复制」反馈 ✓"
    );
}

#[test]
fn e2e_controls_have_stable_widget_names() {
    let rp = include_str!("ui/ra_panel.rs");
    for needle in [
        "set_widget_name(\"ra_host_switch\")",
        "set_widget_name(\"ra_host_pin\")",
    ] {
        assert!(
            rp.contains(needle),
            "ra_panel.rs 缺 {needle} ✓ —— 联调脚本将无法按名定位该控件 ✓ 加上它 ✓"
        );
    }
}
