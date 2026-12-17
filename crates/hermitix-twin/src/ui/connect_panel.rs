//! connect_panel（P10 §3.1/§3.3：首页磁贴网格 + 居中配对卡）。
//!
//! 本页只做一件事：连接到另一台电脑——主机磁贴网格（唯一入口）+ 点磁贴弹
//! 居中配对卡（6 位码、错误卡内红字、不用系统弹窗）。分享本机在 host_panel.rs，
//! 互信设备管理并入设置页（devices_panel 提供列表重建）；连接入口全应用唯一。
use super::*;

/// 首页：页头（标题/说明 + 发现状态 + 刷新）+ 主机磁贴网格 + 居中配对卡。
pub(crate) fn build_home_page(app: &AppRef) -> gtk4::Widget {
    let overlay = Overlay::new();
    let page = Box::new(Orientation::Vertical, 16);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(20);

    // ---- 页头：标题 + 说明（左），发现状态 + 刷新（右，同排省垂直空间）----
    let head = Box::new(Orientation::Horizontal, 10);
    head.append(&page_header(app, "conn.title", "conn.subtitle"));
    let spacer = Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    head.append(&spacer);
    // 发现状态（发现中/无可用主机/已发现 N 台/发现失败；纯函数出文案）。
    app.ra_disc_status
        .set_ellipsize(gtk4::pango::EllipsizeMode::End);
    app.ra_disc_status.set_max_width_chars(28);
    app.ra_disc_status.set_xalign(1.0);
    app.ra_disc_status.set_css_classes(&["muted"]);
    app.ra_disc_status.set_valign(Align::Center);
    head.append(&app.ra_disc_status);
    let refresh_btn = Button::new();
    app.tr_text({
        let b = refresh_btn.clone();
        move || b.set_label(&tr!("btn.refresh"))
    });
    refresh_btn.set_css_classes(&["flat"]);
    refresh_btn.set_valign(Align::Center);
    head.append(&refresh_btn);
    page.append(&head);
    {
        let app = app.clone();
        refresh_btn.connect_clicked(move |_| refresh_devices(&app));
    }

    // ---- 磁贴网格（§3.1）：圆角磁贴、间距 12、列数随宽度自适应（≤6）----
    let grid = app.host_tiles.clone();
    grid.set_css_classes(&["tile-grid"]);
    grid.set_selection_mode(SelectionMode::Single);
    grid.set_max_children_per_line(6);
    grid.set_min_children_per_line(1);
    grid.set_row_spacing(12);
    grid.set_column_spacing(12);
    grid.set_homogeneous(false);
    grid.set_vexpand(true);
    grid.set_hexpand(true);
    {
        let app = app.clone();
        // 点磁贴 = 选主机 + 弹配对卡（互信未在线项只提示不弹卡）。
        // child-activated 只由用户点击触发（程序化 select_child 不触发）。
        grid.connect_child_activated(move |_, child| {
            if app.dev_syncing.get() {
                return;
            }
            let id = child.widget_name();
            if id.is_empty() {
                return;
            }
            if let Some(name) = id.strip_prefix(COMBO_TRUSTED_PREFIX) {
                // 互信但当前离线：无手动 IP 兜底——提示等对方开启共享后自动出现。
                *app.selected_host.borrow_mut() = None;
                app.set_connect_form_enabled(false);
                let msg = trf!("notice.host_offline_ra", &[("name", name)]);
                child.set_tooltip_text(Some(&msg));
                app.set_connect_notice(&msg);
                app.hide_pair_card();
                return;
            }
            // 静态主机（F-DIS-003）：id=static:addr:port，从配置回查登记条目，
            // 装配 selected_host（port=登记值）后弹卡即就绪（与在线主机同链）。
            if let Some((addr, port)) = parse_static_combo_id(&id) {
                let found = app.config.borrow().static_host_for(&addr, port).cloned();
                match found {
                    Some(h) => {
                        let name = h.name.clone();
                        *app.selected_host.borrow_mut() = Some(DeviceInfo {
                            id: static_combo_id(&h.addr, h.port),
                            name: h.name,
                            addr: h.addr,
                            port: h.port,
                            caps: "role=static".into(),
                            last_seen: 0,
                        });
                        let msg = trf!(
                            "notice.static_picked",
                            &[
                                ("name", &name.to_string()),
                                ("addr", &addr.to_string()),
                                ("port", &port.to_string())
                            ]
                        );
                        child.set_tooltip_text(Some(&msg));
                        app.set_connect_notice(&msg);
                        let fast = TrustStore::load().has_mutual_named(&name);
                        app.open_pair_card(&name, fast);
                    }
                    None => {
                        // 配置已删但磁贴尚未刷新（下一轮 3s 节拍重建会移除）。
                        *app.selected_host.borrow_mut() = None;
                        app.set_connect_form_enabled(false);
                        child.set_tooltip_text(None);
                        app.set_connect_notice(&tr!("notice.selection_cancelled"));
                        app.hide_pair_card();
                    }
                }
                return;
            }
            // 在线主机（id = 地址）：记住选中设备并弹配对卡。
            let addr = id.to_string();
            let found = app
                .devices
                .borrow()
                .iter()
                .find(|d| d.addr == addr)
                .cloned();
            match found {
                Some(d) => {
                    let name = d.name.clone();
                    *app.selected_host.borrow_mut() = Some(d);
                    let msg = trf!(
                        "notice.host_picked",
                        &[("name", &name.to_string()), ("addr", &addr.to_string())]
                    );
                    child.set_tooltip_text(Some(&msg));
                    app.set_connect_notice(&msg);
                    let fast = TrustStore::load().has_mutual_named(&name);
                    app.open_pair_card(&name, fast);
                }
                None => {
                    // 防御分支：点击与 3s 重建之间的竞态（设备刚下线）。
                    *app.selected_host.borrow_mut() = None;
                    app.set_connect_form_enabled(false);
                    let msg = tr!("notice.host_gone_ra");
                    child.set_tooltip_text(Some(&msg));
                    app.set_connect_notice(&msg);
                    app.hide_pair_card();
                }
            }
        });
    }
    let grid_scroll = ScrolledWindow::new();
    grid_scroll.set_child(Some(&grid));
    grid_scroll.set_vexpand(true);
    grid_scroll.set_hexpand(true);
    page.append(&grid_scroll);

    // 空候选提示：一台候选都没有时显示（rebuild_host_tiles 驱动显隐）。
    app.conn_empty_hint.set_xalign(0.0);
    app.conn_empty_hint.set_wrap(true);
    app.conn_empty_hint.set_css_classes(&["muted"]);
    app.conn_empty_hint.set_visible(false);
    app.tr_text({
        let h = app.conn_empty_hint.clone();
        move || h.set_text(&tr!("empty.devices"))
    });
    page.append(&app.conn_empty_hint);

    // 音频开关（观看会话的播放开关；会话中实时生效）。
    page.append(&app.client_audio);

    // 反馈行：notice（muted）/ error（error-text）两档由 helper 显式设类。
    app.client_error.set_wrap(true);
    app.client_error.set_xalign(0.0);
    app.client_error.set_css_classes(&["muted"]);
    page.append(&app.client_error);

    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    overlay.set_child(Some(&scroll));

    // ---- 配对卡（§3.3）：居中卡片对话框（surface、radius 16、宽 ≤360）----
    // 底衬（点击=取消）+ 卡片两层 overlay；错误=卡内 danger 小字，不用系统弹窗。
    let dim = app.pair_dim.clone();
    dim.set_css_classes(&["pair-dim"]);
    dim.set_halign(Align::Fill);
    dim.set_valign(Align::Fill);
    dim.set_visible(false);
    {
        let dim_click = GestureClick::new();
        let app_dim = app.clone();
        dim_click.connect_released(move |_, _n, _x, _y| {
            app_dim.hide_pair_card();
        });
        dim.add_controller(dim_click);
    }
    overlay.add_overlay(&dim);

    let card = app.pair_card.clone();
    card.set_css_classes(&["pair-card"]);
    card.set_width_request(340); // 规范 §3.3：宽 ≤360
    card.set_halign(Align::Center);
    card.set_valign(Align::Center);
    card.set_visible(false);
    // 标题「输入配对码」+ 主机名 + 互信提示 + 6 位输入（等宽、字距）+ 确认/取消。
    let title = Label::new(None);
    title.set_css_classes(&["pair-title"]);
    title.set_xalign(0.0);
    app.tr_text({
        let t = title.clone();
        move || t.set_text(&tr!("pair.title"))
    });
    card.append(&title);
    app.pair_host.set_css_classes(&["pair-host"]);
    app.pair_host.set_xalign(0.0);
    app.pair_host.set_wrap(true);
    app.pair_host.set_widget_name("pair_host_name");
    card.append(&app.pair_host);
    app.pair_fast_hint.set_css_classes(&["muted"]);
    app.pair_fast_hint.set_xalign(0.0);
    app.pair_fast_hint.set_wrap(true);
    app.pair_fast_hint.set_visible(false);
    app.tr_text({
        let h = app.pair_fast_hint.clone();
        move || h.set_text(&tr!("notice.fast_hint"))
    });
    card.append(&app.pair_fast_hint);
    app.ra_pin_entry.set_max_length(6);
    app.ra_pin_entry.set_width_chars(8);
    app.ra_pin_entry.set_css_classes(&["pin-code"]);
    app.ra_pin_entry.set_placeholder_text(Some("——————"));
    app.ra_pin_entry.set_halign(Align::Center);
    app.ra_pin_entry.set_widget_name("ra_pin_entry");
    card.append(&app.ra_pin_entry);
    app.pair_error.set_css_classes(&["pair-error"]);
    app.pair_error.set_xalign(0.0);
    app.pair_error.set_wrap(true);
    app.pair_error.set_visible(false);
    card.append(&app.pair_error);
    let btn_row = Box::new(Orientation::Horizontal, 8);
    btn_row.set_halign(Align::End);
    app.connect_btn.set_css_classes(&["suggested-action"]);
    app.pair_cancel.set_css_classes(&["flat"]);
    app.tr_text({
        let b = app.pair_cancel.clone();
        move || b.set_label(&tr!("btn.cancel"))
    });
    btn_row.append(&app.pair_cancel);
    btn_row.append(&app.connect_btn);
    card.append(&btn_row);
    // 未选中主机时表单不可点（磁贴流下开卡即选中；兜底口径不变）。
    app.set_connect_form_enabled(app.selected_host.borrow().is_some());
    overlay.add_overlay(&card);

    // ---- 接线（每个闭包各自克隆 owned App：'static 要求 + Rc 非 Copy）----
    {
        let app = app.clone();
        let conn_btn = app.connect_btn.clone();
        conn_btn.connect_clicked(move |_| app.start_client());
    }
    // 配对码回车即连接。
    {
        let app = app.clone();
        let pin = app.ra_pin_entry.clone();
        pin.connect_activate(move |_| app.start_client());
    }
    {
        let app = app.clone();
        let cancel = app.pair_cancel.clone();
        cancel.connect_clicked(move |_| app.hide_pair_card());
    }
    // 客户端音频复选框：会话中实时生效。
    {
        let app = app.clone();
        let ca = app.client_audio.clone();
        ca.connect_toggled(move |b| {
            let on = b.is_active();
            app.config.borrow_mut().audio_enabled = on;
            if let Some(rt) = app.runtime.borrow().as_ref() {
                rt.set_audio_enabled(on);
            }
        });
    }

    overlay.into()
}

