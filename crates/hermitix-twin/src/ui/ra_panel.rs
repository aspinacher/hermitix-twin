//! ra_panel（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 公开路径经母文件 `pub(crate) use` re-export 不变（调用方无需改路径）。

use super::*;
/// 远程协助首屏（参考向日葵「远程协助」页）：
/// 区一「远程协助本机」= 共享开关 + 本机识别码 + 配对码大字 + 刷新配对码/自动轮换；
/// 区二「远程协助他人」= 自动发现下拉选设备 + 配对码 + 连接（无手动输入字段）。
/// v0.4.0：移除「远程桌面/远程文件」勾选（连接即远程桌面，单一语义）；
/// 主机推流统计收在本机卡内（原投屏/副屏主机页已移除）。
pub(crate) fn build_ra_page(app: &AppRef) -> gtk4::Widget {
    let page = Box::new(Orientation::Vertical, 16);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(20);
    page.append(&page_header(app, "ra.title", "ra.subtitle"));

    // ---- v0.43.1 启动自检横幅：驱动未装/虚拟屏未开 → 首屏直接给授权入口 ----
    // 用户要求「启动时检测驱动，没装就提示授权安装」；同时「默认配置要能看到
    // RDP 锁屏界面」也落在同一处——显示驱动在但帧通道离线时，提示开虚拟屏
    // （克隆镜像 + 驱动层读帧，锁屏画面才到得了客户端，见 §52 决策记录）。
    #[cfg(windows)]
    {
        let check = crate::vdd_control::StartupCheck::probe();
        if check.needs_prompt() {
            let banner = Box::new(Orientation::Horizontal, 12);
            banner.set_css_classes(&["guide-card"]);
            let text_col = Box::new(Orientation::Vertical, 4);
            let b_title = Label::new(Some(&check.prompt_title()));
            b_title.set_xalign(0.0);
            b_title.set_css_classes(&["guide-title"]);
            let b_body = Label::new(Some(&check.prompt_body()));
            b_body.set_xalign(0.0);
            b_body.set_wrap(true);
            b_body.set_css_classes(&["muted"]);
            text_col.append(&b_title);
            text_col.append(&b_body);
            let btn_col = Box::new(Orientation::Horizontal, 8);
            btn_col.set_valign(Align::Center);
            let b_cta = Button::with_label(check.cta_label());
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
            // 「稍后」：本次启动不再显示（不写配置，下次启动仍会提示）。
            {
                let b = banner.clone();
                b_later.connect_clicked(move |_| {
                    b.set_visible(false);
                });
            }
            // 一键执行：走**组合 op** `install_all` ✓ —— 与设置页主按钮**同一条实现** ✓
            // （UI 不自己拼流程 ✓ 否则两处必然漂移 ✓）。
            // 为什么必须组合 ✓：旧实现按 `ops()` 分步跑 ✓ → 每条 op 各自提权 ✗ →
            // 用户要连点 3 次 UAC ✗；而设置页已是「一次 UAC 走完四步」✓ →
            // **两条入口行为分裂** ✓（2026-12-11 发现并修正 ✓）。
            {
                let b_for_future = banner.clone();
                let t_for_future = b_title.clone();
                let body_for_future = b_body.clone();
                let cta_for_future = b_cta.clone();
                let app_ser0 = app.clone();
                b_cta.connect_clicked(move |btn| {
                    if !btn.is_sensitive() {
                        return;
                    }
                    btn.set_sensitive(false);
                    // R-164 ✓：每次触发安装横幅提示都 bump 世代号 ✗
                    let app_ser = app_ser0.clone();
                    let serial = app_ser.feedback_serial.get().wrapping_add(1);
                    app_ser.feedback_serial.set(serial);
                    body_for_future.set_text(&tr!("status.driver_installing"));
                    let (tx, rx) = async_channel::unbounded::<(String, bool)>();
                    std::thread::spawn(move || {
                        // 提权包装内部自行弹 UAC 并等待结果 ✓；组合链在提权后端内
                        // 依次执行 ✓ → 用户全程只面对一次授权 ✓。
                        let outcome = crate::vdd_control::run_driver_op_elevated("install_all");
                        let _ = tx.send_blocking(outcome);
                    });
                    // b3：成功提示停留数秒后隐藏横幅用 ✓（b2 已无调用点 ✓ 移除 ✓）
                    let b3 = b_for_future.clone();
                    let t2 = t_for_future.clone();
                    let bd2 = body_for_future.clone();
                    let cta2 = cta_for_future.clone();
                    glib::spawn_future_local(async move {
                        // 捕获 serial / app_ser 供 4s 隐藏计时器核对世代 ✓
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
                                    // **先给成功提示再隐藏** ✓（2026-12-11 补 ✓）：
                                    // 旧实现全就绪时**直接隐藏横幅** ✗ → 用户
                                    // 「按完没有任何反馈」✗ → 正是用户最初反馈
                                    // 「安装成功之后应该有提示」的最后一处 ✓。
                                    let (vtext, cls) =
                                        settings_driver::verdict_line(again.install_verdict());
                                    t2.set_text(&tr!("status.driver_ready"));
                                    bd2.set_text(&vtext);
                                    bd2.set_css_classes(&[cls]);
                                    cta2.set_sensitive(false);
                                    // 提示**停留数秒再隐藏** ✓（不是立刻隐 ✗）
                                    // —— 用户要能看见「装好了」这个结论 ✓。
                                    // 复用外层已 clone 的 b2 ✓（Fn 闭包不能再 move 捕获 ✓）
                                    // R-164 ✓：世代号防旧计时器提前隐藏新提示 ✗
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
            page.append(&banner);
        }
    }

    // ---- 区一：远程协助本机（v0.4.4：Frame → section_card，开关移卡片头右侧）----
    let (my_card, my_head, my_box) = section_card(app, "sec.my");
    // 标题（左）与开关（右）同处卡片头：开关不再是独立内容行，
    // 配对码区在开关开启后才显现（与旧版行为完全一致）。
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
    // 可定位名（v0.16.26 补 ✓）：供自动化联调脚本经 UI Automation 按名找到开关 ✓
    // —— 没有它只能靠坐标盲点，那正是此前多轮联调卡住的直接原因 ✓。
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
    // 可定位名（v0.16.26 补 ✓）：联调脚本按名读配对码 ✓（此前只能截图识字 ✗）。
    app.ra_host_pin.set_widget_name("ra_host_pin");
    code_box.append(&app.ra_host_pin);
    let pin_secs = app
        .config
        .try_borrow()
        .map(|c| c.pin_refresh_secs)
        .unwrap_or_else(|_| hermitix_core::PIN_REFRESH_DEFAULT_SECS);
    let note = Label::new(Some(&format!(
        "对方打开 Hermitix Twin → 在「远程协助他人」选择本机、输入这 6 位配对码即可连接；配对码{}",
        pin_rotation_desc(pin_secs)
    )));
    note.set_css_classes(&["steps-hint"]);
    note.set_justify(gtk4::Justification::Center);
    note.set_wrap(true);
    code_box.append(&note);
    // 配对码下次轮换倒计时（v0.10.1 打磨：轮换可预期化）——1s ticker 驱动，
    // 与周期设置同源；关闭轮换档位下明示「不会自动更换」。
    app.pin_rotation_hint.set_css_classes(&["muted"]);
    app.pin_rotation_hint
        .set_justify(gtk4::Justification::Center);
    app.pin_rotation_hint.set_wrap(true);
    code_box.append(&app.pin_rotation_hint);
    let code_btn_row = Box::new(Orientation::Horizontal, 8);
    code_btn_row.set_halign(Align::Center);
    // v0.4.0「刷新配对码」：立即换新码（下一个客户端生效；在途会话不受影响）。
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
    // ---- 阶段 3 首屏主次（2026-12-13 ✓ R-146 方案 ✓）----
    // 高频「协助他人」升为**首屏第一卡** ✓（旧版两卡 1:1 ✗ 主次不分 ✗）✓；
    // 低频「共享本机」降为第二卡 ✓（收起时只占一行卡片头 ✓）✓。
    // 构造顺序不变 ✓（my_card 先建 ✓ 只是挂载顺序对调 ✓）✓。
    // （两卡挂载统一移至 peer_card 构建完成后 ✓ 阶段 3 顺序：peer 先、my 后 ✓）

    // ---- 区二：远程协助他人（v0.4.4：Frame → section_card；设备计数与
    //      v0.4.9：原「查看设备」按钮按用户裁决移除（与侧边栏「设备」行重复，
    //      且误触造成「开共享像跳设备页」的困惑），头右侧只留设备计数。----
    let (peer_card, peer_head, peer_box) = section_card(app, "sec.peer");
    // v0.4.9：设备计数右侧原「查看设备」按钮按用户裁决移除（设备页与远程协助页
    // 同源，侧边栏「设备」行即入口；按钮误触还造成「开共享像跳页」的困惑）。
    peer_head.append(&app.ra_dev_count);

    // v0.4.0：设备选择改为下拉框——候选 = 局域网在线主机（mDNS 自动发现填充）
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
    peer_box.append(&pick_row);

    // 发现状态行：发现中 / 无可用主机 / 已发现 N 台 / 发现失败（纯函数出文案）。
    app.ra_disc_status.set_wrap(true);
    app.ra_disc_status.set_max_width_chars(56);
    app.ra_disc_status.set_xalign(0.0);
    app.ra_disc_status.set_css_classes(&["muted"]);
    peer_box.append(&app.ra_disc_status);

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

    // 低频「共享本机」挂第二位 ✓（vexpand=false ✓ 不与高频争空间 ✓）✓。
    page.append(&peer_card);
    peer_card.set_vexpand(true);
    page.append(&my_card);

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
                // R-154 ✓：tooltip 要 hover 才可见 ✗ —— 关键状态必须落**常驻可见行** ✓
                app.set_connect_notice(&msg);
                // R-165 ✓：同步清设备页反馈行 ✗（跨页残留「已选主机」✗）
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
                        // R-154 ✓：选中即给可见确认 ✓（旧版只有 tooltip ✗）✓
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
                    // R-154 ✓：可见确认 + **下一步提示** ✓（与空态守卫同口径 ✓）✓
                    app.set_connect_notice(&msg);
                }
                None => {
                    *app.selected_host.borrow_mut() = None;
                    app.set_connect_form_enabled(false);
                    // R-154 补漏（R-155 ✓）：上一轮只修了三个 Some 分支 ✗ 漏了这里 ✗
                    // —— 设备消失同样必须**可见告知** ✓（机翻刷新间隙选中目标掉线 ✗）✓。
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
    // 「刷新配对码」（v0.4.0）：同一入口服务手动按钮与自动轮换 ticker。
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
            // R-162 ✓ 4s ✓；R-164 ✓ 世代号防连点时旧计时器提前还原 ✗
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
            // R-162 ✓ 4s ✓；R-164 ✓ 世代号 ✓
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
    // 整页可滚动：远程协助页合并了本机共享 + 协助他人两区，矮窗口下内容
    // 超出视口必须可滚（否则下方「连接」一行会被挤出屏幕）。
    let scroll = ScrolledWindow::new();
    // R-161 ✓：ra 页可滚 ✓ 设备下拉在滚动区内 ✗ 滚轮停在下拉上会改选中主机 ✗
    // 并触发 connect_changed 副作用 ✗（v0.5.4「翻滚改配置值」同族 ✗）→ 挂滚轮透传 ✓
    block_scroll_warp(&app.ra_device_combo, &scroll);
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.into()
}
