//! watch_panel（P10 §3.2 流化页：全屏优先 + overlay 3s 自动显隐）。
//!
//! 公开路径经母文件 `pub(crate) use` re-export 不变（调用方无需改路径）。
use super::*;

pub(crate) fn build_watch_page(app: &AppRef) -> Box {
    // 壳容器在 build() 预先建好（App 持有）：装内容等价于现建现填。
    let page = app.watch_page_root.clone();
    page.set_margin_start(16);
    page.set_margin_end(16);
    page.set_margin_top(12);
    page.set_margin_bottom(12);

    // ---- 视频画布（§3.2：视频占满窗口；沉浸态去边距贴边）----
    let canvas = Box::new(Orientation::Vertical, 0);
    canvas.set_css_classes(&["video-canvas"]);
    canvas.append(&app.watch_picture);
    app.watch_picture.set_hexpand(true);
    app.watch_picture.set_vexpand(true);
    app.watch_picture.set_can_shrink(true);
    let canvas_frame = Frame::new(None);
    canvas_frame.set_child(Some(&canvas));
    canvas_frame.set_vexpand(true);
    canvas_frame.set_hexpand(true);
    let overlay = Overlay::new();
    overlay.set_child(Some(&canvas_frame));
    // 鼠标移动/触摸 → 唤起 overlay chrome（3s 后再隐；§3.2）。画布上的输入
    // motion 控制器在 input.rs（回传用）；这里只负责 chrome 唤起。
    {
        let motion = EventControllerMotion::new();
        let app_w1 = app.clone();
        let app_w2 = app.clone();
        motion.connect_motion(move |_, _x, _y| app_w1.wake_stream_chrome());
        motion.connect_enter(move |_, _x, _y| app_w2.wake_stream_chrome());
        overlay.add_controller(motion);
    }

    // ---- 顶部 overlay（§3.2：主机名 + 会话统计小字半透；bg 88% 渐变底纹）----
    let title_row = app.watch_title_row.clone();
    title_row.set_css_classes(&["stream-top"]);
    title_row.set_halign(Align::Fill);
    title_row.set_valign(Align::Start);
    app.watch_host_name.set_css_classes(&["stream-host"]);
    app.watch_host_name.set_xalign(0.0);
    app.watch_host_name
        .set_ellipsize(gtk4::pango::EllipsizeMode::End);
    title_row.append(&app.watch_host_name);
    app.watch_title
        .set_css_classes(&["big-status", "stream-label"]);
    app.watch_title.set_text(&tr!("status.watching"));
    title_row.append(&app.watch_title);
    let title_spacer = Box::new(Orientation::Horizontal, 0);
    title_spacer.set_hexpand(true);
    title_row.append(&title_spacer);
    app.watch_stats.set_hexpand(true);
    app.watch_stats.set_xalign(1.0);
    app.watch_stats
        .set_css_classes(&["stat-mono", "stream-label"]);
    app.watch_stats
        .set_ellipsize(gtk4::pango::EllipsizeMode::End);
    title_row.append(&app.watch_stats);
    title_row.set_visible(false); // 进入观看页后由 wake_stream_chrome 唤起，3s 自隐。
    overlay.add_overlay(&title_row);

    // 沉浸态浮动退出条（F11/ESC 之外给鼠标用户出路）。
    let hint = app.immersive_hint.clone();
    hint.set_halign(Align::End);
    hint.set_valign(Align::Start);
    hint.set_margin_top(16);
    hint.set_margin_end(16);
    hint.set_visible(false); // 仅沉浸态出现
    let hint_label = Label::new(None);
    {
        let l = hint_label.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.immersive_hint")));
    }
    hint_label.set_css_classes(&["muted"]);
    hint_label.set_margin_end(8);
    hint_label.set_valign(Align::Center);
    let exit_btn = Button::new();
    {
        let b = exit_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.exit_watch")));
    }
    exit_btn.set_css_classes(&["immersive-exit"]);
    exit_btn.set_tooltip_text(Some(&tr!("tip.exit_immersive")));
    hint.append(&hint_label);
    hint.append(&exit_btn);
    overlay.add_overlay(&hint);

    // ---- 主机状态引导卡片（M4-B）：不可用/未知时浮在画面之上——原因 + 恢复
    // 步骤。沉浸态同样可见（不随 chrome 收束）：引导信息比画面装饰更重要。
    let card = app.guide_card.clone();
    card.set_css_classes(&["guide-card"]);
    // GTK4 CSS 无 max-width、size-allocate 不可连接，故用 250ms 门控轮询：
    // 仅观看页活动时读取 overlay 实际宽度并请求卡宽（封顶 540、下限 340）。
    card.set_width_request(540);
    let card_alloc = card.clone();
    let overlay_alloc = overlay.clone();
    let app_alloc = app.clone();
    glib::timeout_add_local(Duration::from_millis(250), move || {
        if app_alloc.page.get() == PAGE_WATCH {
            let want = (overlay_alloc.width() - 40).clamp(340, 540);
            if card_alloc.width_request() != want {
                card_alloc.set_width_request(want);
            }
        }
        glib::ControlFlow::Continue
    });
    card.set_halign(Align::Center);
    card.set_valign(Align::Center);
    card.set_visible(false); // 仅 HostState 需要引导时显示
    app.guide_title.set_css_classes(&["guide-title"]);
    app.guide_title.set_xalign(0.0);
    card.append(&app.guide_title);
    app.guide_reason.set_wrap(true);
    app.guide_reason.set_xalign(0.0);
    app.guide_reason.set_max_width_chars(52);
    card.append(&app.guide_reason);
    app.guide_steps.set_wrap(true);
    app.guide_steps.set_xalign(0.0);
    app.guide_steps.set_max_width_chars(52);
    app.guide_steps.set_css_classes(&["guide-steps"]);
    card.append(&app.guide_steps);
    app.guide_screen.set_can_shrink(true);
    app.guide_screen.set_halign(Align::Center);
    app.guide_screen.set_visible(false);
    card.append(&app.guide_screen);
    let card_btns = Box::new(Orientation::Horizontal, 8);
    card_btns.set_halign(Align::End);
    app.guide_dismiss.set_css_classes(&["flat"]);
    app.guide_dismiss
        .set_tooltip_text(Some(&tr!("tip.guide_dismiss")));
    app.guide_retry.set_css_classes(&["suggested-action"]);
    app.guide_retry
        .set_tooltip_text(Some(&tr!("tip.guide_retry")));
    card_btns.append(&app.guide_capture);
    card_btns.append(&app.guide_dismiss);
    card_btns.append(&app.guide_retry);
    card.append(&card_btns);
    overlay.add_overlay(&card);

    // ---- 组合工具条（按键映射 P4 固定集八项）：右下角浮层，避让底部条。----
    // 常规态常显可折叠；沉浸态随画面侧 motion 唤起（wake_stream_chrome 同机制）。
    {
        let bar = app.combo_overlay.clone();
        bar.set_css_classes(&["combo-bar"]);
        bar.set_halign(Align::End);
        bar.set_valign(Align::End);
        bar.set_margin_bottom(72);
        bar.set_margin_end(16);
        bar.set_visible(!app.immersive.get().is_immersive());
        let btn = app.combo_buttons.clone();
        btn.set_css_classes(&["combo-buttons"]);
        for item in COMBO_TOOLBAR_ITEMS {
            let b = Button::with_label(item.label);
            b.set_css_classes(&["combo-btn", "flat"]);
            // tooltip 走 tr_text 登记：语言热切换时随 apply_language 重设。
            // 置灰态按当前 sensitive 还原对应 tooltip。
            {
                let bt = b.clone();
                let hint_key = item.hint_key;
                app.tr_text(move || {
                    let hint = tr!(hint_key);
                    if bt.is_sensitive() {
                        bt.set_tooltip_text(Some(&hint));
                    } else {
                        bt.set_tooltip_text(Some(&combo_blocked_tooltip(&hint)));
                    }
                });
            }
            b.set_focus_on_click(true);
            let spec = *item;
            let app_c = app.clone();
            b.connect_clicked(move |_| app_c.send_combo(&spec));
            btn.append(&b);
            app.combo_btn_widgets.borrow_mut().push(b.clone());
        }
        let toggle = Button::from_icon_name("document-properties-symbolic");
        toggle.set_css_classes(&["combo-toggle", "flat"]);
        toggle.set_tooltip_text(Some(&tr!("tip.combo_toggle")));
        let app_t = app.clone();
        toggle.connect_clicked(move |_| app_t.toggle_combo_collapsed());
        bar.append(&btn);
        bar.append(&toggle);
        overlay.add_overlay(&bar);
        // Nack toast（设计 4.7）：3 秒非模态提示指向具体按钮 + 原因。
        let toast = Label::new(None);
        toast.set_css_classes(&["combo-toast", "error-text"]);
        toast.set_halign(Align::End);
        toast.set_valign(Align::End);
        toast.set_margin_end(16);
        toast.set_margin_bottom(140);
        toast.set_visible(false);
        overlay.add_overlay(&toast);
        *app.combo_toast.borrow_mut() = Some(toast.clone());
        // 发送结果回执行（未连接/已发送）：与工具条同浮层（保持原挂载行为）。
        let status = Label::new(None);
        status.set_css_classes(&["combo-status", "muted"]);
        status.set_visible(false);
        *app.combo_status.borrow_mut() = Some(status);
    }

    // ---- 底部 overlay（§3.2：断开 = danger 幽灵按钮，点按即确认不再二次弹窗；
    // 设置 gear；音频/显示模式等会话控制同排保留——功能零删减口径）。----
    let bar = app.watch_controls.clone();
    bar.set_css_classes(&["stream-bottom"]);
    bar.set_halign(Align::Fill);
    bar.set_valign(Align::End);
    let sec = Label::new(None);
    {
        let l = sec.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.encrypted")));
    }
    sec.set_css_classes(&["stream-label"]);
    bar.append(&sec);
    // M4-E：对方显示模式切换入口（复制/仅第二屏幕/扩展/仅电脑屏幕）。
    let disp_label = Label::new(None);
    {
        let l = disp_label.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.remote_display")));
    }
    disp_label.set_css_classes(&["stream-label"]);
    bar.append(&disp_label);
    for m in DisplayMode::ALL {
        // active_id = m.label() 原文（身份）；仅展示文本走词条映射。
        app.watch_display_combo
            .append(Some(m.label()), &display_mode_hint(m));
    }
    app.watch_display_combo
        .set_tooltip_text(Some(&tr!("tip.display_mode")));
    app.watch_display_combo.set_sensitive(false);
    bar.append(&app.watch_display_combo);
    app.watch_display_status.set_css_classes(&["stream-label"]);
    app.watch_display_status.set_wrap(true);
    app.watch_display_status.set_max_width_chars(20);
    bar.append(&app.watch_display_status);
    // R6 P2 复制模式提示行（非复制模式恒空，不占视觉）。
    app.mirror_hint.set_css_classes(&["stream-label"]);
    app.mirror_hint.set_wrap(false);
    bar.append(&app.mirror_hint);
    let bar_spacer = Box::new(Orientation::Horizontal, 0);
    bar_spacer.set_hexpand(true);
    bar.append(&bar_spacer);
    let vol_label = Label::new(None);
    {
        let l = vol_label.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.volume")));
    }
    vol_label.set_css_classes(&["stream-label"]);
    bar.append(&vol_label);
    bar.append(&app.volume_scale);
    app.watch_audio_info.set_css_classes(&["stream-label"]);
    bar.append(&app.watch_audio_info);
    // R3 一键重启（可配置选项，默认关）：破坏性动作双重确认（对话框）。
    app.reboot_btn.set_label(&tr!("btn.reboot_host"));
    app.reboot_btn.set_css_classes(&["destructive-action"]);
    app.reboot_btn
        .set_visible(app.config.borrow().allow_reboot_host);
    bar.append(&app.reboot_btn);
    // 断开（§3.2：danger 幽灵按钮；点按即确认、不再二次弹窗）。
    let disconnect = Button::new();
    app.tr_text({
        let b = disconnect.clone();
        move || b.set_label(&tr!("btn.disconnect"))
    });
    disconnect.set_css_classes(&["btn-danger-quiet"]);
    bar.append(&disconnect);
    // 设置 gear（§3.2 底部 = 断开 + 设置）：切设置页（会话后台继续，chip 回看）。
    let gear = Button::from_icon_name("emblem-system-symbolic");
    gear.set_css_classes(&["flat"]);
    {
        let g = gear.clone();
        app.tr_text(move || g.set_tooltip_text(Some(&tr!("tip.stream_settings"))));
    }
    {
        let app_g = app.clone();
        gear.connect_clicked(move |_| app_g.switch_nav_page(PAGE_SET));
    }
    bar.append(&gear);
    bar.set_visible(false); // 进入观看页后由 wake_stream_chrome 唤起，3s 自隐。
    overlay.add_overlay(&bar);

    page.append(&overlay);

    {
        let app = app.clone();
        disconnect.connect_clicked(move |_| app.stop_session());
    }
    // R3 一键重启：破坏性动作二次确认（对话框），确认后发指令。
    {
        let app_btn = app.clone();
        app.reboot_btn
            .connect_clicked(move |_| app_btn.confirm_reboot_host());
    }
    {
        let app = app.clone();
        exit_btn.connect_clicked(move |_| app.set_immersive(ImmersiveMode::Windowed));
    }
    // M4-B 引导卡片按钮：「知道了」仅收起；「返回主机列表」断开回首页。
    {
        let app = app.clone();
        let dismiss = app.guide_dismiss.clone();
        dismiss.connect_clicked(move |_| app.hide_guide_card());
    }
    {
        let app = app.clone();
        let retry = app.guide_retry.clone();
        retry.connect_clicked(move |_| app.stop_session());
    }
    {
        let app = app.clone();
        let cap = app.guide_capture.clone();
        cap.connect_clicked(move |b| {
            b.set_sensitive(false);
            let tx = app.tx.borrow().clone();
            let dir = crate::secure_desktop::shot_dir();
            let id = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let out = dir.join(format!("secure-{id}.jpg"));
            // 词条在主线程查表；子线程只做 {e} 替换。
            let fail_tpl = tr!("watch.capture_fail");
            let tx2 = tx.clone();
            let _ = std::thread::Builder::new()
                .name("secure-shot-btn".into())
                .spawn(move || {
                    let msg = match crate::secure_desktop::capture_to_jpeg(&out) {
                        Ok(_) => UiMessage::SecureShot(out.display().to_string()),
                        Err(e) => UiMessage::Status(fail_tpl.replace("{e}", &e.to_string())),
                    };
                    if let Some(tx2) = tx2 {
                        let _ = tx2.send_blocking(msg);
                    }
                });
            // 2 秒后恢复按钮（无论成败都可再试）。
            let b2 = b.clone();
            let serial = app.feedback_serial.get().wrapping_add(1);
            app.feedback_serial.set(serial);
            let app_ser = app.clone();
            glib::timeout_add_local(Duration::from_secs(2), move || {
                if app_ser.feedback_serial.get() != serial {
                    return glib::ControlFlow::Break;
                }
                b2.set_sensitive(true);
                glib::ControlFlow::Break
            });
        });
    }
    {
        let app = app.clone();
        let vol = app.volume_scale.clone();
        vol.connect_value_changed(move |s| {
            if let Some(rt) = app.runtime.borrow().as_ref() {
                rt.set_volume(s.value() as f32);
            }
        });
    }
    // M4-E：对方显示模式切换——选择后经加密通道送往主机执行（回执驱动状态行）。
    {
        let app = app.clone();
        let combo = app.watch_display_combo.clone();
        combo.connect_changed(move |c| {
            if !c.is_sensitive() {
                return; // 构建期/无会话填充不触发发送
            }
            let Some(label) = c.active_id() else { return };
            let Some(mode) = display_mode_by_label(&label) else {
                return;
            };
            if app.display_current.get() == Some(mode) {
                return; // 程序回写当前模式，不重复发送
            }
            let target = app.input_target.borrow().clone();
            match app.runtime.borrow().as_ref() {
                Some(rt) => match rt.send_display_mode(mode, &target) {
                    Ok(()) => app.watch_display_status.set_text(&trf!(
                        "watch.switching",
                        &[("mode", &display_mode_label(mode))]
                    )),
                    Err(e) => app
                        .watch_display_status
                        .set_text(&trf!("err.send_failed_watch", &[("e", &e.to_string())])),
                },
                None => app
                    .watch_display_status
                    .set_text(&tr!("status.display_no_session")),
            }
        });
    }
    page
}

