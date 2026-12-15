//! 设置页分节：驱动管理（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//!

use super::*;
use gtk4::prelude::*;

/// 一句**状态码化**结论（人给 UI 直接显示；不掺流程细节）。
///
pub(crate) fn verdict_line(v: crate::vdd_control::InstallVerdict) -> (String, &'static str) {
    match v {
        crate::vdd_control::InstallVerdict::Succeeded => (tr!("driver.succeeded"), "ok"),
        crate::vdd_control::InstallVerdict::PartlyDone(missing) => (
            trf!("driver.partial", &[("missing", &missing.to_string())]),
            "warn",
        ),
        crate::vdd_control::InstallVerdict::Failed => (tr!("driver.failed"), "bad"),
    }
}

/// 三态标记。「部分完成」判据 = partial 词条首词（结果串属 vd.* 家族，第 5 项键化）：
/// 按当前语言查表匹配前缀，zh/en 各自命中；zh 三值与原字面量逐字节一致。
pub(crate) fn result_mark(text: &str, ok: bool) -> String {
    if text.starts_with(&tr!("driver.mark_partial")) {
        tr!("driver.mark_partial")
    } else if ok {
        tr!("driver.mark_done")
    } else {
        tr!("driver.mark_fail")
    }
}

fn display_status() -> String {
    if cfg!(windows) {
        crate::vdd_control::probe_driver_summary()
    } else {
        tr!("driver.windows_only")
    }
}

///
/// 操作在**子线程**跑（装驱动数秒、含等拓扑切换），结果经 async_channel 回主线程；
/// 提权包装由 `run_driver_op_elevated` / `run_elevated_op` 负责（未提权自动弹 UAC）。
fn driver_card_body(
    app: &AppRef,
    note_key: &'static str,
    ops: &[(&'static str, &'static str)],
    probe: fn() -> String,
    heal: fn() -> String,
) -> gtk4::Box {
    let body = Box::new(Orientation::Vertical, 8);

    let status = Label::new(None);
    status.set_xalign(0.0);
    status.set_wrap(true);
    status.set_hexpand(true);
    status.set_css_classes(&["muted"]);
    status.set_text(&tr!("driver.auto_healing"));
    {
        let (itx, irx) = async_channel::unbounded::<String>();
        let heal_for_init = heal;
        let probe_for_init = probe;
        std::thread::spawn(move || {
            let _healed = heal_for_init();
            let _ = itx.send_blocking(probe_for_init());
        });
        let status_for_init = status.clone();
        glib::spawn_future_local(async move {
            if let Ok(text) = irx.recv().await {
                if !text.is_empty() {
                    status_for_init.set_text(&text);
                }
            }
        });
    }
    {
        let s = status.clone();
        app.tr_text(move || s.set_tooltip_text(Some(&tr!(note_key))));
    }
    body.append(&status);

    let buttons = Box::new(Orientation::Horizontal, 6);
    buttons.set_valign(Align::Center);
    for &(label_key, op) in ops {
        // ops 首参是词条键（i18n 收口）：按钮文案构建期按当前语言解析一次
        //（P1 口径：静态文案随构建期语言；热切换登记见 tr_text）。
        let label = tr!(label_key);
        let btn = Button::with_label(&label);
        buttons.append(&btn);
        let result_ref = Label::new(None);
        let status_ref = status.clone();
        let kind: &str = op;
        // Rc 所有权进闭包；引用被 move 进 connect_clicked 会 escape ✗
        let app_outer = app.clone();
        let label_run = label.clone();
        btn.connect_clicked(move |btn| {
            if !btn.is_sensitive() {
                return;
            }
            btn.set_sensitive(false);
            result_ref.set_text(&trf!("driver.running", &[("label", &label_run)]));
            let (tx, rx) = async_channel::unbounded::<(String, bool, String)>();
            std::thread::spawn(move || {
                let outcome = if let Some(sub) = kind.strip_prefix("vmouse:") {
                    crate::vmouse_bridge::run_elevated_op(sub)
                } else {
                    crate::vdd_control::run_driver_op_elevated(kind)
                };
                let pane_status = probe();
                let _ = tx.send_blocking((outcome.0, outcome.1, pane_status));
            });
            let result_in = result_ref.clone();
            let btn_ref = btn.clone();
            let status_in = status_ref.clone();
            let app_for_driver = app_outer.clone();
            let label_res = label_run.clone();
            glib::spawn_future_local(async move {
                if let Ok((text, ok, pane_status)) = rx.recv().await {
                    let mark = result_mark(&text, ok);
                    result_in.set_text(&trf!(
                        "driver.result",
                        &[
                            ("label", label_res.as_str()),
                            ("mark", &mark),
                            ("text", &text.to_string())
                        ]
                    ));
                    if !pane_status.is_empty() {
                        status_in.set_text(&pane_status);
                    }
                }
                btn_ref.set_sensitive(true);
                glib::idle_add_local_once(move || {
                    crate::ui::host_panel::refresh_driver_banner(&app_for_driver);
                });
            });
        });
    }
    let recheck = Button::with_label(&tr!("driver.recheck"));
    buttons.append(&recheck);
    {
        let heal_for_recheck = heal;
        let status_for_recheck = status.clone();
        let app_outer = app.clone();
        recheck.connect_clicked(move |btn| {
            if !btn.is_sensitive() {
                return;
            }
            btn.set_sensitive(false);
            let (tx, rx) = async_channel::unbounded::<String>();
            std::thread::spawn(move || {
                let _ = tx.send_blocking(heal_for_recheck());
            });
            let btn_ref = btn.clone();
            let status_in = status_for_recheck.clone();
            let app_for_driver = app_outer.clone();
            glib::spawn_future_local(async move {
                if let Ok(text) = rx.recv().await {
                    if !text.is_empty() {
                        status_in.set_text(&text);
                    }
                }
                btn_ref.set_sensitive(true);
                glib::idle_add_local_once(move || {
                    crate::ui::host_panel::refresh_driver_banner(&app_for_driver);
                });
            });
        });
    }
    body.append(&buttons);

    let result = Label::new(None);
    result.set_xalign(0.0);
    result.set_wrap(true);
    result.set_css_classes(&["muted"]);
    body.append(&result);
    body
}

pub(crate) fn sec_driver(app: &AppRef, form: gtk4::Box) {
    //
    //
    let (card_display, _head_display, body_display) = section_card(app, "sec.driver_display");
    body_display.append(&driver_card_body(
        app,
        "pane.display_note",
        &[
            ("btn.install", "install_display"),
            ("driver.op.reinstall", "reinstall_display"),
            ("driver.op.uninstall", "uninstall"),
        ],
        display_status,
        crate::vdd_control::self_heal_display,
    ));
    form.append(&card_display);

    let (card_mouse, _head_mouse, body_mouse) = section_card(app, "sec.driver_mouse");
    body_mouse.append(&driver_card_body(
        app,
        "pane.mouse_note",
        &[
            ("btn.install", "vmouse:install"),
            ("driver.op.uninstall", "vmouse:uninstall"),
        ],
        crate::vmouse_bridge::probe_summary,
        crate::vmouse_bridge::self_heal_mouse,
    ));
    form.append(&card_mouse);
}
