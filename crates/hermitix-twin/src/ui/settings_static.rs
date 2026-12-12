//! 设置页分节：静态主机（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_static(app: &AppRef, form: gtk4::Box) {
    // ---- F-DIS-003 静态主机（跨网段兜底）----
    // mDNS 发现不可达的主机（不同子网 / AP 隔离 / 对端经 Tailscale 等隧道
    // 接入）由用户在此手工登记；登记后进入「远程协助他人」下拉（📌 标注），
    // 连接链路与发现主机完全同构（信任判定恒按长期公钥，与地址无关）。
    let (static_card, _static_head, static_box) = section_card(app, "sec.static");
    let static_hint = Label::new(Some(
        "自动发现不到的主机（跨网段、AP 隔离、或经 Tailscale/WireGuard 等隧道接入）在此手工登记，\
登记后出现在「远程协助他人」下拉（📌 标注）。\n地址填 IP 或域名，可带 :端口（缺省 48010）；\
对端需与本机网络可达（跨网段请自备隧道，本应用不自建中继）。",
    ));
    static_hint.set_xalign(0.0);
    static_hint.set_wrap(true);
    static_hint.set_max_width_chars(56);
    static_hint.set_css_classes(&["muted"]);
    static_box.append(&static_hint);

    // 添加行：地址输入（必填）+ 名称输入（可选，缺省=地址）+ 添加按钮。
    let static_add_row = Box::new(Orientation::Horizontal, 8);
    let static_addr_entry = Entry::new();
    static_addr_entry.set_placeholder_text(None);
    {
        let w = static_addr_entry.clone();
        app.tr_text(move || w.set_placeholder_text(Some(&tr!("ph.static_addr"))));
    }
    static_addr_entry.set_hexpand(true);
    let static_name_entry = Entry::new();
    static_name_entry.set_placeholder_text(None);
    {
        let w = static_name_entry.clone();
        app.tr_text(move || w.set_placeholder_text(Some(&tr!("ph.static_name"))));
    }
    static_name_entry.set_width_request(150);
    let static_add_btn = Button::new();
    {
        let b = static_add_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.add")));
    }
    static_add_row.append(&static_addr_entry);
    static_add_row.append(&static_name_entry);
    static_add_row.append(&static_add_btn);
    static_box.append(&static_add_row);
    let static_error = Label::new(None);
    static_error.set_xalign(0.0);
    static_error.set_wrap(true);
    static_error.set_css_classes(&["error"]);
    static_error.set_visible(false);
    static_box.append(&static_error);

    // 静态主机列表（行内删除按钮）。
    let static_list = Box::new(Orientation::Vertical, 4);
    static_box.append(&static_list);

    /// 重建设置页静态主机列表 + 同步「远程协助他人」下拉。
    /// 列表变更后清空下拉签名并按当前数据即时重建（不等 3s 发现节拍）。
    fn rebuild_static_ui(app: &AppRef, list: gtk4::Box, error: gtk4::Label) {
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        let hosts = app.config.borrow().static_hosts.clone();
        if hosts.is_empty() {
            // 空态须带**下一步动作** ✓（2026-12-13 修 ✗ UX 守卫抓到 ✓）✓：
            // 旧文案「暂无静态主机。」六个字 ✓ 用户不知道**怎么加** ✗
            // → 只能乱点/退出重进 ✗（用户「没提示」同型 ✗ ✓）✓。
            let empty = Label::new(None);
            {
                let l = empty.clone();
                app.tr_text(move || l.set_text(&tr!("empty.static")));
            }
            empty.set_xalign(0.0);
            empty.set_css_classes(&["muted"]);
            list.append(&empty);
        } else {
            for h in hosts {
                let row = Box::new(Orientation::Horizontal, 8);
                let name = Label::new(Some(&format!("📌 {}（{}:{}）", h.name, h.addr, h.port)));
                name.set_hexpand(true);
                name.set_xalign(0.0);
                row.append(&name);
                let del = Button::new();
                {
                    let b = del.clone();
                    app.tr_text(move || b.set_label(&tr!("btn.del")));
                }
                del.set_css_classes(&["flat"]);
                let app_del = app.clone();
                let list_del = list.clone();
                let error_del = error.clone();
                let addr = h.addr.clone();
                let port = h.port;
                del.connect_clicked(move |_| {
                    app_del.config.borrow_mut().remove_static_host(&addr, port);
                    if let Err(e) = app_del.config.borrow().save() {
                        logsink::push_ui(LogLevel::Warn, &format!("保存静态主机删除失败：{e}"));
                    }
                    rebuild_static_ui(&app_del, list_del.clone(), error_del.clone());
                });
                row.append(&del);
                list.append(&row);
            }
        }
        // 下拉即时同步：清签名强制下一轮重建，并按当前数据立即重建一次。
        app.ra_combo_sig.borrow_mut().clear();
        let devices = app.devices.borrow().clone();
        rebuild_ra_device_combo(
            app,
            &devices,
            &app.trusted_snapshots.borrow(),
            &app.config.borrow().static_hosts,
        );
    }
    {
        // 添加动作经 Rc 共享：按钮点击与地址框回车两条入口同一链路。
        let app = app.clone();
        let addr_entry = static_addr_entry.clone();
        let name_entry = static_name_entry.clone();
        let list = static_list.clone();
        let error = static_error.clone();
        let add_action: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(move || {
            let raw = addr_entry.text().trim().to_string();
            let custom_name = name_entry.text().trim().to_string();
            error.set_visible(false);
            match hermitix_core::config::parse_static_host(&raw) {
                Ok(mut host) => {
                    if !custom_name.is_empty() {
                        host.name = custom_name;
                    }
                    match app.config.borrow_mut().add_static_host(host) {
                        Ok(()) => {
                            if let Err(e) = app.config.borrow().save() {
                                error.set_text(&trf!("err.save_failed", &[("e", &e.to_string())]));
                                error.set_visible(true);
                                return;
                            }
                            addr_entry.set_text("");
                            name_entry.set_text("");
                            rebuild_static_ui(&app, list.clone(), error.clone());
                        }
                        Err(e) => {
                            error.set_text(&e.to_string());
                            error.set_visible(true);
                        }
                    }
                }
                Err(e) => {
                    error.set_text(&e.to_string());
                    error.set_visible(true);
                }
            }
        });
        let btn_add = add_action.clone();
        static_add_btn.connect_clicked(move |_| btn_add());
        // 地址输入框回车即添加（与「添加」按钮同一链路）。
        let act_add = add_action;
        static_addr_entry.connect_activate(move |_| act_add());
    }
    rebuild_static_ui(app, static_list.clone(), static_error.clone());
    form.append(&static_card);

    let (misc_card, _misc_head, misc_box) = section_card(app, "sec.about");
    // 两行排放：常规操作一行、沉浸模式手动切换一行（六键单行会在窄窗口溢出）。
    let misc_row = Box::new(Orientation::Horizontal, 8);
    {
        let app_diag = app.clone();
        let diag_btn = Button::new();
        {
            let b = diag_btn.clone();
            app.tr_text(move || b.set_label(&tr!("btn.diag")));
        }
        diag_btn.set_tooltip_text(Some(
            "自检版本 / 本机 IP / 端口 / 防火墙 / mDNS（网络发现）",
        ));
        diag_btn.connect_clicked(move |_| open_diagnostics(&app_diag));
        misc_row.append(&diag_btn);
    }
    {
        let app_about = app.clone();
        let about_btn = Button::new();
        {
            let b = about_btn.clone();
            app.tr_text(move || b.set_label(&tr!("btn.about")));
        }
        about_btn.connect_clicked(move |_| show_about(&app_about));
        misc_row.append(&about_btn);
    }
    {
        // 退出：与「点关闭最小化」互斥的显式出口（开着最小化策略也能真正退出）。
        let app_exit = app.clone();
        let exit_btn = Button::new();
        {
            let b = exit_btn.clone();
            app.tr_text(move || b.set_label(&tr!("btn.exit")));
        }
        exit_btn.set_css_classes(&["destructive-action"]);
        exit_btn.set_tooltip_text(Some(&tr!("tip.exit_app")));
        exit_btn.connect_clicked(move |_| app_exit.exit_app());
        misc_row.append(&exit_btn);
    }
    misc_box.append(&misc_row);
    let immersive_row = Box::new(Orientation::Horizontal, 8);
    {
        // 沉浸模式手动切换：与「连接后自动进入的窗口形态」互补（后者只在新连接时生效）。
        let app_fs = app.clone();
        let fs_btn = Button::new();
        {
            let b = fs_btn.clone();
            app.tr_text(move || b.set_label(&tr!("btn.fullscreen")));
        }
        fs_btn.set_tooltip_text(Some(&tr!("tip.fullscreen")));
        fs_btn.connect_clicked(move |_| app_fs.set_immersive(ImmersiveMode::Fullscreen));
        immersive_row.append(&fs_btn);
        let app_bl = app.clone();
        let bl_btn = Button::new();
        {
            let b = bl_btn.clone();
            app.tr_text(move || b.set_label(&tr!("btn.borderless")));
        }
        bl_btn.set_tooltip_text(Some(&tr!("tip.borderless")));
        bl_btn.connect_clicked(move |_| app_bl.set_immersive(ImmersiveMode::Borderless));
        immersive_row.append(&bl_btn);
        let app_wd = app.clone();
        let wd_btn = Button::new();
        {
            let b = wd_btn.clone();
            app.tr_text(move || b.set_label(&tr!("btn.windowed")));
        }
        wd_btn.set_tooltip_text(Some(&tr!("tip.windowed")));
        wd_btn.connect_clicked(move |_| app_wd.set_immersive(ImmersiveMode::Windowed));
        immersive_row.append(&wd_btn);
        let immersive_label = Label::new(None);
        {
            let l = immersive_label.clone();
            app.tr_text(move || l.set_text(&tr!("lbl.immersive")));
        }
        immersive_label.set_css_classes(&["muted"]);
        immersive_label.set_valign(Align::Center);
        immersive_row.prepend(&immersive_label);
    }
    misc_box.append(&immersive_row);
    let misc_hint = Label::new(Some(
        "会话中沉浸模式可用 F11（常规↔全屏往返）/ ESC（全屏态退出）快捷键；诊断报告可复制回贴用于报障。",
    ));
    misc_hint.set_xalign(0.0);
    misc_hint.set_wrap(true);
    misc_hint.set_max_width_chars(56);
    misc_hint.set_css_classes(&["muted"]);
    misc_box.append(&misc_hint);
    form.append(&misc_card);
}