/// 把当前日志面板高度写入配置（保存失败仅记日志，不阻断交互/退出）。
pub(crate) fn write_window_size(app: &App) {
    let (w, h) = (app.win.width(), app.win.height());
    if w <= 1 || h <= 1 {
        return;
    }
    let mut cfg = app.config.borrow_mut();
    if cfg.window_width == w as u32 && cfg.window_height == h as u32 {
        return;
    }
    cfg.window_width = w as u32;
    cfg.window_height = h as u32;
    if let Err(e) = cfg.save() {
        logsink::push_ui(
            LogLevel::Warn,
            &trf!("log.window_size_save_failed", &[("e", &e.to_string())]),
        );
    }
}

pub(crate) fn write_log_panel_height(app: &App) {
    let height = app.log_height.get();
    app.config.borrow_mut().log_panel_height = height;
    if let Err(e) = app.config.borrow().save() {
        logsink::push_ui(
            LogLevel::Warn,
            &trf!("log.log_height_save_failed", &[("e", &e.to_string())]),
        );
    }
}

/// 持久化日志面板高度（去抖 800ms）：拖动分隔条每像素都在改高度，
/// 停顿超过一个拖动间隔才写一次。
pub(crate) fn schedule_persist_log_height(app: &AppRef) {
    let gen = app.log_save_gen.get().wrapping_add(1);
    app.log_save_gen.set(gen);
    let app = app.clone();
    glib::timeout_add_local(Duration::from_millis(800), move || {
        if app.log_save_gen.get() != gen {
            return glib::ControlFlow::Break; // 又有新拖动：交给最后一次
        }
        write_log_panel_height(&app);
        glib::ControlFlow::Break
    });
}