/// 单块主机磁贴（§3.1 HostTile）：surface 底；主机名（卡片标题级）+ 状态点
/// （success=在线 / accent=已连接 / text2=离线）+ 地址小字；hover/选中由
/// theme CSS 接管（elevated 底 + 2px accent 描边）。addr_text 由调用方格式化
/// （在线/静态 = "addr:port"；互信未在线 = 「—」，地址未知）。
fn host_tile(id: &str, name: &str, addr_text: &str, state: TileState) -> FlowBoxChild {
    let child = FlowBoxChild::new();
    // 磁贴自然高度封顶：FlowBox 单行时子件会被拉伸填满格高，valign=Start
    // 钉住磁贴自身高度（§3.1 磁贴是固定观感的砖块，不是弹性面板）。
    child.set_valign(Align::Start);
    let tile = Box::new(Orientation::Vertical, 6);
    tile.set_valign(Align::Start);
    tile.set_css_classes(&["host-tile"]);
    tile.set_width_request(200);
    tile.set_height_request(92);
    let top = Box::new(Orientation::Horizontal, 8);
    let dot = Label::new(Some("●"));
    dot.set_css_classes(&["tile-dot", state.dot_class()]);
    dot.set_valign(Align::Center);
    top.append(&dot);
    let name_label = Label::new(Some(name));
    name_label.set_css_classes(&["tile-name"]);
    name_label.set_xalign(0.0);
    name_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    name_label.set_hexpand(true);
    top.append(&name_label);
    tile.append(&top);
    let addr_label = Label::new(Some(addr_text));
    addr_label.set_css_classes(&["tile-addr"]);
    addr_label.set_xalign(0.0);
    addr_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    tile.append(&addr_label);
    child.set_child(Some(&tile));
    child.set_widget_name(id);
    // tooltip = 名称 · 地址 · 状态（词条化；状态点的文字出口）。
    child.set_tooltip_text(Some(&trf!(
        "tile.tooltip",
        &[
            ("name", name),
            ("addr", addr_text),
            ("status", &tr!(state.status_key())),
        ]
    )));
    child
}

