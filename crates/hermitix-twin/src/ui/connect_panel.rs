//! connect_panel（界面重构 R203：首屏从「远程协助」双卡 Paned 重排为一页一事）。
//!
//! 本页只做一件事：连接到另一台电脑——候选池（唯一入口）+ 配对码表单。
//! 分享本机在 host_panel.rs，互信设备管理在 devices_panel.rs；旧设备页的
//! 第二套连接表单已移除，连接入口全应用唯一（消除「两页都能连」的重复）。

use super::*;

/// 连接页：页头（标题/说明 + 发现状态 + 刷新）+ 连接卡（候选池 + 表单）。
pub(crate) fn build_connect_page(app: &AppRef) -> gtk4::Widget {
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

    // ---- 连接卡：候选池（唯一入口）+ 配对码表单 ----
    let (card, _head, content) = section_card(app, "sec.connect");
    // 候选池行：设备下拉（在线主机 + 互信未在线 + 静态主机；rebuild_ra_device_combo 重建）。
    let pick_row = Box::new(Orientation::Horizontal, 8);
    let pick_cap = Label::new(None);
    {
        let l = pick_cap.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.pick_device")));
    }
    pick_cap.set_css_classes(&["muted"]);
    pick_cap.set_xalign(0.0);
    pick_row.append(&pick_cap);
    pick_row.append(&app.ra_device_combo);
    app.ra_device_combo.set_hexpand(true);
    content.append(&pick_row);
    // 空候选提示：一台候选都没有时显示（rebuild_ra_device_combo 驱动显隐）。
    app.conn_empty_hint.set_xalign(0.0);
    app.conn_empty_hint.set_wrap(true);
    app.conn_empty_hint.set_css_classes(&["muted"]);
    app.conn_empty_hint.set_visible(false);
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
    // 表单行：配对码 + 连接（主动作）+ spinner + 音频开关。
    let input_row = Box::new(Orientation::Horizontal, 8);
    app.ra_pin_entry.set_max_length(6);
    app.ra_pin_entry.set_width_chars(10);
    app.ra_pin_entry.set_css_classes(&["pin-code"]);
    app.ra_pin_entry.set_placeholder_text(Some("——————"));
    let pin_cap = Label::new(None);
    app.tr_text({
        let l = pin_cap.clone();
        move || l.set_text(&tr!("lbl.pin"))
    });
    pin_cap.set_css_classes(&["muted"]);
    pin_cap.set_valign(Align::Center);
    input_row.append(&pin_cap);
    input_row.append(&app.ra_pin_entry);
    app.connect_btn.set_css_classes(&["suggested-action"]);
    // 未选中主机时不可点（点也只出提示）：避免用户对空选择反复误触。
    app.set_connect_form_enabled(app.selected_host.borrow().is_some());
    input_row.append(&app.connect_btn);
    input_row.append(&app.connect_spinner);
    let opt_spacer = Box::new(Orientation::Horizontal, 0);
    opt_spacer.set_hexpand(true);
    input_row.append(&opt_spacer);
    input_row.append(&app.client_audio);
    content.append(&input_row);
    // 挂 card（不是 content）：content 已是 card 的子件，二次 append 会触发
    // gtk_box_append 父断言（GTK4 一个 widget 只能有一个 parent）✗
    page.append(&card);

    // ---- 接线（每个闭包各自克隆 owned App：'static 要求 + Rc 非 Copy）----
    {
        let app = app.clone();
        let conn_btn = app.connect_btn.clone();
        conn_btn.connect_clicked(move |_| app.start_client());
    }
    // 配对码回车即连接（设备选择来自自动发现下拉，无识别码输入行）。
    {
        let app = app.clone();
        let pin = app.ra_pin_entry.clone();
        pin.connect_activate(move |_| app.start_client());
    }
    // 下拉选设备：在线主机即就绪（选中可连接）；互信未在线仅提示等待。
    {
        let app = app.clone();
        let combo = app.ra_device_combo.clone();
        // 接收端用克隆：闭包持有原 combo（内部还要 set_tooltip_text）。
        combo.clone().connect_changed(move |c| {
            if app.dev_syncing.get() {
                return; // 程序刷新下拉内容时不要触发选中副作用
            }
            let Some(id) = c.active_id() else { return };
            if let Some(name) = id.strip_prefix(COMBO_TRUSTED_PREFIX) {
                // 互信但当前离线：无手动 IP 兜底——提示等对方开启共享后自动出现。
                *app.selected_host.borrow_mut() = None;
                app.set_connect_form_enabled(false);
                let msg = trf!("notice.host_offline_ra", &[("name", name)]);
                combo.set_tooltip_text(Some(&msg));
                app.set_connect_notice(&msg);
                app.ra_pin_entry.grab_focus();
                return;
            }
            // 静态主机（F-DIS-003）：id=static:addr:port，从配置回查登记条目，
            // 装配 selected_host（port=登记值）后连接即就绪（与在线主机同链）。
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
                        app.set_connect_form_enabled(true);
                        let msg = trf!(
                            "notice.static_picked",
                            &[
                                ("name", &name.to_string()),
                                ("addr", &addr.to_string()),
                                ("port", &port.to_string())
                            ]
                        );
                        combo.set_tooltip_text(Some(&msg));
                        app.set_connect_notice(&msg);
                    }
                    None => {
                        // 配置已删但下拉尚未刷新（下一轮 3s 节拍重建会移除）。
                        *app.selected_host.borrow_mut() = None;
                        app.set_connect_form_enabled(false);
                        combo.set_tooltip_text(None);
                        app.set_connect_notice(&tr!("notice.selection_cancelled"));
                    }
                }
                app.ra_pin_entry.grab_focus();
                return;
            }
            // 在线主机（id = 地址）：记住选中设备，连接即就绪。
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
                    app.set_connect_form_enabled(true);
                    let msg = trf!(
                        "notice.host_picked",
                        &[("name", &name.to_string()), ("addr", &addr.to_string())]
                    );
                    combo.set_tooltip_text(Some(&msg));
                    app.set_connect_notice(&msg);
                }
                None => {
                    *app.selected_host.borrow_mut() = None;
                    app.set_connect_form_enabled(false);
                    let msg = tr!("notice.host_gone_ra");
                    combo.set_tooltip_text(Some(&msg));
                    app.set_connect_notice(&msg);
                }
            }
            app.ra_pin_entry.grab_focus();
        });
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

    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    // 下拉挂滚轮透传：滚动改的是页面不是选中主机（R-161 同口径）。
    block_scroll_warp(&app.ra_device_combo, &scroll);
    scroll.into()
}
