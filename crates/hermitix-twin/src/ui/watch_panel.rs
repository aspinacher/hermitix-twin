//! watch_panel（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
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

    let title_row = app.watch_title_row.clone();
    app.watch_title.set_css_classes(&["big-status"]);
    app.watch_title.set_text(&tr!("status.watching"));
    title_row.append(&app.watch_title);
    app.watch_stats.set_hexpand(true);
    app.watch_stats.set_xalign(1.0);
    app.watch_stats.set_css_classes(&["stat-mono"]);
    app.watch_stats
        .set_ellipsize(gtk4::pango::EllipsizeMode::End);
    title_row.append(&app.watch_stats);
    page.append(&title_row);

    // 深色画布 + 画面；Overlay 顶层挂沉浸态浮动退出条（F11/ESC 之外给鼠标用户出路）。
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
    // 未知）时浮在画面之上——原因 + 可自助的恢复步骤，取代静默纯色画面。
    // 沉浸态同样可见（不随 chrome 收束）：引导信息比画面装饰更重要。
    let card = app.guide_card.clone();
    card.set_css_classes(&["guide-card"]);
    // 被切掉半截）。GTK4 CSS 无 max-width、size-allocate 信号不可连接，
    // 故用 250ms 门控轮询：仅观看页活动时读取 overlay 实际宽度并请求
    // 卡宽（封顶 540 保持宽窗口既观光感、下限 340、永不超出画布），
    // 变更守卫保证宽度稳定后零重量排。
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
    // 凭证登录移除后的替代展示：用户先看到主机本机当前画面。
    app.guide_screen.set_can_shrink(true);
    app.guide_screen.set_halign(Align::Center);
    app.guide_screen.set_visible(false);
    card.append(&app.guide_screen);
    // 「看到主机本机锁屏画面」——由会话助手（SYSTEM）抓安全桌面，经 UiMessage
    // 送到 guide_screen（Picture 控件）展示；引导卡只留原因/步骤/按钮。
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
    // ---- 组合工具条（按键映射 P4，设计 4.1 L2「系统吞键」固定集八项）----
    // Q2 拍板：常规态顶栏常显可折叠；沉浸态随鼠标唤起（复用 immersive_hint
    // 的 motion 唤起 + 淡出计时），不引入新全局悬浮层。
    // 落点 = Overlay 右下角浮层（贴边距排）：静态时与底条信息行同权重可见，
    // 不侵占画面；沉浸/全屏时与沉浸退出条同机制唤起。
    {
        let bar = app.combo_overlay.clone();
        bar.set_css_classes(&["combo-bar"]);
        bar.set_halign(Align::End);
        bar.set_valign(Align::End);
        bar.set_margin_bottom(16);
        bar.set_margin_end(16);
        bar.set_visible(!app.immersive.get().is_immersive());
        let btn = app.combo_buttons.clone();
        btn.set_css_classes(&["combo-buttons"]);
        for item in COMBO_TOOLBAR_ITEMS {
            let b = Button::with_label(item.label);
            b.set_css_classes(&["combo-btn", "flat"]);
            // tooltip 走 tr_text 登记：语言热切换时随 apply_language 重设（低-7 B）。
            // 置灰态（主机能力位预判，apply_combo_host_caps 置 sensitive=false）按
            // 当前 sensitive 还原对应 tooltip——语言切换不把「已置灰」按钮的
            // 拒绝说明退回普通 hint（闭包只捕获控件克隆，不捕获 App，无引用环）。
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
            // 4.8 可访问性：按钮自带 Tab 聚焦与 Enter 发送，焦点顺序 = 数据表序。
            b.set_focus_on_click(true);
            let spec = *item;
            let app_c = app.clone();
            b.connect_clicked(move |_| app_c.send_combo(&spec));
            btn.append(&b);
            // 与 COMBO_TOOLBAR_ITEMS 同序登记：主机能力位变化时按 index 对回
            // 具体按钮置灰/复位（P4 组合工具条预提示）。
            app.combo_btn_widgets.borrow_mut().push(b.clone());
        }
        // 折叠把手：静态态收起工具条（隐藏按钮只留把手，不占画面宽度）。
        let toggle = Button::from_icon_name("document-properties-symbolic");
        toggle.set_css_classes(&["combo-toggle", "flat"]);
        toggle.set_tooltip_text(Some(&tr!("tip.combo_toggle")));
        let app_t = app.clone();
        toggle.connect_clicked(move |_| app_t.toggle_combo_collapsed());
        bar.append(&btn);
        bar.append(&toggle);
        overlay.add_overlay(&bar);
        // Nack toast（设计 4.7）：固定集组合被主机拒绝时 3 秒非模态提示指向
        // 具体按钮 + 原因；独立标签挂在 overlay 上（不与按钮容器耦合）。
        let toast = Label::new(None);
        toast.set_css_classes(&["combo-toast", "error-text"]);
        toast.set_halign(Align::End);
        toast.set_valign(Align::End);
        toast.set_margin_end(16);
        toast.set_margin_bottom(88);
        toast.set_visible(false);
        overlay.add_overlay(&toast);
        *app.combo_toast.borrow_mut() = Some(toast.clone());
        // 发送结果回执行（未连接/已发送）：与工具条同浮层底部左对齐。
        let status = Label::new(None);
        status.set_css_classes(&["combo-status", "muted"]);
        status.set_visible(false);
        *app.combo_status.borrow_mut() = Some(status);
    }
    page.append(&overlay);

    // 底部控制条：加密信息 / 音量 / 音频状态 / 断开（沉浸态隐藏，退出时恢复）。
    let bar = app.watch_controls.clone();
    bar.set_css_classes(&["watch-bar"]);
    let sec = Label::new(None);
    {
        let l = sec.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.encrypted")));
    }
    sec.set_css_classes(&["muted"]);
    bar.append(&sec);
    // M4-E：对方显示模式切换入口（复制/仅第二屏幕/扩展/仅电脑屏幕）。
    // 主机执行后回执驱动下拉与状态行；单屏等不可用场景主机拒绝并说明原因。
    let disp_label = Label::new(None);
    {
        let l = disp_label.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.remote_display")));
    }
    disp_label.set_css_classes(&["muted"]);
    bar.append(&disp_label);
    for m in DisplayMode::ALL {
        // active_id = m.label() 原文（身份：display_mode_by_label 往返 + app_runtime
        // set_active_id 回写）；仅展示文本走词条映射（en 不漏中文，zh 逐字节一致）。
        app.watch_display_combo
            .append(Some(m.label()), &display_mode_hint(m));
    }
    app.watch_display_combo
        .set_tooltip_text(Some(&tr!("tip.display_mode")));
    app.watch_display_combo.set_sensitive(false);
    bar.append(&app.watch_display_combo);
    app.watch_display_status.set_css_classes(&["muted"]);
    app.watch_display_status.set_wrap(true);
    app.watch_display_status.set_max_width_chars(30);
    bar.append(&app.watch_display_status);
    // R6 P2（v0.11）复制模式提示行（主机 FrameMeta.mirror 驱动；非复制
    // 模式恒空，不占视觉）。
    app.mirror_hint.set_css_classes(&["muted"]);
    app.mirror_hint.set_wrap(false);
    bar.append(&app.mirror_hint);
    let vol_label = Label::new(None);
    {
        let l = vol_label.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.volume")));
    }
    bar.append(&vol_label);
    bar.append(&app.volume_scale);
    app.watch_audio_info.set_css_classes(&["muted"]);
    bar.append(&app.watch_audio_info);
    // R3 一键重启（可配置选项，默认关）：观看页入口按钮仅当 config 打开时
    // 出现——破坏性动作双重确认（对话框二次确认），发出后主机先回执后执行。
    app.reboot_btn.set_label(&tr!("btn.reboot_host"));
    app.reboot_btn.set_css_classes(&["destructive-action"]);
    app.reboot_btn
        .set_visible(app.config.borrow().allow_reboot_host);
    bar.append(&app.reboot_btn);
    let disconnect = Button::new();
    app.tr_text({
        let b = disconnect.clone();
        move || b.set_label(&tr!("btn.disconnect"))
    });
    disconnect.set_css_classes(&["destructive-action"]);
    bar.append(&disconnect);
    page.append(&bar);

    {
        let app = app.clone();
        disconnect.connect_clicked(move |_| app.stop_session());
    }
    // R3 一键重启：破坏性动作二次确认（对话框），确认后发指令。
    // 主机先回执后执行；断开重连由既有 1s→8s 退避自动承接。
    {
        let app_btn = app.clone();
        app.reboot_btn
            .connect_clicked(move |_| app_btn.confirm_reboot_host());
    }
    {
        let app = app.clone();
        exit_btn.connect_clicked(move |_| app.set_immersive(ImmersiveMode::Windowed));
    }
    // M4-B 引导卡片按钮：「知道了」仅收起；「返回主机列表」断开回连接页。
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
            // 词条在主线程查表：LANG 是 UI 主线程 thread_local，运行期线程回落 zh-CN；
            // 子线程只做 {e} 替换，zh 渲染结果与原字面量逐字节一致。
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
/// 直接落盘会把配置写爆；停顿超过一个拖动间隔才写一次。
/// 去抖未到期就退出时为防丢高度，退出路径会直接调用 `write_log_panel_height`。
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