/// TextTag 是 TextBuffer 级对象，不继承 widget CSS：CSS 换色影响不到
/// 已渲染的日志行，必须在主题切换/刷新时显式更新 tag 前景。
pub(crate) fn sync_log_tag_colors(app: &App) {
    let p = theme::current_palette();
    let table = app.log_view.buffer().tag_table();
    if let Some(tag) = table
        .lookup("log-error")
        .and_then(|t| t.downcast::<gtk4::TextTag>().ok())
    {
        tag.set_foreground_rgba(Some(&rgba_of(p.danger_fg)));
    }
    if let Some(tag) = table
        .lookup("log-warn")
        .and_then(|t| t.downcast::<gtk4::TextTag>().ok())
    {
        tag.set_foreground_rgba(Some(&rgba_of(p.warning_fg)));
    }
    if let Some(tag) = table
        .lookup("log-info")
        .and_then(|t| t.downcast::<gtk4::TextTag>().ok())
    {
        tag.set_foreground_rgba(Some(&rgba_of(p.info_fg)));
    }
    if let Some(tag) = table
        .lookup("log-debug")
        .and_then(|t| t.downcast::<gtk4::TextTag>().ok())
    {
        tag.set_foreground_rgba(Some(&rgba_of(p.text_dim)));
    }
}