/// 重建首页磁贴网格：在线主机（id=地址）+ 互信未在线设备（id=trusted:name，
/// 仅状态提示）+ 静态主机（id=static:addr:port，F-DIS-003）。
/// 刷新（每 3s）只在签名变化时重建——避免磁贴闪烁与选中丢失；
/// dev_syncing 守卫屏蔽重建过程中的选中副作用；用户原选中按 id 恢复。
pub(crate) fn rebuild_host_tiles(
    app: &App,
    devices: &[DeviceInfo],
    trusted: &[TrustedEntry],
    statics: &[hermitix_core::config::StaticHost],
) {
    // 签名防抖：候选集未变则整个跳过（含选中恢复）。
    let signature = device_combo_signature(devices, trusted, statics);
    if *app.ra_combo_sig.borrow() == signature {
        return;
    }
    *app.ra_combo_sig.borrow_mut() = signature;
    let prev_selected = app.selected_host.borrow().as_ref().map(tile_id_of);
    let had_prev = prev_selected.is_some();
    app.dev_syncing.set(true);
    while let Some(child) = app.host_tiles.first_child() {
        app.host_tiles.remove(&child);
    }
    // 当前会话目标（accent 状态点）：input_target = "addr:port"。
    let target = app.input_target.borrow().clone();
    let session_on = app.session_active.get();
    let mut rows = 0usize;
    let mut built: Vec<(String, FlowBoxChild)> = Vec::new();
    for d in devices {
        let connected = session_on && target.starts_with(&format!("{}:", d.addr));
        let state = if connected {
            TileState::Connected
        } else {
            TileState::Online
        };
        let addr_text = format!("{}:{}", d.addr, d.port);
        let tile = host_tile(&d.addr, &d.name, &addr_text, state);
        built.push((d.addr.clone(), tile));
        rows += 1;
    }
    for t in trusted {
        if devices.iter().any(|d| d.name == t.name) {
            continue;
        }
        let id = format!("{COMBO_TRUSTED_PREFIX}{}", t.name);
        let tile = host_tile(&id, &t.name, "—", TileState::Offline);
        built.push((id, tile));
        rows += 1;
    }
    for h in statics {
        // 与在线发现条目重合（同地址）时跳过：发现路径优先，避免同机双行。
        if devices.iter().any(|d| d.addr == h.addr) {
            continue;
        }
        let id = static_combo_id(&h.addr, h.port);
        let addr_text = format!("{}:{}", h.addr, h.port);
        let tile = host_tile(&id, &h.name, &addr_text, TileState::Offline);
        built.push((id, tile));
        rows += 1;
    }
    for (_, tile) in &built {
        app.host_tiles.append(tile);
    }
    // 空候选提示：一台都没有时显示（引导等对方开共享/去设置加静态主机）。
    app.conn_empty_hint.set_visible(rows == 0);
    // 恢复原选中（还在候选里）；无有效原选中时置空（连接需要显式选一台——
    // 流程零配置但不隐式自动连接）。存在性复查：互信记录被撤销/静态主机被删
    // 后，旧 id 已无对应行，不能把陈旧选中留给配对卡。
    let keep = prev_selected.filter(|id| {
        if let Some(name) = id.strip_prefix(COMBO_TRUSTED_PREFIX) {
            trusted.iter().any(|t| t.name == name)
        } else if id.starts_with(COMBO_STATIC_PREFIX) {
            statics
                .iter()
                .any(|h| static_combo_id(&h.addr, h.port) == *id)
        } else {
            devices.iter().any(|d| &d.addr == id)
        }
    });
    if keep.is_none() && had_prev {
        // 原选中的主机已消失（下线/被删）：清陈旧选中并禁表单（点连接必失败）。
        *app.selected_host.borrow_mut() = None;
        app.set_connect_form_enabled(false);
        app.set_connect_notice(&tr!("notice.host_offline"));
    }
    if let Some(id) = keep.as_deref() {
        if let Some((_, tile)) = built.iter().find(|(tid, _)| tid == id) {
            app.host_tiles.select_child(tile);
        }
    } else {
        app.host_tiles.unselect_all();
    }
    app.dev_syncing.set(false);
}

/// selected_host → 磁贴 id（在线=地址；与重建时的候选 id 同口径）。
/// 静态主机的 selected_host.id 本身就是 static: 前缀 id；互信未在线不可选。
fn tile_id_of(d: &DeviceInfo) -> String {
    if d.id.starts_with(COMBO_STATIC_PREFIX) {
        d.id.clone()
    } else {
        d.addr.clone()
    }
}

/// 磁贴状态（状态点配色 + tooltip 文案键；§3.1）。
enum TileState {
    /// 发现在线（success 点）。
    Online,
    /// 当前会话目标（accent 点）。
    Connected,
    /// 互信未在线 / 静态未验证（text2 点）。
    Offline,
}

impl TileState {
    fn dot_class(&self) -> &'static str {
        match self {
            TileState::Online => "dot-online",
            TileState::Connected => "dot-connected",
            TileState::Offline => "dot-offline",
        }
    }
    fn status_key(&self) -> &'static str {
        match self {
            TileState::Online => "tile.status.online",
            TileState::Connected => "tile.status.connected",
            TileState::Offline => "tile.status.offline",
        }
    }
}
