//! connect_panel（P10 §3.1/§3.3：首页磁贴网格 + 居中配对卡）。
//!
//! 本页只做一件事：连接到另一台电脑——主机磁贴网格（唯一入口）+ 点磁贴弹
//! 居中配对卡（6 位码、错误卡内红字、不用系统弹窗）。分享本机在 host_panel.rs，
//! 互信设备管理并入设置页（devices_panel 提供列表重建）；连接入口全应用唯一。
use super::*;

/// 视图切换分段字形（§3.1 v2.1）：井字格 = 平铺；三横杠 = 列表。字形与语言无关，
/// 语义由 tooltip 词条承载（view.grid / view.list）。
const VIEW_TILE_GLYPH: &str = "▦";
const VIEW_LIST_GLYPH: &str = "☰";

/// 首页：页头工具行（治理 wave G2：单行 16px 标题 + 发现状态 + 刷新 +
/// 视图切换分段；G4 音频开关并入同排，≤40px）+ 内容容器（主机磁贴网格/列表
/// §3.1 v2.1 两态默认平铺 + 空提示 + 错误行；G4 扁平化：视图栈无内层滚动，
/// 页级滚动单层）+ 居中配对卡。
pub(crate) fn build_home_page(app: &AppRef) -> gtk4::Widget {
    let overlay = Overlay::new();
    let page = Box::new(Orientation::Vertical, 16);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(20);

    // ---- 页头工具行（G2 L2）：标题 + 发现状态 + 刷新 + 视图分段，同排单行 ----
    let head = Box::new(Orientation::Horizontal, 10);
    head.append(&page_header(app, "conn.title"));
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
    // ---- 视图切换（§3.1 v2.1，用户要求 2026-12-17）：平铺 ⇄ 列表两态分段 ----
    // 入口 = 页头右侧与刷新同行；胶囊分段形态循 §3.4（seg-btn/seg-btn-on）；
    // 高亮单一事实源 = config.device_list_tile（点击落盘即重绘，无第二份状态）。
    let view_seg = Box::new(Orientation::Horizontal, 4);
    view_seg.set_css_classes(&["seg-bar", "view-seg"]);
    view_seg.set_valign(Align::Center);
    let tile_btn = Button::new();
    tile_btn.set_widget_name("view_seg_tile");
    tile_btn.set_label(VIEW_TILE_GLYPH);
    let list_btn = Button::new();
    list_btn.set_widget_name("view_seg_list");
    list_btn.set_label(VIEW_LIST_GLYPH);
    view_seg.append(&tile_btn);
    view_seg.append(&list_btn);
    // 语言热切换：tooltip 随当前语言重设（tr_text 登记即执行一次）。
    app.tr_text({
        let b = tile_btn.clone();
        move || b.set_tooltip_text(Some(&tr!("view.grid")))
    });
    app.tr_text({
        let b = list_btn.clone();
        move || b.set_tooltip_text(Some(&tr!("view.list")))
    });
    let highlight: Rc<dyn Fn()> = {
        let app_hl = app.clone();
        let tb = tile_btn.clone();
        let lb = list_btn.clone();
        Rc::new(move || {
            let tile = app_hl.config.borrow().device_list_tile;
            let mut tc: Vec<&str> = vec!["seg-btn"];
            let mut lc: Vec<&str> = vec!["seg-btn"];
            if tile {
                tc.push("seg-btn-on");
            } else {
                lc.push("seg-btn-on");
            }
            tb.set_css_classes(&tc);
            lb.set_css_classes(&lc);
        })
    };
    {
        let app_c = app.clone();
        let hl = highlight.clone();
        tile_btn.connect_clicked(move |_| set_view_mode(&app_c, true, &hl));
    }
    {
        let app_c = app.clone();
        let hl = highlight.clone();
        list_btn.connect_clicked(move |_| set_view_mode(&app_c, false, &hl));
    }
    // 初始高亮 + 语言热切换重绘（tr_text 登记即执行一次；settings_general
    // 主题分段同款模式——高亮态以 config 为单一事实源）。
    app.tr_text({
        let hl = highlight.clone();
        move || hl()
    });
    head.append(&view_seg);
    // 音频开关（G4 孤儿归位，割裂源⑦）：并入页头行（与刷新/视图分段同排）；
    // 会话中实时生效的 toggled 接线不变（见本函数尾部接线段）。
    app.client_audio.set_valign(Align::Center);
    head.append(&app.client_audio);
    page.append(&head);
    {
        let app = app.clone();
        refresh_btn.connect_clicked(move |_| refresh_devices(&app));
    }
    // 调试专用视觉 QA 钩子（HT_UI_SHOT=viewswitch，与 grid_panel/app_build 同
    // 纪律）：页构建后（默认平铺）1.5s 程序化点击「列表」档——走通应用内切换
    // → config 持久化 → 即时重渲染全链，截图 runner 抓切换后的列表视图。
    // release 构建整体剔除。
    #[cfg(debug_assertions)]
    if std::env::var("HT_UI_SHOT").as_deref() == Ok("viewswitch") {
        let lb = list_btn.clone();
        glib::timeout_add_local(Duration::from_millis(1500), move || {
            // 程序化点击：直接发 clicked 信号（走真实点击同一处理链）。
            lb.emit_by_name::<()>("clicked", &[]);
            glib::ControlFlow::Break
        });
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
            pick_candidate(
                &app,
                child.upcast_ref::<gtk4::Widget>(),
                &child.widget_name(),
            );
        });
    }
    // 视图容器（§3.1 v2.1）：stack 切换平铺 FlowBox / 列表行容器（device_rows）；
    // rebuild_host_tiles 经 host_tiles.parent() 找到它并切换可见子（页只构建一次，
    // 容器与页同生命期——App 不新增字段）。
    let list_box = Box::new(Orientation::Vertical, 4);
    list_box.set_widget_name("device_rows");
    list_box.set_css_classes(&["device-rows"]);
    list_box.set_vexpand(true);
    let view_stack = Stack::new();
    view_stack.set_widget_name("device_view_stack");
    view_stack.add_named(&grid, Some("grid"));
    view_stack.add_named(&list_box, Some("list"));

    // ---- 内容容器（G4 割裂源⑦孤儿归位 + 扁平化）----
    // 视图栈 + 空提示 + 错误行同容器——三件不再裸挂页 Box（消除无容器漂浮）。
    // 视图栈不再带内层 ScrolledWindow：页级滚动（home_bg_root）为唯一滚动层，
    // 长列表照常滚动（R2 零回归）。
    let content = Box::new(Orientation::Vertical, 8);
    content.set_widget_name("home_content");
    content.set_vexpand(true);
    content.append(&view_stack);

    // 空候选提示：一台候选都没有时显示（rebuild_host_tiles 驱动显隐）。
    // G4 空状态去重：本行是空态文案的唯一完整版（右上状态行不再重复截断版）。
    app.conn_empty_hint.set_xalign(0.0);
    app.conn_empty_hint.set_wrap(true);
    app.conn_empty_hint.set_css_classes(&["muted"]);
    app.conn_empty_hint.set_visible(false);
    // v0.17.2 缺陷波 F3①：空态提示贴底悬空 → 内容区视觉居中（vexpand 承接
    // 剩余高度 + valign 居中），与整体版式协调；有候选时本行隐藏零影响。
    app.conn_empty_hint.set_valign(Align::Center);
    app.conn_empty_hint.set_vexpand(true);
    app.tr_text({
        let h = app.conn_empty_hint.clone();
        move || h.set_text(&tr!("empty.devices"))
    });
    content.append(&app.conn_empty_hint);

    // 反馈行：notice（muted）/ error（error-text）两档由 helper 显式设类。
    app.client_error.set_wrap(true);
    app.client_error.set_xalign(0.0);
    app.client_error.set_css_classes(&["muted"]);
    content.append(&app.client_error);
    page.append(&content);

    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    // 规范 §3.6 背景图层：首页根容器挂 .home-bg——background.rs 物化显示级 CSS
    // （图片 cover + scrim 可读性保护）；无图 = 无规则 = 现状 palette 背景零回归。
    scroll.set_widget_name("home_bg_root");
    scroll.add_css_class("home-bg");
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

