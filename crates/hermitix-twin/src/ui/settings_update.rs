//! 设置页分节：更新分区（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_update(
    app: &AppRef,
    form: gtk4::Box,
    scroll: gtk4::ScrolledWindow,
    collectors: &mut Vec<SettingCollector>,
) {
    // ---- 更新分区（自动更新）：置顶排放 ----
    // 用户常找不到更新入口（此前埋在设置最底部，默认 760px 窗口一屏放不下）。
    // 置顶后打开设置即可见「立即检查更新」与全部更新配置项。
    // v0.4.4：分区标题并入 section_card 头部，行内容进卡内 content。
    let cfg = app.config.borrow();
    let (update_card, _update_head, update_box) = section_card(app, "sec.update");
    let current_label = Label::new(Some(&format!("v{}", env!("CARGO_PKG_VERSION"))));
    setting_row(&update_box, "当前版本", &current_label);
    let latest_label = Label::new(None);
    {
        let l = latest_label.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.not_checked")));
    }
    setting_row(&update_box, "最新版本", &latest_label);
    let last_check_label = Label::new(Some(&describe_last_check(
        app.last_check.load(Ordering::SeqCst),
    )));
    setting_row(&update_box, "上次检查", &last_check_label);
    let interval_combo = ComboBoxText::new();
    // v0.5.0：分钟粒度（用户规格「检查间隔可配置且最短为每分钟一次」）。
    // id 即分钟数：0 = 仅手动；1 分钟为下限档；默认 360（6 小时）。
    for (id, label) in [
        ("0", tr!("opt.update.interval.0").as_str()),
        ("1", tr!("opt.update.interval.1").as_str()),
        ("5", tr!("opt.update.interval.5").as_str()),
        ("15", tr!("opt.update.interval.15").as_str()),
        ("30", tr!("opt.update.interval.30").as_str()),
        ("60", tr!("opt.update.interval.60").as_str()),
        ("360", tr!("opt.update.interval.360").as_str()),
        ("720", tr!("opt.update.interval.720").as_str()),
        ("1440", tr!("opt.update.interval.1440").as_str()),
        ("10080", tr!("opt.update.interval.10080").as_str()),
    ] {
        interval_combo.append(Some(id), label);
    }
    {
        interval_combo.set_active_id(Some(&cfg.update_interval_min.to_string()));
        if interval_combo.active().is_none() {
            interval_combo.set_active_id(Some("360"));
        }
    }
    setting_row(&update_box, "检查周期", &interval_combo);
    block_scroll_warp(&interval_combo, &scroll);
    let auto_dl_check = CheckButton::new();
    {
        let c = auto_dl_check.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.auto_dl"))));
    }
    auto_dl_check.set_active(app.config.borrow().auto_download);
    update_box.append(&auto_dl_check);
    // v0.5.0 auto_apply：下载校验通过即自动安装并重启，无需人工点「应用并重启」。
    // 会话（共享/观看）进行中则推迟到结束后，不打断正在进行的连接。
    let auto_apply_check = CheckButton::new();
    {
        let c = auto_apply_check.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.auto_apply"))));
    }
    auto_apply_check.set_active(app.config.borrow().auto_apply);
    update_box.append(&auto_apply_check);
    let update_btn_row = Box::new(Orientation::Horizontal, 8);
    let check_btn = Button::new();
    app.tr_text({
        let b = check_btn.clone();
        move || b.set_label(&tr!("btn.check_now"))
    });
    let download_btn = Button::new();
    app.tr_text({
        let b = download_btn.clone();
        move || b.set_label(&tr!("btn.download"))
    });
    download_btn.set_visible(false);
    let apply_btn = Button::new();
    app.tr_text({
        let b = apply_btn.clone();
        move || b.set_label(&tr!("btn.apply_restart"))
    });
    apply_btn.set_visible(false);
    apply_btn.set_css_classes(&["suggested-action"]);
    // 「打开发布页」：制品 404（Release 未创建/附件未上传）时的手动下载出口。
    let page_btn = Button::new();
    app.tr_text({
        let b = page_btn.clone();
        move || b.set_label(&tr!("btn.release_page"))
    });
    page_btn.set_css_classes(&["flat"]);
    page_btn.set_tooltip_text(Some(updater::RELEASES_PAGE_URL));
    update_btn_row.append(&check_btn);
    update_btn_row.append(&download_btn);
    update_btn_row.append(&apply_btn);
    update_btn_row.append(&page_btn);
    update_box.append(&update_btn_row);
    let status_label = app.update_status.clone();
    status_label.set_wrap(true);
    status_label.set_xalign(0.0);
    status_label.set_max_width_chars(48);
    // 404/503 等长文案可选中复制（报障时用户需要把 URL 或原因贴给我们）。
    status_label.set_selectable(true);
    if status_label.text().is_empty() {
        status_label.set_text(&tr!("update.not_checked"));
    }
    update_box.append(&status_label);
    {
        // 发布页：交系统默认浏览器（gio AppInfo，无额外依赖）。
        page_btn.connect_clicked(move |_| open_url(updater::RELEASES_PAGE_URL));
    }
    // 弹窗存活期轮询：检查/下载在后台线程跑（状态经 UiMessage 直达 status_label），
    // 这里只把「最新版本」行与下载按钮联动到 App 缓存；控件销毁即停。
    {
        let app_poll = app.clone();
        let weak_latest = latest_label.downgrade();
        let weak_last = last_check_label.downgrade();
        let weak_btn = download_btn.downgrade();
        let weak_apply = apply_btn.downgrade();
        glib::timeout_add_local(Duration::from_millis(1000), move || {
            let (Some(latest), Some(last), Some(btn), Some(apply)) = (
                weak_latest.upgrade(),
                weak_last.upgrade(),
                weak_btn.upgrade(),
                weak_apply.upgrade(),
            ) else {
                return glib::ControlFlow::Break;
            };
            let known = app_poll.latest_known.borrow().clone();
            let current = env!("CARGO_PKG_VERSION").to_string();
            let newer = known
                .as_deref()
                .map(|v| updater::version_newer(v, &current))
                .unwrap_or(false);
            match &known {
                Some(v) => latest.set_text(&trf!("update.latest", &[("v", &v.to_string())])),
                None => latest.set_text(&tr!("lbl.not_checked")),
            }
            let busy = app_poll.update_busy.load(Ordering::SeqCst);
            let staged = app_poll.staged_dir.borrow().is_some();
            btn.set_visible(newer);
            btn.set_sensitive(newer && !busy);
            apply.set_visible(staged);
            apply.set_sensitive(!busy);
            last.set_text(&describe_last_check(
                app_poll.last_check.load(Ordering::SeqCst),
            ));
            glib::ControlFlow::Continue
        });
    }
    {
        let app_btn = app.clone();
        check_btn.connect_clicked(move |b| {
            b.set_sensitive(false);
            let app_btn2 = app_btn.clone();
            let b2 = b.clone();
            // 300ms 后恢复按钮（检查本身是异步线程， busy 未起效前给视觉反馈即可）。
            // R-164 ✓：世代号防连点 ✗
            let serial = app_btn.feedback_serial.get().wrapping_add(1);
            app_btn.feedback_serial.set(serial);
            let app_ser = app_btn.clone();
            glib::timeout_add_local(Duration::from_millis(300), move || {
                if app_ser.feedback_serial.get() != serial {
                    return glib::ControlFlow::Break;
                }
                b2.set_sensitive(true);
                glib::ControlFlow::Break
            });
            app_btn2.update_status.set_text(&tr!("update.checking"));
            app_btn2.check_update_now();
        });
        let download_btn2 = download_btn.clone();
        let app_dl = app.clone();
        download_btn2.connect_clicked(move |_| {
            app_dl.update_status.set_text(&tr!("update.downloading"));
            app_dl.download_update_now();
        });
        let apply_btn2 = apply_btn.clone();
        let app_dl = app.clone();
        apply_btn2.connect_clicked(move |_| {
            app_dl
                .update_status
                .set_text(&tr!("status.update_applying"));
            app_dl.apply_update_now();
        });
    }

    form.append(&update_card);

    // R-22：本节采集闭包（控件 → 配置值）。保存节统一执行，节之间不再共享控件。
    collectors.push(std::boxed::Box::new({
        let interval_combo = interval_combo.clone();
        let auto_dl_check = auto_dl_check.clone();
        let auto_apply_check = auto_apply_check.clone();
        move |cfg: &mut Config| {
            let update_interval_min = interval_combo
                .active_id()
                .and_then(|id| id.parse::<u32>().ok())
                .unwrap_or(360);
            cfg.auto_download = auto_dl_check.is_active();
            cfg.auto_apply = auto_apply_check.is_active();
            cfg.update_interval_min = hermitix_core::clamp_update_interval_min(update_interval_min);
            Ok(())
        }
    }));
}