///
/// `alpha(currentColor, …)` 阶梯推导——单一色相、无品牌色、无语义色，
/// - 版式规则（字体阶梯、字号、字距、padding、圆角、min-width、过渡）
///   保留在本函数，随窗口生命周期一次挂载、不再变动；
/// - 全部色值（表面/描边/品牌/语义）移交 `crate::theme`：运行时按
///   （主题选择 × 系统亮暗）物化为色板 CSS，切换主题即换 provider；
///   两套 provider 同优先级（APPLICATION），主题规则后加载者胜。
///
/// 1. **对比度达标**：辅助文字不靠低透明度压层次——muted/steps-hint/
///    guide-steps/page-subtitle 统一 13px + 0.88；状态行 13px + 0.92；
///    legacy-row 弱化但仍读（label 0.75）；等宽地址 0.95。
/// 2. **字体阶梯**（display→micro）：48/32(PIN) → 20(页标题) → 17(角色标题) →
///    15(次级标题) → 14(正文) → 13(辅助·状态·数值·沉浸退出条) → 12(仅品牌
///    版本号)；标题字重 600–700 + 0.2px 字距；等宽仅用于 PIN/地址/数值。
///    **CJK 可读性下限**：含中文文字不低于 13px；window 级字体栈固定
///    Segoe UI → 雅黑回退，消除 Pango 逐字形回退导致的字体不一致。
/// 3. **节奏统一**（GTK4 CSS 不支持 line-height，「行距」以块间距实现）：
///    卡片 padding 16px 20px、圆角 12px；列表行 9px/8px；过渡全局 130ms ease；
///    状态胶囊圆角 999px。描边只声明宽度与线型，颜色由 theme provider 给。
pub(crate) fn load_css() {
    let css = CssProvider::new();
    css.load_from_data(
        "
         window { font-family: 'Segoe UI','Microsoft YaHei UI','Microsoft YaHei','Noto Sans CJK SC',sans-serif; } \
         .page-title { font-size: 20px; font-weight: 700; letter-spacing: 0.2px; } \
         .page-subtitle { font-size: 13px; opacity: 0.88; } \
         .section-card { border-width: 1px; border-style: solid; border-radius: 12px; \
           padding: 16px 20px; } \
         .section-title { font-size: 15px; font-weight: 600; letter-spacing: 0.2px; } \
         .guide-card { padding: 20px 24px; border-radius: 12px; \
           border-width: 1px; border-style: solid; } \
         .video-canvas { border-radius: 12px; } \
         .role-title { font-size: 17px; font-weight: 700; letter-spacing: 0.2px; } \
         .guide-title { font-size: 15px; font-weight: 600; letter-spacing: 0.2px; } \
         .big-status { font-size: 15px; font-weight: 600; } \
         .pin-code { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 32px; \
           font-weight: 700; letter-spacing: 12px; } \
         .pin-code-lg { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 48px; \
           font-weight: 700; letter-spacing: 16px; margin: 8px 0; } \
         .pin-address { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 13px; \
           opacity: 0.95; } \
         .stat-mono { font-family: 'Cascadia Mono','Consolas',monospace; font-size: 13px; } \
         .muted { opacity: 0.88; font-size: 13px; } \
         .steps-hint { opacity: 0.88; font-size: 13px; } \
         .guide-steps { opacity: 0.88; font-size: 13px; } \
         .online-text { font-size: 13px; font-weight: 600; opacity: 1.0; } \
         .legacy-row label { opacity: 0.75; } \
         .top-status { font-size: 13px; opacity: 0.92; margin-left: 12px; } \
         .bar-status { font-size: 13px; opacity: 0.92; } \
         .log-view { font-size: 14px; } \
         .app-title { font-size: 15px; font-weight: 700; letter-spacing: 0.2px; } \
         .app-title-version { font-size: 12px; opacity: 0.72; } \
         list.nav-sidebar { border-right-width: 1px; border-right-style: solid; \
           padding: 4px 0 12px; min-width: 188px; } \
         list.nav-sidebar > row { border-radius: 9px; margin: 4px 8px; \
           border-left-width: 4px; border-left-style: solid; \
           transition: background-color 130ms ease, border-color 130ms ease; } \
         list.nav-sidebar > row:selected label { font-weight: 600; } \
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
