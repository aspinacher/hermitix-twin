//! host_panel（界面重构 R203：原 ra_panel「远程协助本机」区拆出为独立页）。
//!
//! 本页只做一件事：把本机屏幕分享给对方（共享开关 + 识别码 + 配对码 +
//! 接管请求 + 推流统计）。连接别人在 connect_panel.rs，互信设备管理在
//! devices_panel.rs。驱动状态胶囊的填充也归本页（状态栏常驻，页面只供函数）。

use super::*;

/// 驱动已就绪行：一个绿色状态胶囊（✓ + 名称 + 已就绪），右侧放「重装/卸载」轻按钮。
///
/// 用户要求：已安装就不该提示安装，首屏只放一个状态胶囊显示「已就绪」；
/// 重装/卸载入口放在设置页，不占首屏。
#[cfg(windows)]
fn driver_ready_row(app: &AppRef, name_key: &'static str) -> gtk4::Widget {
    // 状态栏用：紧凑胶囊，不要外层容器（用户：屏幕空间别浪费）。
    let chip = Box::new(Orientation::Horizontal, 5);
    chip.set_css_classes(&["bar-driver-chip"]);
    // tooltip 走 tr_text 登记：语言热切换时随 apply_language 重设（缺陷低-7）。
    {
        let c = chip.clone();
        app.tr_text(move || c.set_tooltip_text(Some(&tr!(name_key))));
    }
    let dot = Label::new(Some("●"));
    dot.set_css_classes(&["bar-driver-dot"]);
    chip.append(&dot);
    let label = Label::new(None);
    {
        let l = label.clone();
        // 可见文案 = 主语（虚拟鼠标/显示器驱动）+ 中点 + 就绪态——用户反馈
        // （2026-12-17）：两枚绿胶囊同字「已就绪」无法区分；主语前缀即区分。
        app.tr_text(move || l.set_text(&format!("{} · {}", tr!(name_key), tr!("driver.ready"))));
    }
    label.set_css_classes(&["bar-driver-label"]);
    chip.append(&label);
    chip.into()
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

/// 填充状态栏驱动状态：真缺才给安装横幅，已就绪只给一个状态胶囊。
///
/// 判定口径（用户要求：已安装就不该提示安装）：
/// - 缺 = 驱动包未注册，或注册了但控制接口没跑（需要 install 激活）；
/// - 帧通道离线**不算缺**——它要等开共享后才建立，是正常态。
#[cfg(windows)]
pub(crate) fn fill_driver_status(app: &AppRef) {
    // 清空重填（装卸动作后要能反映新状态）。
    while let Some(child) = app.driver_status_bar.first_child() {
        app.driver_status_bar.remove(&child);
    }
    let check = crate::vdd_control::StartupCheck::probe();
    if check.needs_mouse_prompt() {
        app.driver_status_bar.append(&driver_prompt_banner(
            app,
            &tr!("status.driver_mouse_missing_title"),
            &tr!("status.driver_mouse_missing_body"),
            &tr!("btn.install"),
            "vmouse:install",
        ));
    } else {
        app.driver_status_bar
            .append(&driver_ready_row(app, "pane.mouse"));
    }
    if check.needs_install_prompt() {
        app.driver_status_bar.append(&driver_prompt_banner(
            app,
            &check.prompt_title(),
            &check.prompt_body(),
            // cta_label/prompt_* 已词条化返回 String（低-7 F）：横幅按 &str 消费。
            &check.cta_label(),
            "install_display",
        ));
    } else {
        app.driver_status_bar
            .append(&driver_ready_row(app, "pane.display"));
    }
}

/// 装卸/重装后刷新状态栏驱动状态（供设置页动作完成时调用）。
#[cfg(windows)]
pub(crate) fn refresh_driver_banner(app: &AppRef) {
    fill_driver_status(app);
}

#[cfg(not(windows))]
pub(crate) fn refresh_driver_banner(_app: &AppRef) {}

/// 分享本机页：共享开关 + 识别码/配对码卡 + 接管请求 + 推流统计。
pub(crate) fn build_host_page(app: &AppRef) -> gtk4::Widget {
    let page = Box::new(Orientation::Vertical, 16);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(20);
    page.append(&page_header(app, "host.title", "host.subtitle"));

    let (card, my_head, my_box) = section_card(app, "sec.my");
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
    // tooltip 走 tr_text 登记：原先仅构建期设值一次，语言切换后不重设（缺陷低-7）。
    {
        let sw = app.ra_host_switch.clone();
        app.tr_text(move || sw.set_tooltip_text(Some(&tr!("tip.host_switch"))));
    }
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
    // B1 阶段2b PIN 可选化：「审批模式」复选框 + 空码提示行。勾选 = 空配对码
    // （审批列表模式：新设备需在本机批准）；取消 = 恢复随机配对码（PIN 流程原样）。
    // 两态显隐由 approval_panel::sync_pin_card_mode 驱动（启动/切换/Pin 消息三处调用）。
    let (mode_chk, mode_hint) = approval_panel::build_approval_mode_row(app);
    code_box.append(&mode_chk);
    code_box.append(&mode_hint);
    // P10：PIN 锁定警示行（配对码卡内；默认隐藏，既有 1s tick 按锁定数显隐）。
    // 「立即解锁」= 本地操作者显式动作（进程内直调 Runtime::unlock_pin_locks，
    // 清全部锁定+计数、对端立即可再试）；远程对端无路径触发，客户端侧（壳）
    // 倒计时 UX 不受影响。
    let lock_row = Box::new(Orientation::Horizontal, 8);
    lock_row.set_halign(Align::Center);
    lock_row.set_visible(false);
    let lock_label = Label::new(None);
    lock_label.set_css_classes(&["error-text"]);
    lock_label.set_wrap(true);
    lock_label.set_justify(gtk4::Justification::Center);
    let lock_btn = Button::with_label(&tr!("host.pin_unlock_btn"));
    {
        let b = lock_btn.clone();
        app.tr_text(move || b.set_label(&tr!("host.pin_unlock_btn")));
    }
    lock_btn.set_css_classes(&["flat", "btn-danger-quiet"]);
    lock_row.append(&lock_label);
    lock_row.append(&lock_btn);
    // 登记进 App 槽位（host_pair_note 同款模式）：app_build 既有 1s tick 调
    // refresh_pin_lock_banner 按当前锁定数同步显隐与 {n} 文案（不新造定时器）。
    *app.pin_lock_row.borrow_mut() = Some(lock_row.clone());
    code_box.append(&lock_row);
    // 轮换周期取构建期快照供 tr_text 闭包使用（闭包内现读 config 需捕获 App，
    // 会与登记表构成引用环——tr_text 约定闭包不捕获 App）。周期变更的响应化
    // （低-7 H）：设置页 pin_combo 回调与 1s ticker 经 host_pair_note 槽位按
    // 当前周期刷新本行（见 settings_general.rs / app_build.rs）；语言切换仍由
    // 本闭包重设模板，ticker 随后按现值纠正快照残差。
    let pin_secs = app
        .config
        .try_borrow()
        .map(|c| c.pin_refresh_secs)
        .unwrap_or_else(|_| hermitix_core::PIN_REFRESH_DEFAULT_SECS);
    // 一句话说明：对方在哪填码 + 轮换周期（与下方 pin_rotation_hint 同源，不重复叙述）。
    let note = Label::new(None);
    app.tr_text({
        let n = note.clone();
        move || {
            n.set_text(&trf!(
                "host.pair_note",
                &[("desc", &pin_rotation_desc(pin_secs))]
            ))
        }
    });
    // 说明行登记进 App 槽位（与 host_pointer_hint 同款模式）：改档/ticker
    // 按当前周期重设 {desc} 段，不再停留构建期快照。
    *app.host_pair_note.borrow_mut() = Some(note.clone());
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
    // quiet 档：破坏性语义用红字细边表达，与刷新/复制同为 flat 一档，
    // 不再用大红实心块抢视觉（用户反馈配色/观感问题）。
    app.ra_host_stop
        .set_css_classes(&["flat", "btn-danger-quiet"]);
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
    code_box.append(&app.takeover_box);
    // 主机推流统计：连接后显示 ↑fps/码率。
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
    page.append(&card);
    // B1 阶段2b：审批列表卡（pending_count==0 隐藏；既有 1s tick refresh_approvals 显隐）。
    page.append(&approval_panel::build_approval_card(app));

    // ---- 接线（每个闭包各自克隆 owned App：'static 要求 + Rc 非 Copy）----
    // 停止共享。
    {
        let app = app.clone();
        let btn = app.ra_host_stop.clone();
        btn.connect_clicked(move |_| app.stop_session());
    }
    // 刷新配对码。
    {
        let app = app.clone();
        let btn = app.ra_host_refresh_pin.clone();
        btn.connect_clicked(move |_| app.refresh_host_pin());
    }
    // P10：一键解锁（本地操作者显式动作；远程对端无路径触发）。
    {
        let app_u = app.clone();
        let btn = lock_btn.clone();
        btn.connect_clicked(move |_| app_u.unlock_pin_locks());
    }
    // 复制配对码 / 复制地址：复制后按钮文案短暂反馈「已复制」（4s 还原，世代号防连点）。
    {
        let pin_label = app.ra_host_pin.clone();
        let btn = app.ra_host_copy_pin.clone();
        let app_ser = app.clone();
        btn.connect_clicked(move |b| {
            let text = pin_label.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            copy_to_clipboard(&text);
            b.set_label(&tr!("btn.copied"));
            let btn_reset = b.clone();
            let serial = app_ser.feedback_serial.get().wrapping_add(1);
            app_ser.feedback_serial.set(serial);
            let app_ser2 = app_ser.clone();
            glib::timeout_add_local(Duration::from_secs(4), move || {
                if app_ser2.feedback_serial.get() != serial {
                    return glib::ControlFlow::Break;
                }
                btn_reset.set_label(&tr!("btn.copy_pin"));
                glib::ControlFlow::Break
            });
        });
    }
    {
        let ident_label = app.ra_host_ident.clone();
        let btn = app.ra_host_copy_ip.clone();
        let app_ser = app.clone();
        btn.connect_clicked(move |b| {
            let text = ident_label.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            copy_to_clipboard(&text);
            b.set_label(&tr!("btn.copied"));
            let btn_reset = b.clone();
            let serial = app_ser.feedback_serial.get().wrapping_add(1);
            app_ser.feedback_serial.set(serial);
            let app_ser2 = app_ser.clone();
            glib::timeout_add_local(Duration::from_secs(4), move || {
                if app_ser2.feedback_serial.get() != serial {
                    return glib::ControlFlow::Break;
                }
                btn_reset.set_label(&tr!("btn.copy_addr"));
                glib::ControlFlow::Break
            });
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
    // 调试专用视觉 QA 钩子（B1 阶段2b 截图，与 HT_UI_SHOT 同族；仅调试构建存在）：
    // HT_SHOT_APPROVAL=1 → 延后 1s 预勾「审批模式」并打开共享开关——审批卡形态
    // （空码提示行 + 复选框 + 待批准行）由 approval_probe 示例客户端喂数据物化。
    #[cfg(debug_assertions)]
    if std::env::var_os("HT_SHOT_APPROVAL").is_some() {
        // 构建期同步预勾（早于 app_build 启动期 idle 开共享开关）：start_host
        // 读取本勾选态决定空码；开关本体由既有启动钩子打开，此处不碰。
        mode_chk.set_active(true);
    }

    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.into()
}

/// 按运行模式显隐图标轨行（P10）。
/// 仅客户端模式藏「分享」，仅服务端模式藏「观看」（首页磁贴）；当前页被藏时
/// 跳到第一个可见页；隐藏分享时顺带关开关（避免「隐藏但仍开着共享」）。
pub(crate) fn apply_role_visibility(app: &AppRef) {
    let role = app.config.borrow().role;
    let show_watch = role.can_client();
    let show_host = role.can_host();
    set_nav_row_visible(app, "nav:rail.watch", show_watch);
    set_nav_row_visible(app, "nav:rail.share", show_host);
    let cur = app.page.get();
    if (cur == PAGE_HOME && !show_watch) || (cur == PAGE_HOST && !show_host) {
        let target = if show_watch {
            PAGE_HOME
        } else if show_host {
            PAGE_HOST
        } else {
            PAGE_SET
        };
        app.switch_nav_page(target);
    }
    if !show_host && app.ra_host_switch.is_active() {
        app.ra_host_switch.set_active(false);
    }
}

/// P10：PIN 锁定警示行同步——挂 app_build 既有 1s tick（不新造定时器）。
/// locked>0：显示警示行（含对端数）；=0：隐藏。Runtime 未启动（None）按 0。
///
/// 安全语义：本函数只读状态；解锁唯一入口是 App::unlock_pin_locks（本地
/// 操作者显式动作），远程对端无路径触发。
/// B1 阶段2b：同车驱动审批列表卡刷新（审批卡有自身显隐逻辑，不依赖本函数
/// 的 locked 早退——故置于函数最前）。
pub(crate) fn refresh_pin_lock_banner(app: &AppRef) {
    approval_panel::refresh_approvals(app);
    let locked = app
        .runtime
        .borrow()
        .as_ref()
        .map(|rt| rt.pin_lock_status())
        .unwrap_or(0);
    // 先绑定 Ref 再取引用：let-else 里直接 borrow() 的临时值会在语句尾释放。
    let row_borrow = app.pin_lock_row.borrow();
    let Some(row) = row_borrow.as_ref() else {
        return; // 页面未构建：静默。
    };
    row.set_visible(locked > 0);
    if locked == 0 {
        return;
    }
    // 行首子控件固定为警示 Label（build_host_page 构造顺序）；文案未变不重设。
    if let Some(l) = row.first_child().and_then(|w| w.downcast::<Label>().ok()) {
        let text = trf!("host.pin_locked_warn", &[("n", &locked.to_string())]);
        if l.text() != text {
            l.set_text(&text);
        }
    }
}
