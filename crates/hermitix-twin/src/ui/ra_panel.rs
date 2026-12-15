//! ra_panel（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 公开路径经母文件 `pub(crate) use` re-export 不变（调用方无需改路径）。

use super::*;
/// 远程协助首屏（参考向日葵「远程协助」页）：
/// 区一「远程协助本机」= 共享开关 + 本机识别码 + 配对码大字 + 刷新配对码/自动轮换；
/// 区二「远程协助他人」= 自动发现下拉选设备 + 配对码 + 连接（无手动输入字段）。
/// 主机推流统计收在本机卡内（原投屏/副屏主机页已移除）。
///
/// 一条横幅只属于一个驱动：标题 / 正文 / 按钮 / 执行的 op 全由参数给——
/// 显示器那条跑 install_display（装设备→等控制接口→建虚拟屏），
///（把两个驱动一起装）正是「没分开」的实处，本函数把它拆掉。
///
/// 结果处理与原实现同口径：成功给结论（部分完成点名缺谁）、失败如实报错
///（不假成功），成功提示停留 4 秒再隐藏。
/// 驱动已就绪行：一个绿色状态胶囊（✓ + 名称 + 已就绪），右侧放「重装/卸载」轻按钮。
///
/// 用户要求：已安装就不该提示安装，首屏只放一个状态胶囊显示「已就绪」；
/// 重装/卸载入口放在设置页，不占首屏。
fn driver_ready_row(app: &AppRef, name: &str) -> gtk4::Widget {
    let row = Box::new(Orientation::Horizontal, 8);
    row.set_css_classes(&["driver-ready-row"]);
    // 状态胶囊
    let chip = Box::new(Orientation::Horizontal, 6);
    chip.set_css_classes(&["driver-ready-chip"]);
    let dot = Label::new(Some("●"));
    dot.set_css_classes(&["driver-ready-dot"]);
    chip.append(&dot);
    let label = Label::new(None);
    {
        let l = label.clone();
        let n = name.to_string();
        app.tr_text(move || l.set_text(&format!("{} {}", n, tr!("driver.ready"))));
    }
    label.set_css_classes(&["driver-ready-label"]);
    chip.append(&label);
    row.append(&chip);
    row.into()
}
#[cfg(windows)]
fn driver_prompt_banner(
    app: &AppRef,
    title: &str,
    body: &str,
    cta_label: &str,
    op: &'static str,
) -> gtk4::Widget {
    let banner = Box::new(Orientation::Horizontal, 12);
    banner.set_css_classes(&["guide-card"]);
    let text_col = Box::new(Orientation::Vertical, 4);
    let b_title = Label::new(Some(title));
    b_title.set_xalign(0.0);
    b_title.set_css_classes(&["guide-title"]);
    let b_body = Label::new(Some(body));
    b_body.set_xalign(0.0);
    b_body.set_wrap(true);
    b_body.set_css_classes(&["muted"]);
    text_col.append(&b_title);
    text_col.append(&b_body);
    let btn_col = Box::new(Orientation::Horizontal, 8);
    btn_col.set_valign(Align::Center);
    let b_cta = Button::with_label(cta_label);
    b_cta.set_css_classes(&["suggested-action"]);
    let b_later = Button::new();
    {
        let b = b_later.clone();
        app.tr_text(move || b.set_label(&tr!("btn.later")));
    }
    b_later.set_css_classes(&["flat"]);
    btn_col.append(&b_cta);
    btn_col.append(&b_later);
    banner.append(&text_col);
    banner.append(&btn_col);
    {
        let b = banner.clone();
        b_later.connect_clicked(move |_| {
            b.set_visible(false);
        });
    }
    {
        let b_for_future = banner.clone();
        let t_for_future = b_title.clone();
        let body_for_future = b_body.clone();
        let cta_for_future = b_cta.clone();
        let app_ser0 = app.clone();
        let op_owned = op.to_string();
        b_cta.connect_clicked(move |btn| {
            if !btn.is_sensitive() {
                return;
            }
            btn.set_sensitive(false);
            let app_ser = app_ser0.clone();
            let serial = app_ser.feedback_serial.get().wrapping_add(1);
            app_ser.feedback_serial.set(serial);
            body_for_future.set_text(&tr!("status.driver_installing"));
            let (tx, rx) = async_channel::unbounded::<(String, bool)>();
            let op_thread = op_owned.clone();
            std::thread::spawn(move || {
                let outcome = crate::vdd_control::run_driver_op_elevated(&op_thread);
                let _ = tx.send_blocking(outcome);
            });
            let b3 = b_for_future.clone();
            let t2 = t_for_future.clone();
            let bd2 = body_for_future.clone();
            let cta2 = cta_for_future.clone();
            glib::spawn_future_local(async move {
                if let Ok((text, ok)) = rx.recv().await {
                    if ok {
                        let again = crate::vdd_control::StartupCheck::probe();
                        if again.needs_prompt() {
                            t2.set_text(&tr!("status.driver_incomplete_title"));
                            bd2.set_text(&trf!(
                                "status.driver_incomplete",
                                &[("note", &again.prompt_body())]
                            ));
                            cta2.set_sensitive(true);
                        } else {
                            let (vtext, cls) =
                                settings_driver::verdict_line(again.install_verdict());
                            t2.set_text(&tr!("status.driver_ready"));
                            bd2.set_text(&vtext);
                            bd2.set_css_classes(&[cls]);
                            cta2.set_sensitive(false);
                            let serial = app_ser.feedback_serial.get();
                            glib::timeout_add_seconds_local(4, move || {
                                if app_ser.feedback_serial.get() != serial {
                                    return glib::ControlFlow::Break;
                                }
                                b3.set_visible(false);
                                glib::ControlFlow::Break
                            });
                        }
                    } else {
                        t2.set_text(&tr!("status.driver_incomplete_title"));
                        bd2.set_text(&text);
                        cta2.set_sensitive(true);
                    }
                }
            });
        });
    }
    banner.upcast::<gtk4::Widget>()
}
pub(crate) fn build_ra_page(app: &AppRef) -> gtk4::Widget {
    let page = Box::new(Orientation::Vertical, 16);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(20);
    page.append(&page_header(app, "ra.title", "ra.subtitle"));

    // ---- 运行模式徽章：当前角色一眼可见，并可一键跳到设置改 ----
    {
        let mode_row = Box::new(Orientation::Horizontal, 8);
        mode_row.set_css_classes(&["mode-badge-row"]);
        let cap = Label::new(None);
        app.tr_text({
            let c = cap.clone();
            move || c.set_text(&tr!("ra.mode_badge"))
        });
        cap.set_css_classes(&["muted"]);
        mode_row.append(&cap);
        let value = Label::new(None);
        value.set_css_classes(&["mode-badge"]);
        {
            let v = value.clone();
            let a = app.clone();
            // 角色变化（含语言切换）都要重算文本。
            let redraw = move || {
                let role = a.config.borrow().role;
                let key = match role {
                    hermitix_core::RoleMode::Client => "ra.mode_role.client",
                    hermitix_core::RoleMode::Host => "ra.mode_role.host",
                    _ => "ra.mode_role.dual",
                };
                v.set_text(&tr!(key));
                let hint_key = match role {
                    hermitix_core::RoleMode::Client => "ra.mode_hint.client",
                    hermitix_core::RoleMode::Host => "ra.mode_hint.host",
                    _ => "ra.mode_hint.dual",
                };
                v.set_tooltip_text(Some(&tr!(hint_key)));
            };
            app.tr_text(redraw.clone());
            redraw();
        }
        mode_row.append(&value);
        let go = Button::with_label("");
        {
            let g = go.clone();
            app.tr_text(move || g.set_label(&tr!("ra.mode_change")));
        }
        go.set_css_classes(&["flat"]);
        {
            let a = app.clone();
            go.connect_clicked(move |_| {
                a.switch_nav_page(crate::ui::PAGE_SET);
            });
        }
        mode_row.append(&go);
        let spacer = Box::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        mode_row.append(&spacer);
        page.append(&mode_row);
    }

    // 驱动状态容器（就绪胶囊 / 安装横幅都在它里面；装卸后清空重填）。
    page.append(&app.driver_status_box.clone());

    // ---- 启动自检横幅：两个驱动**各自一条**、各自一个按钮、各自跑自己的 op ----
    #[cfg(windows)]
    {
        fill_driver_status(app);
    }

    let (my_card, my_head, my_box) = section_card(app, "sec.my");
    // 运行模式可见性锚点（供 apply_role_visibility 切换）。
    app.ra_share_card.replace(Some(my_card.clone()));
    // 标题（左）与开关（右）同处卡片头：开关不再是独立内容行，
    let sw_cap = Label::new(None);
    app.tr_text({
        let l = sw_cap.clone();
        move || l.set_text(&tr!("lbl.share_screen"))
    });
    sw_cap.set_css_classes(&["muted"]);
    sw_cap.set_valign(Align::Center);
    my_head.append(&sw_cap);
    my_head.append(&app.ra_host_switch);
    app.ra_host_switch.set_valign(Align::Center);
    app.ra_host_switch.set_widget_name("ra_host_switch");
    app.ra_host_switch
        .set_tooltip_text(Some(&tr!("tip.host_switch")));
    {
        // 开关与设置页「投屏共享」共用同一事实源 host_mode；幂等由 toggle_host_mode 保证。
        let app_sw = app.clone();
        let sw = app.ra_host_switch.clone();
        sw.connect_notify_local(Some("active"), move |sw, _| {
            let on = sw.is_active();
            if on == app_sw.host_mode.get() {
                return;
            }
            app_sw.toggle_host_mode(on);
        });
    }

    // 识别码/配对码卡：host_mode 开启后才可见（与向日葵「本机识别码」同构）。
    let code_box = app.ra_host_code.clone();
    code_box.set_visible(false);
    let ident_row = Box::new(Orientation::Horizontal, 8);
    ident_row.set_halign(Align::Center);
    app.ra_host_ident.set_css_classes(&["pin-address"]);
    app.ra_host_ident.set_selectable(true);
    ident_row.append(&app.ra_host_ident);
    app.ra_host_copy_ip.set_css_classes(&["flat"]);
    ident_row.append(&app.ra_host_copy_ip);
    code_box.append(&ident_row);
    app.ra_host_pin.set_css_classes(&["pin-code-lg"]);
    app.ra_host_pin.set_justify(gtk4::Justification::Center);
    app.ra_host_pin.set_halign(Align::Center);
    app.ra_host_pin.set_selectable(true);
    app.ra_host_pin.set_widget_name("ra_host_pin");
    code_box.append(&app.ra_host_pin);
    let pin_secs = app
        .config
        .try_borrow()
        .map(|c| c.pin_refresh_secs)
        .unwrap_or_else(|_| hermitix_core::PIN_REFRESH_DEFAULT_SECS);
    // 一句话说明：对方在哪填码 + 轮换周期（与下方 pin_rotation_hint 同源，不重复叙述）。
    let note = Label::new(Some(&format!(
        "对方在「远程协助他人」选本机、输入这 6 位码即可连接{}",
        pin_rotation_desc(pin_secs)
    )));
    note.set_css_classes(&["steps-hint"]);
    note.set_justify(gtk4::Justification::Center);
    note.set_wrap(true);
    code_box.append(&note);
    // 与周期设置同源；关闭轮换档位下明示「不会自动更换」。
    app.pin_rotation_hint.set_css_classes(&["muted"]);
    app.pin_rotation_hint
        .set_justify(gtk4::Justification::Center);
    app.pin_rotation_hint.set_wrap(true);
    code_box.append(&app.pin_rotation_hint);
    let code_btn_row = Box::new(Orientation::Horizontal, 8);
    code_btn_row.set_halign(Align::Center);
    app.ra_host_refresh_pin
        .set_css_classes(&["suggested-action"]);
    code_btn_row.append(&app.ra_host_refresh_pin);
    app.ra_host_copy_pin.set_css_classes(&["flat"]);
    code_btn_row.append(&app.ra_host_copy_pin);
    app.ra_host_stop.set_css_classes(&["destructive-action"]);
    code_btn_row.append(&app.ra_host_stop);
    code_box.append(&code_btn_row);
    // 协议 §12：接管请求提示（默认隐藏；收到请求时由 app_runtime 显示，5s 超时自动拒绝）。
    app.takeover_label.set_wrap(true);
    app.takeover_label.set_xalign(0.0);
    app.takeover_label.set_css_classes(&["steps-hint"]);
    let takeover_btn_row = Box::new(Orientation::Horizontal, 8);
    app.takeover_allow.set_css_classes(&["suggested-action"]);
    app.takeover_deny.set_css_classes(&["flat"]);
    takeover_btn_row.append(&app.takeover_allow);
    takeover_btn_row.append(&app.takeover_deny);
    app.takeover_box.append(&app.takeover_label);
    app.takeover_box.append(&takeover_btn_row);
    app.takeover_box.set_visible(false);
    code_box.append(&app.takeover_box); // 主机推流统计（原主机页控件）：连接后显示 ↑fps/码率。
    app.host_stats.set_css_classes(&["stat-mono"]);
    app.host_stats.set_justify(gtk4::Justification::Center);
    app.host_stats.set_halign(Align::Center);
    code_box.append(&app.host_stats);
    my_box.append(&code_box);
    app.ra_host_status.set_css_classes(&["muted"]);
    app.ra_host_status.set_justify(gtk4::Justification::Center);
    app.ra_host_status.set_wrap(true);
    app.ra_host_status.set_text(&tr!("status.host_hint"));
    my_box.append(&app.ra_host_status);

    //      且误触造成「开共享像跳设备页」的困惑），头右侧只留设备计数。----
    let (peer_card, peer_head, peer_box) = section_card(app, "sec.peer");
    app.ra_peer_card.replace(Some(peer_card.clone()));
    // 同源，侧边栏「设备」行即入口；按钮误触还造成「开共享像跳页」的困惑）。
    peer_head.append(&app.ra_dev_count);

    // + 互信设备（含未在线，仅作状态提示）。选中在线主机即就绪连接；
    // 无手动输入兜底：主机只能来自自动发现，确认流程零配置。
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
    // 发现状态与设备选择同一行（省一行垂直空间，首屏更能放下）：
    // 发现中 / 无可用主机 / 已发现 N 台 / 发现失败（纯函数出文案）。
    app.ra_disc_status
        .set_ellipsize(gtk4::pango::EllipsizeMode::End);
    app.ra_disc_status.set_max_width_chars(28);
    app.ra_disc_status.set_xalign(1.0);
    app.ra_disc_status.set_css_classes(&["muted"]);
    pick_row.append(&app.ra_disc_status);
    peer_box.append(&pick_row);

    let input_row = Box::new(Orientation::Horizontal, 8);
    app.ra_pin_entry.set_max_length(6);
    app.ra_pin_entry.set_width_chars(10);
    app.ra_pin_entry.set_css_classes(&["pin-code"]);
    app.ra_pin_entry.set_placeholder_text(Some("——————"));
    input_row.append(&app.ra_pin_entry);
    app.connect_btn.set_css_classes(&["suggested-action"]);
    // 未选中主机时不可点（点也只出提示）：避免用户对空选择反复误触。
    app.set_connect_form_enabled(app.selected_host.borrow().is_some());
    input_row.append(&app.connect_btn);
    input_row.append(&app.connect_spinner);
    peer_box.append(&input_row);

    let opt_row = Box::new(Orientation::Horizontal, 10);
    let opt_spacer = Box::new(Orientation::Horizontal, 0);
    opt_spacer.set_hexpand(true);
    opt_row.append(&opt_spacer);
    opt_row.append(&app.client_audio);
    peer_box.append(&opt_row);

    app.client_error.set_wrap(true);
    app.client_error.set_css_classes(&["error-text"]);
    peer_box.append(&app.client_error);

    // 主次修正：主动作「分享本机屏幕」在上，次级「连接对端」在下。
    // 旧顺序把「远程协助他人」先 append，本机卡被压到滚动线以下 ✗
    // （用户反馈「用起来别扭」的实体症状之一 ✓）。
    // 卡片不在此挂载：下方 Paned 双栏统一接管（GTK4 的 widget 只能有一个 parent，
    // 若在此 append，之后 set_child 进双栏会因「已有 parent」而静默失败 ✗）。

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
                app.set_dev_notice(&tr!("notice.selection_cancelled"));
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
                        app.set_dev_notice(&tr!("notice.selection_cancelled")); // R-165 ✓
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
                    app.set_dev_notice(&tr!("notice.selection_cancelled")); // R-165 ✓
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
    // 协议 §12：接管请求的「允许/拒绝」按钮（5s 超时自动拒绝）。
    {
        let allow = app.takeover_allow.clone();
        let deny = app.takeover_deny.clone();
        let box_allow = app.takeover_box.clone();
        let box_deny = app.takeover_box.clone();
        allow.connect_clicked(move |_| {
            crate::runtime::confirm_takeover(true);
            box_allow.set_visible(false);
        });
        deny.connect_clicked(move |_| {
            crate::runtime::confirm_takeover(false);
            box_deny.set_visible(false);
        });
    }
    // 停止共享（远程协助页）。
    {
        let app = app.clone();
        let btn = app.ra_host_stop.clone();
        btn.connect_clicked(move |_| app.stop_session());
    }
    {
        let app = app.clone();
        let btn = app.ra_host_refresh_pin.clone();
        btn.connect_clicked(move |_| app.refresh_host_pin());
    }
    // 复制配对码 / 复制地址：复制后按钮文案短暂反馈「已复制」。
    {
        let app = app.clone();
        let pin_label = app.ra_host_pin.clone();
        let btn = app.ra_host_copy_pin.clone();
        btn.connect_clicked(move |b| {
            let text = pin_label.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            copy_to_clipboard(&text);
            b.set_label(&tr!("btn.copied"));
            let btn_reset = b.clone();
            let serial = app.feedback_serial.get().wrapping_add(1);
            app.feedback_serial.set(serial);
            let app_ser = app.clone();
            glib::timeout_add_local(Duration::from_secs(4), move || {
                if app_ser.feedback_serial.get() != serial {
                    return glib::ControlFlow::Break;
                }
                btn_reset.set_label(&tr!("btn.copy_pin"));
                glib::ControlFlow::Break
            });
        });
    }
    {
        let app = app.clone();
        let ident_label = app.ra_host_ident.clone();
        let btn = app.ra_host_copy_ip.clone();
        btn.connect_clicked(move |b| {
            let text = ident_label.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            copy_to_clipboard(&text);
            b.set_label(&tr!("btn.copied"));
            let btn_reset = b.clone();
            let serial = app.feedback_serial.get().wrapping_add(1);
            app.feedback_serial.set(serial);
            let app_ser = app.clone();
            glib::timeout_add_local(Duration::from_secs(4), move || {
                if app_ser.feedback_serial.get() != serial {
                    return glib::ControlFlow::Break;
                }
                btn_reset.set_label(&tr!("btn.copy_addr"));
                glib::ControlFlow::Break
            });
        });
    }
    // 双栏并列：主动作「分享本机」与「连接他人」并排，零滚动可达。
    // 每栏各自独立滚动（右栏内容多时自己滚，不牵动左栏）；分隔条可拖，
    // 窄窗口下用户可把某一栏拖小，不会把「连接」挤出可视区。
    let paned = Paned::new(Orientation::Horizontal);
    paned.set_position(560);

    let left_scroll = ScrolledWindow::new();
    left_scroll.set_hscrollbar_policy(PolicyType::Never);
    left_scroll.set_vexpand(true);
    left_scroll.set_hexpand(true);
    left_scroll.set_child(Some(&my_card));

    let right_scroll = ScrolledWindow::new();
    right_scroll.set_hscrollbar_policy(PolicyType::Never);
    right_scroll.set_vexpand(true);
    right_scroll.set_hexpand(true);
    right_scroll.set_child(Some(&peer_card));

    paned.set_start_child(Some(&left_scroll));
    paned.set_end_child(Some(&right_scroll));
    block_scroll_warp(&app.ra_device_combo, &right_scroll);
    page.append(&paned);

    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.into()
}

