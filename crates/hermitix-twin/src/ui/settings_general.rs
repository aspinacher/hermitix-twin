//! 设置页分节：常规分区（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;
// 规范 §3.6 背景图片行：原生文件选择对话框（gtk4-rs 0.11 v4_6+v4_8 未导出
// FileDialog——与 apps_panel pick_file 同选型；run_async 异步回调）。
use gtk4::{FileChooserAction, FileChooserNative, FileFilter};

pub(crate) fn sec_general(
    app: &AppRef,
    scroll: gtk4::ScrolledWindow,
    collectors: &mut Vec<SettingCollector>,
) -> (gtk4::Box, gtk4::Box) {
    let cfg = app.config.borrow();
    let (general_card, _general_head, general_box) = section_card(app, "sec.general");
    // 规范 §3.6 QA 钩子（bgdark）捕获位：主题「深色」分段按钮引用（钩子见本文件尾部）。
    let mut bgdark_btn: Option<gtk4::Button> = None;
    // P10 三期（规范 §1.2/§3.4 v3）：主题行 = 三态分段（浅色默认/深色/跟随系统）。
    // 点击即写 config.theme + 持久化 + 即时物化（apply_theme 重刷 provider +
    // 日志 TextTag 前景同步）；选中高亮以 config.theme 为单一事实源——控件形态
    // 循 settings_tabs 自绘分段（seg-btn/seg-btn-on 胶囊口径，GTK 既有能力）。
    {
        let row = Box::new(Orientation::Horizontal, 10);
        let caption = Label::new(None);
        caption.set_width_request(170);
        caption.set_xalign(0.0);
        app.tr_text({
            let c = caption.clone();
            move || c.set_text(&tr!("lbl.theme"))
        });
        row.append(&caption);
        let seg_bar = Box::new(Orientation::Horizontal, 8);
        seg_bar.set_css_classes(&["seg-bar"]);
        let choices: [(hermitix_core::ThemeChoice, &'static str); 3] = [
            (hermitix_core::ThemeChoice::Light, "opt.theme.light"),
            (hermitix_core::ThemeChoice::Dark, "opt.theme.dark"),
            (hermitix_core::ThemeChoice::Auto, "opt.theme.auto"),
        ];
        let mut buttons: Vec<(gtk4::Button, hermitix_core::ThemeChoice)> = Vec::new();
        for (choice, key) in choices {
            let btn = gtk4::Button::new();
            app.tr_text({
                let btn = btn.clone();
                move || btn.set_label(&tr!(key))
            });
            // 规范 §3.6 QA 钩子（bgdark）：「深色」档按钮引用留一份给程序化点击
            // （真实主题切换链：config 落盘 + apply_theme + scrim 更新）。
            if choice == hermitix_core::ThemeChoice::Dark {
                bgdark_btn = Some(btn.clone());
            }
            seg_bar.append(&btn);
            buttons.push((btn, choice));
        }
        // 选中高亮：读 config.theme 单一事实源（点击与语言切换共用重绘）。
        let highlight: std::rc::Rc<dyn Fn()> = {
            let app_hl = app.clone();
            let buttons = buttons.clone();
            std::rc::Rc::new(move || {
                let cur = app_hl.config.borrow().theme;
                for (btn, choice) in buttons.iter() {
                    let mut classes: Vec<&str> = vec!["seg-btn"];
                    if *choice == cur {
                        classes.push("seg-btn-on");
                    }
                    btn.set_css_classes(&classes);
                }
            })
        };
        for (btn, choice) in buttons {
            let app_c = app.clone();
            let hl = highlight.clone();
            btn.connect_clicked(move |_| {
                // 幂等：点中已选档不动（不重刷、不落盘）。
                if app_c.config.borrow().theme == choice {
                    return;
                }
                if let Ok(mut cfg) = app_c.config.try_borrow_mut() {
                    cfg.theme = choice;
                    if cfg.save().is_err() {
                        logsink::push_ui(LogLevel::Warn, &tr!("log.theme_save_failed"));
                    }
                }
                // 即时物化：CSS provider 重刷 + 日志 TextTag 前景同步刷新。
                theme::apply_theme(&app_c.win, choice);
                sync_log_tag_colors(&app_c);
                hl();
            });
        }
        // 语言切换重绘：标签重设后高亮态同步刷新（登记即执行一次）。
        app.tr_text({
            let hl = highlight.clone();
            move || hl()
        });
        row.append(&seg_bar);
        general_box.append(&row);
    }
    // ---- 背景图片行（规范 §3.6 v3.1，用户要求 2026-12-17「需要支持自定义背景图片」）----
    // 选择图片/清除 + 状态显示；选中后**复制**入应用数据目录 home-background.*（原
    // 路径失效不影响）；持久化 = 以文件存在为准（无 config 字段；清除 = 删文件）；
    // 渲染 = 首页 .home-bg 层 cover + scrim 随主题（background.rs 物化）。
    let bg_status = Label::new(None);
    bg_status.set_widget_name("bg_image_status");
    bg_status.set_xalign(0.0);
    bg_status.set_hexpand(true);
    bg_status.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    bg_status.set_css_classes(&["muted"]);
    // 状态行刷新：文件存在为单一事实源（无第二份状态；选择/清除/建页各刷一次）。
    let bg_refresh: std::rc::Rc<dyn Fn()> = {
        let s = bg_status.clone();
        std::rc::Rc::new(move || {
            if let Some(p) = background::image_path() {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                s.set_text(&trf!("status.bg_set", &[("name", &name)]));
            } else {
                s.set_text(&tr!("status.bg_none"));
            }
        })
    };
    bg_refresh();
    let bg_pick_btn = Button::new();
    bg_pick_btn.set_widget_name("bg_pick_btn");
    app.tr_text({
        let b = bg_pick_btn.clone();
        move || b.set_label(&tr!("btn.bg_pick"))
    });
    let bg_clear_btn = Button::new();
    bg_clear_btn.set_widget_name("bg_clear_btn");
    app.tr_text({
        let b = bg_clear_btn.clone();
        move || b.set_label(&tr!("btn.bg_clear"))
    });
    bg_clear_btn.set_sensitive(background::image_path().is_some());
    {
        let row = Box::new(Orientation::Horizontal, 10);
        let caption = Label::new(None);
        caption.set_width_request(170);
        caption.set_xalign(0.0);
        app.tr_text({
            let c = caption.clone();
            move || c.set_text(&tr!("lbl.bg_image"))
        });
        row.append(&caption);
        row.append(&bg_status);
        row.append(&bg_pick_btn);
        row.append(&bg_clear_btn);
        general_box.append(&row);
        // 提示行：复制语义 + 作用范围 + 清除语义（规范 §3.6 口径一句话）。
        let hint = Label::new(None);
        hint.set_xalign(0.0);
        hint.set_wrap(true);
        hint.set_css_classes(&["muted"]);
        app.tr_text({
            let h = hint.clone();
            move || h.set_text(&tr!("tip.bg_image"))
        });
        general_box.append(&hint);
        // 选择图片：原生文件对话框（异步）→ 复制入应用目录 → 重物化 + 状态行/药丸。
        {
            let app_pick = app.clone();
            let refresh = bg_refresh.clone();
            let clear_ref = bg_clear_btn.clone();
            bg_pick_btn.connect_clicked(move |_| {
                let dialog = FileChooserNative::new(
                    Some(&tr!("dlg.bg_pick_title")),
                    Some(&app_pick.win),
                    FileChooserAction::Open,
                    None,
                    None,
                );
                let filter = FileFilter::new();
                filter.set_name(Some(&tr!("dlg.bg_pick_filter")));
                for pat in background::IMAGE_PATTERNS {
                    filter.add_pattern(pat);
                }
                dialog.add_filter(&filter);
                // run_async 回调是独立闭包：外层为 Fn 闭包（可反复点击），捕获值
                // 不能在其内部被移走 → 此处各克隆一份引用再交给内层。
                let app_cb = app_pick.clone();
                let refresh_cb = refresh.clone();
                let clear_cb = clear_ref.clone();
                dialog.run_async(move |d, response| {
                    d.destroy();
                    // 取消/关闭 = 静默（用户可重选；非错误语义——与 apps_panel 同口径）。
                    if response != gtk4::ResponseType::Ok && response != gtk4::ResponseType::Accept
                    {
                        return;
                    }
                    let Some(path) = d.file().and_then(|f| f.path()) else {
                        return;
                    };
                    match background::install(&path) {
                        Ok(_) => {
                            background::apply();
                            refresh_cb();
                            clear_cb.set_sensitive(true);
                            app_cb.show_status_pill(&tr!("notice.bg_saved"), false);
                            logsink::push_ui(LogLevel::Info, &tr!("notice.bg_saved"));
                        }
                        Err(e) => {
                            let msg = trf!("err.bg_install_failed", &[("e", &e.to_string())]);
                            app_cb.show_status_pill(&msg, true);
                            logsink::push_ui(LogLevel::Warn, &msg);
                        }
                    }
                });
            });
        }
        // 清除 = 删文件（持久化以文件存在为准，无 config 可写）；状态行/药丸反馈。
        {
            let app_clear = app.clone();
            let refresh = bg_refresh.clone();
            let clear_ref = bg_clear_btn.clone();
            bg_clear_btn.connect_clicked(move |_| {
                if !background::clear() {
                    // 幂等提示：无图（重复点/已清）按「未设置」告知，不当错误。
                    app_clear.show_status_pill(&tr!("status.bg_none"), false);
                    return;
                }
                background::apply();
                refresh();
                clear_ref.set_sensitive(false);
                app_clear.show_status_pill(&tr!("notice.bg_cleared"), false);
                logsink::push_ui(LogLevel::Info, &tr!("notice.bg_cleared"));
            });
        }
    }
    let single_check = CheckButton::new();
    {
        let c = single_check.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.single_instance"))));
    }
    single_check.set_active(cfg.single_instance);
    general_box.append(&single_check);
    let close_check = CheckButton::new();
    {
        let c = close_check.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.minimize_close"))));
    }
    close_check.set_active(cfg.minimize_on_close);
    general_box.append(&close_check);
    // 托盘开关：最小化去向通知区域（托盘小图标）而非任务栏；关闭时置灰。
    let tray_check = CheckButton::new();
    {
        let c = tray_check.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.tray"))));
    }
    tray_check.set_active(cfg.minimize_to_tray);
    tray_check.set_sensitive(cfg.minimize_on_close);
    general_box.append(&tray_check);
    {
        // 关掉「最小化而非退出」时托盘选项没有意义：联动置灰。
        let tray_ref = tray_check.clone();
        close_check.connect_toggled(move |c| tray_ref.set_sensitive(c.is_active()));
    }
    // 原 ☰ 菜单「显示日志区域」：底部日志面板显隐（状态栏常驻折叠按钮，
    // 展开后可拖分隔条调高度，收起只折面板不折状态栏）。下一次启动仍按
    // config.log_area_visible 恢复。
    let log_area_check = CheckButton::new();
    {
        let c = log_area_check.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.log_area"))));
    }
    log_area_check.set_active(app.log_area_visible.get());
    {
        let app_log = app.clone();
        log_area_check.connect_toggled(move |c| app_log.set_log_area_visible(c.is_active()));
    }
    general_box.append(&log_area_check);
    // F-LOGIN-UNLOCK R1 保持登录状态（v0.8 后追加）：被控端开启主机模式期间
    // 保持不锁屏/不息屏/不启屏保（避免「等连接」或「没人看」期间掉登录后
    // 客户端再也找不回机器）。默认开——关掉即完全尊重本机电源/屏保策略
    // （v0.7.x 行为）。实现 = display power::DisplayAwake + ScreenSaverOff 双
    // 守卫，失败仅日志不阻断会话。开启时若本机有组策略/第三方锁屏接管，
    // 以其为准（产品不引导用户改系统设置）。
    let keep_login_check = CheckButton::with_label(&tr!("chk.keep_login"));
    keep_login_check.set_active(cfg.keep_display_awake);
    {
        let app_login = app.clone();
        keep_login_check.connect_toggled(move |c| {
            if let Ok(mut cfg) = app_login.config.try_borrow_mut() {
                cfg.keep_display_awake = c.is_active();
                if cfg.save().is_err() {
                    logsink::push_ui(LogLevel::Warn, &tr!("log.keep_login_save_failed"));
                } else {
                    let note = if c.is_active() {
                        tr!("log.keep_login_on")
                    } else {
                        tr!("log.keep_login_off")
                    };
                    logsink::push_ui(LogLevel::Info, &note);
                }
            }
        });
    }
    general_box.append(&keep_login_check);
    // R3 一键重启（可配置选项，默认关）：开启后客户端观看页出现「重启主机」
    // 按钮（破坏性动作，点击仍需对话框二次确认）。开关即时持久化。
    let reboot_check = CheckButton::new();
    {
        let c = reboot_check.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.allow_reboot"))));
    }
    reboot_check.set_active(cfg.allow_reboot_host);
    {
        let app_reboot = app.clone();
        reboot_check.connect_toggled(move |c| {
            if let Ok(mut cfg) = app_reboot.config.try_borrow_mut() {
                cfg.allow_reboot_host = c.is_active();
                if cfg.save().is_err() {
                    logsink::push_ui(LogLevel::Warn, &tr!("log.reboot_save_failed"));
                }
            }
            // 立即生效：观看页按钮显隐同步（会话内开关即时可见）。
            app_reboot.reboot_btn.set_visible(c.is_active());
        });
    }
    general_box.append(&reboot_check);
    // R3 无人值守·开机自启（可配置选项，默认关）：开启后开机计划任务 + Windows
    // 自动登录（需一次管理员授权；开启前强告知口令存放边界）。配置字段
    // auto_boot_start 只存用户意愿，真实状态以 schtasks/Winlogon 为准。
    let boot_status = autostart::status();
    let boot_start_check = CheckButton::with_label(&tr!("chk.boot_start"));
    boot_start_check.set_widget_name("boot_start_check");
    boot_start_check
        .set_active(app.config.borrow().auto_boot_start || boot_status.auto_logon_ready);
    {
        let app_boot = app.clone();
        let boot_start_check_c = boot_start_check.clone();
        boot_start_check.connect_toggled(move |c| {
            if !c.is_sensitive() {
                return; // 结果回写中，忽略程序态翻转
            }
            let active = c.is_active();
            let app_boot_c = app_boot.clone();
            if active {
                // 开启：走口令收集 → 提权流程（结果轮询成功后 reflect 翻转）。
                app_boot_c.enable_boot_start();
            } else {
                // 关闭：清 Winlogon + 删计划任务（同样提权，成功后才翻转配置）。
                app_boot_c.disable_boot_start();
            }
            // 真实态以系统为准，UI 勾选暂由结果回写（reflect_boot_start_switch）。
            let _ = boot_start_check_c;
        });
    }
    general_box.append(&boot_start_check);
    // 当前真实系统态都落这行——不再依赖对话框临时 Label（对话框一销毁轮询
    // 链即断，结果永远到不了界面；`boot_start_status` 命名供递归查找回写）。
    let boot_start_status = Label::new(Some(&boot_start_status_text(&boot_status)));
    boot_start_status.set_widget_name("boot_start_status");
    boot_start_status.set_xalign(0.0);
    boot_start_status.add_css_class("dim-label");
    general_box.append(&boot_start_status);
    // 本机锁屏/登录画面；授权只在首次启用时发生一次，之后不再弹窗。
    let secure_status = Label::new(Some(&secure_capture_status_text()));
    secure_status.set_widget_name("secure_capture_status");
    secure_status.set_xalign(0.0);
    secure_status.set_css_classes(&["dim-label"]);
    general_box.append(&secure_status);
    {
        let app_helper = app.clone();
        let secure_btn = Button::new();
        {
            let b = secure_btn.clone();
            // 标签与 tooltip 一并登记（静态 chrome，语言切换热重设）。
            app.tr_text(move || {
                b.set_label(&tr!("btn.secure_capture"));
                b.set_tooltip_text(Some(&tr!("tip.secure_capture")));
            });
        }
        secure_btn.connect_clicked(move |b| {
            b.set_sensitive(false);
            // 若本进程已提权（用户刚授权过重进），直接提示已就绪。
            if crate::winsession::is_elevated() {
                app_helper.set_secure_status(&tr!("status.secure_already_elevated"));
                b.set_sensitive(true);
                return;
            }
            match crate::autostart::elevate_apply("") {
                Ok(()) => {
                    app_helper.set_secure_status(&tr!("status.secure_grant_started"));
                    logsink::push_ui(LogLevel::Info, &tr!("log.secure_grant_awaiting"));
                    // 授权成功后提权副本会启动；本进程交由用户关闭（不强制退出，
                    // 避免用户还没点允许就丢了界面）。
                }
                Err(e) => {
                    app_helper.set_secure_status(&trf!(
                        "status.secure_grant_incomplete",
                        &[("e", &e.user_message)]
                    ));
                    logsink::push_ui(
                        LogLevel::Warn,
                        &trf!("err.secure_capture", &[("e", &e.user_message)]),
                    );
                    b.set_sensitive(true);
                }
            }
        });
        general_box.append(&secure_btn);
    }
    // 默认隐藏（UI 规范 v2 §3.2 干净视频）；开启后主机页「↑ fps·Mbps·片/s」与观看页
    // 「↓ fps·Mbps·丢帧·音频水位」两处统计 Label 显示（数据照常统计，只影响展示）。
    // 沉浸态本就整体隐藏观看页标题行（含统计），不受本开关影响。
    let stats_check = CheckButton::new();
    {
        let c = stats_check.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.stats"))));
    }
    stats_check.set_active(app.config.borrow().show_stats);
    {
        let app_stats = app.clone();
        stats_check.connect_toggled(move |c| {
            let show = c.is_active();
            app_stats.host_stats.set_visible(show);
            app_stats.watch_stats.set_visible(show);
            if let Ok(mut cfg) = app_stats.config.try_borrow_mut() {
                cfg.show_stats = show;
                if cfg.save().is_err() {
                    logsink::push_ui(LogLevel::Warn, &tr!("log.stats_save_failed"));
                }
            }
        });
    }
    general_box.append(&stats_check);
    // P10（规范 §0 非目标）：浅色主题一期不做——主题选择下拉下线，
    // 色板恒为 Moonlight 深色（theme.rs 单一色板）；config.theme 字段保留
    // 不迁移，二期恢复多主题时再挂回下拉。
    // 界面语言（R2 P1，v0.6）：两档下拉；切换即写 config.language 并全量重设
    // 已登记静态文案（导航/页头/分区标题/按钮）。动态消息文案（状态行/错误）
    // 未入登记表——重启后完全生效（提示行已说明；P2 抽取后消除该差异）。
    // 词条链：内嵌 zh-CN/en 双表 + 应用目录 locales/{code}.json 按键覆盖。
    let lang_combo = ComboBoxText::new();
    for l in Lang::ALL {
        lang_combo.append(Some(l.code()), l.label());
    }
    lang_combo.set_active_id(Some(Lang::from_code(&cfg.language).code()));
    if lang_combo.active().is_none() {
        lang_combo.set_active_id(Some(Lang::ZhCn.code()));
    }
    {
        // 行标题经词条表登记（随语言切换）；布局与 setting_row 同构。
        let row = Box::new(Orientation::Horizontal, 10);
        let caption = Label::new(None);
        caption.set_width_request(170);
        caption.set_xalign(0.0);
        app.tr_text({
            let c = caption.clone();
            move || c.set_text(&tr!("set.language"))
        });
        lang_combo.set_hexpand(true);
        row.append(&caption);
        row.append(&lang_combo);
        general_box.append(&row);
        let lang_hint = Label::new(None);
        lang_hint.set_xalign(0.0);
        lang_hint.set_wrap(true);
        lang_hint.set_css_classes(&["muted"]);
        app.tr_text({
            let h = lang_hint.clone();
            move || h.set_text(&tr!("set.language_hint"))
        });
        general_box.append(&lang_hint);
    }
    block_scroll_warp(&lang_combo, &scroll);
    {
        let app_lang = app.clone();
        let combo = lang_combo.clone();
        combo.connect_changed(move |c| {
            let Some(id) = c.active_id() else { return };
            let lang = Lang::from_code(&id);
            i18n::set_lang(lang);
            if let Ok(mut cfg) = app_lang.config.try_borrow_mut() {
                cfg.language = lang.code().to_string();
                if cfg.save().is_err() {
                    logsink::push_ui(LogLevel::Warn, &tr!("err.language_save_failed"));
                }
            }
            app_lang.apply_language();
        });
    }
    // core clamp_pin_refresh_secs 兜底（10s 下限防竞速、3600s 上限防形同不轮换）。
    // 切换即写配置并即时生效——host 轮换 ticker 每 tick 现读本字段，无需重启。
    let pin_combo = ComboBoxText::new();
    for (id, label) in [
        ("15", tr!("opt.general.pin.15").as_str()),
        ("30", tr!("opt.general.pin.30").as_str()),
        ("60", tr!("opt.general.pin.60").as_str()),
        ("300", tr!("opt.general.pin.300").as_str()),
        ("0", tr!("opt.general.pin.0").as_str()),
    ] {
        pin_combo.append(Some(id), label);
    }
    {
        pin_combo.set_active_id(Some(
            &hermitix_core::clamp_pin_refresh_secs(cfg.pin_refresh_secs).to_string(),
        ));
        if pin_combo.active().is_none() {
            pin_combo.set_active_id(Some("60"));
        }
    }
    block_scroll_warp(&pin_combo, &scroll);
    {
        let app_pin_cfg = app.clone();
        let combo = pin_combo.clone();
        combo.connect_changed(move |c| {
            let Some(id) = c.active_id() else { return };
            let Ok(secs) = id.parse::<u64>() else { return };
            let secs = hermitix_core::clamp_pin_refresh_secs(secs);
            if let Ok(mut cfg) = app_pin_cfg.config.try_borrow_mut() {
                if cfg.pin_refresh_secs != secs {
                    cfg.pin_refresh_secs = secs;
                    if cfg.save().is_err() {
                        logsink::push_ui(LogLevel::Warn, &tr!("log.pin_rotation_save_failed"));
                    }
                }
            }
            // 轮换 ticker 下个 tick 即按新周期判定；在途会话与已展示的码不变。
            if let Some(hint) = app_pin_cfg.host_pointer_hint.borrow_mut().take() {
                hint.set_text(&pin_hint_text(secs));
            }
            // 分享本机页配对码说明行的 {desc} 同步刷新（低-7 H：原构建期快照
            // 在改档后不更新；host_pair_note 与 host_pointer_hint 同款槽位）。
            if let Some(note) = app_pin_cfg.host_pair_note.borrow().as_ref() {
                note.set_text(&trf!(
                    "host.pair_note",
                    &[("desc", &pin_rotation_desc(secs))]
                ));
            }
        });
    }
    setting_row(&general_box, &tr!("lbl.pin_rotation"), &pin_combo);
    let pin_hint = Label::new(None);
    pin_hint.set_xalign(0.0);
    pin_hint.set_wrap(true);
    pin_hint.set_css_classes(&["muted"]);
    {
        let secs = hermitix_core::clamp_pin_refresh_secs(app.config.borrow().pin_refresh_secs);
        pin_hint.set_text(&pin_hint_text(secs));
    }
    general_box.append(&pin_hint);
    *app.host_pointer_hint.borrow_mut() = Some(pin_hint.clone());

    collectors.push(std::boxed::Box::new({
        let single_check = single_check.clone();
        let close_check = close_check.clone();
        let tray_check = tray_check.clone();
        let pin_combo = pin_combo.clone();
        move |cfg: &mut Config| {
            cfg.single_instance = single_check.is_active();
            cfg.minimize_on_close = close_check.is_active();
            cfg.minimize_to_tray = tray_check.is_active();
            // 配对码轮换周期（id 即秒数；0 = 关闭自动轮换）：钳制交给 core 纯函数。
            let pin_refresh_secs = hermitix_core::clamp_pin_refresh_secs(
                pin_combo
                    .active_id()
                    .and_then(|id| id.parse::<u64>().ok())
                    .unwrap_or(hermitix_core::PIN_REFRESH_DEFAULT_SECS),
            );
            cfg.pin_refresh_secs = pin_refresh_secs;
            Ok(())
        }
    }));

    // 调试专用视觉 QA 钩子（HT_UI_SHOT=bgclear/bgdark，与 connect_panel viewswitch
    // 同纪律）：bgclear = 程序化点「清除」（真实清除链：删文件→重物化→状态行）；
    // bgdark = 程序化点主题「深色」档（真实主题切换链：config 落盘 + apply_theme
    // + scrim 更新）。release 构建整体剔除；截图脚本 .localdata/ht-bgimage-shots.ps1。
    #[cfg(debug_assertions)]
    if std::env::var("HT_UI_SHOT").as_deref() == Ok("bgclear") {
        let b = bg_clear_btn.clone();
        glib::timeout_add_local(Duration::from_millis(1500), move || {
            b.emit_by_name::<()>("clicked", &[]);
            glib::ControlFlow::Break
        });
    }
    #[cfg(debug_assertions)]
    if std::env::var("HT_UI_SHOT").as_deref() == Ok("bgdark") {
        if let Some(b) = bgdark_btn {
            glib::timeout_add_local(Duration::from_millis(1500), move || {
                b.emit_by_name::<()>("clicked", &[]);
                glib::ControlFlow::Break
            });
        }
    }

    (general_card, general_box)
}