/// 静态版式规则（P10 §2 字体阶梯 + §3 节奏令牌；一次挂载不再变动）。
/// 全部色值移交 `crate::theme`（运行时物化）；本函数只含字体/间距/圆角/
/// 过渡。字体阶梯（§2）：页标题 16 medium（治理 wave G2：工作区四页标题
/// 并入 ≤40px 工具行；G4 设置页同档）；H1 页标题 22 semibold 已退役使用
/// （样式保留，G2 断言守卫）；
/// 卡片标题 15-16 medium；正文 13-14 regular；辅助 11-12（text2 色由
/// theme 给）；PIN 输入 24-28 等宽数字加字距。CJK 可读性下限：含中文
/// 文字不低于 12px。
/// 节奏（§3）：卡片 padding 16px 20px、圆角 14px；磁贴圆角 14；配对卡 16；
/// 过渡全局 130ms ease；药丸圆角 999px。边框减密（治理 wave G3）：磁贴/行/卡片
/// 不再声明常驻边框宽度（默认无框，状态边框颜色由 theme provider 给）；其余
/// 带描边组件仍只声明宽度与线型。应用网格/占位砖的圆角与字号（G3 自一次性
/// CSS 迁入）也在本层承载。页头紧凑按钮（治理 wave G4）：.head-btn 只承载
/// 版式（padding/min-height，零色值）——设置页页头保存/诊断等 ≤40px 行按钮
/// 共用此档；色档仍由 theme provider 给（suggested-action/flat）。
/// v0.17.2 缺陷波 F3②：.head-btn 垂直 padding 4→2px（min-height 32 红线保留，
/// 2px 属 4pt 机检既定 compact 豁免档），使设置页头按钮行收敛 ≤40px；
/// .settings-head-tabs .seg-btn 同档收敛页签高度（仅设置页头行，机制零改动）。
pub(crate) fn load_css() {
    let css = CssProvider::new();
    css.load_from_data(
        " \
         window { font-family: 'Segoe UI','Microsoft YaHei UI','Microsoft YaHei','Noto Sans CJK SC',sans-serif; } \
        .page-title { font-size: 22px; font-weight: 600; letter-spacing: 0.2px; } \
         .page-head-title { font-size: 16px; font-weight: 500; letter-spacing: 0.2px; } \
        .page-subtitle { font-size: 12px; } \
         .head-btn { padding: 2px 12px; min-height: 32px; } \
         .settings-head-tabs .seg-btn { padding: 2px 12px; } \
         .section-card { border-radius: 14px; padding: 16px 20px; } \
         .section-title { font-size: 15px; font-weight: 500; letter-spacing: 0.2px; } \
         .guide-card { padding: 20px 24px; border-radius: 14px; } \
         .video-canvas { border-radius: 14px; } \
         .role-title { font-size: 17px; font-weight: 700; letter-spacing: 0.2px; } \
         .guide-title { font-size: 15px; font-weight: 600; letter-spacing: 0.2px; } \
         .big-status { font-size: 13px; font-weight: 600; } \
         .stream-host { font-size: 15px; font-weight: 600; letter-spacing: 0.2px; } \
         .pair-title { font-size: 16px; font-weight: 600; letter-spacing: 0.2px; } \
         .pair-host { font-size: 13px; } \
         .pair-card { border-radius: 16px; padding: 20px 24px; } \
         .host-tile { border-radius: 14px; padding: 12px 16px; \
           transition: background-color 130ms ease, border-color 130ms ease; } \
         .tile-name { font-size: 15px; font-weight: 500; } \
         .tile-addr { font-size: 12px; } \
         .tile-dot { font-size: 12px; } \
         .host-row { border-radius: 10px; padding: 5px 12px; min-height: 34px; \
           transition: background-color 130ms ease, border-color 130ms ease; } \
         .row-name { font-size: 13px; font-weight: 500; } \
         .row-addr { font-size: 11px; } \
         .row-entry { font-size: 12px; font-weight: 500; } \
         .stream-top { padding: 8px 16px; } \
         .stream-bottom { padding: 8px 16px; } \
         .stream-label { font-size: 12px; } \
         .status-pill { border-radius: 999px; padding: 8px 16px; \
           border-width: 1px; border-style: solid; } \
         .pin-code { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 26px; \
           font-weight: 700; letter-spacing: 8px; } \
         .pin-code-lg { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 32px; \
           font-weight: 700; letter-spacing: 12px; margin: 8px 0; } \
         .pin-address { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 13px; \
           opacity: 0.95; } \
         .stat-mono { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 13px; } \
         .muted { font-size: 12px; } \
         .steps-hint { font-size: 12px; } \
         .guide-steps { font-size: 12px; } \
         .online-text { font-size: 13px; font-weight: 600; opacity: 1.0; } \
         .legacy-row label { opacity: 0.75; } \
         .top-status { font-size: 13px; opacity: 0.92; margin-left: 12px; } \
         .bar-status { font-size: 13px; opacity: 0.92; } \
         .log-view { font-size: 14px; } \
         .app-title { font-size: 15px; font-weight: 700; letter-spacing: 0.2px; } \
         .app-title-version { font-size: 12px; opacity: 0.72; } \
         .app-grid-brick { border-radius: 14px; } \
         .app-grid-letter { font-size: 36px; font-weight: 700; } \
         .app-tile-fb { border-radius: 10px; font-size: 20px; font-weight: 700; } \
         .app-art { border-radius: 10px; } \
         list.nav-rail { padding: 8px 0 12px; } \
         list.nav-rail > row { border-radius: 8px; margin: 4px 8px; \
           transition: background-color 130ms ease, border-color 130ms ease; } \
         .watch-bar { padding: 8px 12px; border-radius: 10px; \
           border-width: 1px; border-style: solid; } \
         headerbar { min-height: 40px; padding-left: 12px; } \
         .immersive-exit { padding: 8px 16px; border-radius: 999px; font-size: 13px; \
           border-width: 1px; border-style: solid; \
           transition: background-color 130ms ease, border-color 130ms ease; }",
    );
    if let Some(display) = gtk4::gdk::Display::default() {
        style_context_add_provider_for_display(
            &display,
            &css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