/// 填充首屏驱动状态：真缺才给安装横幅，已就绪只给一个状态胶囊。
///
/// 判定口径（用户要求：已安装就不该提示安装）：
/// - 缺 = 驱动包未注册，或注册了但控制接口没跑（需要 install 激活）；
/// - 帧通道离线**不算缺**——它要等开共享后才建立，是正常态。
#[cfg(windows)]
pub(crate) fn fill_driver_status(app: &AppRef) {
    // 清空重填（装卸动作后要能反映新状态）。
    while let Some(child) = app.driver_status_box.first_child() {
        app.driver_status_box.remove(&child);
    }
    let check = crate::vdd_control::StartupCheck::probe();
    if check.mouse_missing() {
        app.driver_status_box.append(&driver_prompt_banner(
            app,
            "虚拟鼠标驱动未就绪",
            "游戏内键鼠操作无法送达主机",
            "一键安装",
            "vmouse:install",
        ));
    } else {
        app.driver_status_box
            .append(&driver_ready_row(app, "虚拟鼠标驱动"));
    }
    if check.display_missing() || check.display_needs_activate() {
        app.driver_status_box.append(&driver_prompt_banner(
            app,
            &check.prompt_title(),
            &check.prompt_body(),
            check.cta_label(),
            "install_display",
        ));
    } else {
        app.driver_status_box
            .append(&driver_ready_row(app, "虚拟显示器驱动"));
    }
}

/// 装卸/重装后刷新首屏驱动状态（供设置页动作完成时调用）。
#[cfg(windows)]
pub(crate) fn refresh_driver_banner(app: &AppRef) {
    fill_driver_status(app);
}

#[cfg(not(windows))]
pub(crate) fn refresh_driver_banner(_app: &AppRef) {}
/// 按运行模式切换首屏两张卡的可见性，并同步 mode_hint 文案。
/// 客户端模式：本机不被任何人连接 → 隐藏「分享本机」。
/// 服务端模式：不主动连接别人 → 隐藏「连接对端」。
pub(crate) fn apply_role_visibility(app: &AppRef) {
    let role = app.config.borrow().role;
    let show_share = role.can_host();
    let show_peer = role.can_client();
    if let Some(c) = app.ra_share_card.borrow().as_ref() {
        gtk4::prelude::WidgetExt::set_visible(c, show_share);
    }
    if let Some(c) = app.ra_peer_card.borrow().as_ref() {
        gtk4::prelude::WidgetExt::set_visible(c, show_peer);
    }
    // 关闭的卡对应开关也要关掉，避免「隐藏但仍开着共享」。
    if !show_share && app.ra_host_switch.is_active() {
        app.ra_host_switch.set_active(false);
    }
}