/// 磁贴/行点击 = 选主机 + 弹配对卡（§3.1；平铺 child_activated 与列表行点击
/// 共用——同一口径）。互信未在线项只提示不弹卡；child = 被点磁贴/行（tooltip
/// 同步更新）；id 口径 = 候选 id（在线=地址；互信=trusted:name；静态=static:…）。
fn pick_candidate(app: &App, child: &gtk4::Widget, id: &str) {
    if app.dev_syncing.get() || id.is_empty() {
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
    if let Some((addr, port)) = parse_static_combo_id(id) {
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
}

/// 单块主机磁贴（§3.1 HostTile）：surface 底；主机名（卡片标题级）+ 状态点
/// （success=在线 / accent=已连接 / text2=离线）+ 地址小字；默认无常驻边框，
/// hover/选中由 theme CSS 接管（hover = elevated 底 + 强描边 / 选中 = elevated 底 +
/// accent 描边——治理 wave G3 边框减密）。addr_text 由调用方格式化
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

/// 单行主机会话行（§3.1 v2.1 列表模式）：状态点 + 名称 + 地址小字 + 连接入口；
/// 行 = surface 底按钮（整行可点 = 与磁贴点击同口径），信息密度优先。addr_text
/// 由调用方格式化（与 host_tile 同口径：在线/静态 = "addr:port"；互信 = 「—」）。
fn host_row(id: &str, name: &str, addr_text: &str, state: TileState) -> Button {
    let row = Button::new();
    row.set_css_classes(&["host-row"]);
    row.set_widget_name(id);
    let bar = Box::new(Orientation::Horizontal, 10);
    let dot = Label::new(Some("●"));
    dot.set_css_classes(&["tile-dot", state.dot_class()]);
    bar.append(&dot);
    let name_label = Label::new(Some(name));
    name_label.set_css_classes(&["row-name"]);
    name_label.set_xalign(0.0);
    name_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    name_label.set_hexpand(true);
    bar.append(&name_label);
    let addr_label = Label::new(Some(addr_text));
    addr_label.set_css_classes(&["row-addr"]);
    addr_label.set_xalign(1.0);
    addr_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    bar.append(&addr_label);
    // 连接入口（accent 小字）：整行即入口，此标签是视觉提示（词条构建期查表，
    // 语言热切换随下次重建生效——与互信列表行同纪律）。
    let entry = Label::new(Some(&tr!("btn.connect")));
    entry.set_css_classes(&["row-entry"]);
    bar.append(&entry);
    row.set_child(Some(&bar));
    // tooltip = 名称 · 地址 · 状态（与磁贴同口径；状态点的文字出口）。
    row.set_tooltip_text(Some(&trf!(
        "tile.tooltip",
        &[
            ("name", name),
            ("addr", addr_text),
            ("status", &tr!(state.status_key())),
        ]
    )));
    row
}

/// 列表行点击接线：整行 = 选主机入口（与磁贴 child_activated 同口径，pick_candidate
/// 共用）。rebuild 类函数只拿到 &App，闭包需 'static AppRef → 从 self_ref 取克隆
/// （与互信列表行接线同款模式）。
fn wire_row_click(app: &App, row: &Button) {
    let app_row = app
        .self_ref
        .borrow()
        .as_ref()
        .expect("App 自引用未初始化（build 时即应写入）")
        .clone();
    // 闭包需 'static：克隆行所有权移入（调用方保留原行用于容器 append）；独立
    // 绑定避开「接收者借用 vs 闭包移动同名」冲突。
    let row_owned = row.clone();
    row.connect_clicked(move |_| {
        let id = row_owned.widget_name().to_string();
        pick_candidate(&app_row, row_owned.upcast_ref::<gtk4::Widget>(), &id);
    });
}

/// 视图切换（§3.1 v2.1）：写 config + 持久化 + 即时重渲染。幂等（点中已选档
/// 不动）；持久化失败只告警不阻断（视图偏好可丢，不阻塞连接主链）。highlight =
/// 分段高亮重绘闭包（config.device_list_tile 单一事实源）。
fn set_view_mode(app: &AppRef, tile: bool, highlight: &Rc<dyn Fn()>) {
    if app.config.borrow().device_list_tile == tile {
        return;
    }
    if let Ok(mut cfg) = app.config.try_borrow_mut() {
        cfg.device_list_tile = tile;
        if cfg.save().is_err() {
            logsink::push_ui(LogLevel::Warn, &tr!("log.view_save_failed"));
        }
    }
    highlight();
    // 即时重渲染：模式在重建签名内必换签名；用当前快照驱动一次（不等 3s 节拍）。
    // 快照先取出再进函数，避免与 rebuild 内 config 借用嵌套（statics 克隆后即释放）。
    let devices = app.devices.borrow();
    let trusted = app.trusted_snapshots.borrow();
    let statics = app.config.borrow().static_hosts.clone();
    rebuild_host_tiles(app, &devices, &trusted, &statics);
}

/// 重建首页候选（§3.1 v2.1 双模式）：在线主机（id=地址）+ 互信未在线设备
/// （id=trusted:name，仅状态提示）+ 静态主机（id=static:addr:port，F-DIS-003）。
/// 平铺 = FlowBox 磁贴 / 列表 = device_rows 行（config.device_list_tile 驱动，模式
/// 进签名）。刷新（每 3s）只在签名变化时重建——避免闪烁与选中丢失；dev_syncing
/// 守卫屏蔽重建过程中的选中副作用；用户原选中按 id 恢复（仅平铺有选中态视觉）。
pub(crate) fn rebuild_host_tiles(
    app: &App,
    devices: &[DeviceInfo],
    trusted: &[TrustedEntry],
    statics: &[hermitix_core::config::StaticHost],
) {
    // 视图模式（§3.1 v2.1）：平铺 = FlowBox 网格 / 列表 = 行容器；模式进签名——
    // 切换分段必换签名（不受防抖跳过）。
    let mut list_mode = !app.config.borrow().device_list_tile;
    // 签名防抖：候选集未变则整个跳过（含选中恢复）。
    let signature = format!(
        "{}|{}",
        if list_mode { "list" } else { "tile" },
        device_combo_signature(devices, trusted, statics)
    );
    if *app.ra_combo_sig.borrow() == signature {
        return;
    }
    *app.ra_combo_sig.borrow_mut() = signature;
    // 容器切换：stack 由 build_home_page 构建（grid = 平铺 FlowBox / list = device_rows
    // 行容器）；行容器缺失（防御：页尚未构建）回落平铺渲染，不留白页。
    let rows_target: Option<Box> = if let Some(stack) = app
        .host_tiles
        .parent()
        .and_then(|p| p.downcast::<Stack>().ok())
    {
        if list_mode {
            stack.set_visible_child_name("list");
            let rows = stack
                .child_by_name("device_rows")
                .and_then(|w| w.downcast::<Box>().ok());
            if rows.is_none() {
                list_mode = false;
                stack.set_visible_child_name("grid");
            }
            rows
        } else {
            stack.set_visible_child_name("grid");
            None
        }
    } else {
        list_mode = false;
        None
    };
    let prev_selected = app.selected_host.borrow().as_ref().map(tile_id_of);
    let had_prev = prev_selected.is_some();
    app.dev_syncing.set(true);
    while let Some(child) = app.host_tiles.first_child() {
        app.host_tiles.remove(&child);
    }
    if let Some(rows_box) = &rows_target {
        while let Some(row) = rows_box.first_child() {
            rows_box.remove(&row);
        }
    }
    // 当前会话目标（accent 状态点）：input_target = "addr:port"。
    let target = app.input_target.borrow().clone();
    let session_on = app.session_active.get();
    // 候选规格（id、名称、地址文案、状态）——收集后按模式物化为磁贴/行。
    let mut specs: Vec<(String, String, String, TileState)> = Vec::new();
    for d in devices {
        let connected = session_on && target.starts_with(&format!("{}:", d.addr));
        let state = if connected {
            TileState::Connected
        } else {
            TileState::Online
        };
        let addr_text = format!("{}:{}", d.addr, d.port);
        specs.push((d.addr.clone(), d.name.clone(), addr_text, state));
    }
    for t in trusted {
        if devices.iter().any(|d| d.name == t.name) {
            continue;
        }
        let id = format!("{COMBO_TRUSTED_PREFIX}{}", t.name);
        specs.push((id, t.name.clone(), "—".to_string(), TileState::Offline));
    }
    for h in statics {
        // 与在线发现条目重合（同地址）时跳过：发现路径优先，避免同机双行。
        if devices.iter().any(|d| d.addr == h.addr) {
            continue;
        }
        let id = static_combo_id(&h.addr, h.port);
        let addr_text = format!("{}:{}", h.addr, h.port);
        specs.push((id, h.name.clone(), addr_text, TileState::Offline));
    }
    let rows = specs.len();
    let mut built: Vec<(String, FlowBoxChild)> = Vec::new();
    let mut built_rows: Vec<(String, Button)> = Vec::new();
    for (id, name, addr_text, state) in &specs {
        if list_mode {
            let row = host_row(id, name, addr_text, *state);
            wire_row_click(app, &row);
            built_rows.push((id.clone(), row));
        } else {
            built.push((id.clone(), host_tile(id, name, addr_text, *state)));
        }
    }
    for (_, tile) in &built {
        app.host_tiles.append(tile);
    }
    if let Some(rows_box) = &rows_target {
        for (_, row) in &built_rows {
            rows_box.append(row);
        }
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
        // 列表模式无选中态视觉（整行可点，配对卡即选中确认反馈）；平铺模式恢复
        // FlowBox 选中态（紫描边，视觉连续性 + homesel 截图口径）。
        if !list_mode {
            if let Some((_, tile)) = built.iter().find(|(tid, _)| tid == id) {
                app.host_tiles.select_child(tile);
            }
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

/// 磁贴/行状态（状态点配色 + tooltip 文案键；§3.1）。
#[derive(Clone, Copy)]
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
