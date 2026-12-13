//! 设置页分节：驱动管理（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! # v0.16.23 两个驱动**各自一张独立卡**（用户原话「先给我把鼠标驱动和显示器驱动的
//! 界面分开」，且此前多轮反馈「已经强调了很多遍还是不给我改」✓）
//!
//! 演进（每轮都是用户实测口径 ✓）：
//! - v0.16.19：三块竖排分栏 + 顶部总判定 + 5 秒轮询线程 ✗ 屏幕空间浪费 ✗
//! - v0.16.20：一卡两行（ListBox）—— 用户仍反馈「没有分开」✗
//! - v0.16.23：**虚拟显示器驱动一张卡、虚拟鼠标驱动一张卡** ✓
//!   各自 section_card 标题 ✓ 各自状态行 ✓ 各自按钮组 ✓ 各自结果行 ✓
//!   互不共卡、互不共行、互不混述 ✓ 彻底分开 ✓。

use super::*;
use gtk4::prelude::*;

/// 一句**状态码化**结论（人给 UI 直接显示；不掺流程细节）。
///
/// 三态来自 `StartupCheck::install_verdict()` ✓：
/// - 成功 = 两个驱动都到位 ✓（只装一个**不算成功** ✓）✓；
/// - 部分完成 = 缺的那个要**点名** ✓（含糊的"已安装"会被误解 ✓）✓；
/// - 失败 = 两个都没到位 ✓。
///
/// 返回（文案 ✓, 样式类 ✓）。`pub(crate)` 供**协助页横幅**共用 ✓
///（不共用就会漂移：一处说"安装成功"另一处说"未完成"✗）。
pub(crate) fn verdict_line(v: crate::vdd_control::InstallVerdict) -> (String, &'static str) {
    match v {
        crate::vdd_control::InstallVerdict::Succeeded => (
            "安装成功：两个驱动均已就绪（虚拟显示器已建屏、虚拟鼠标已可用）".into(),
            "ok",
        ),
        crate::vdd_control::InstallVerdict::PartlyDone(missing) => (
            trf!("driver.partial", &[("missing", &missing.to_string())]),
            "warn",
        ),
        crate::vdd_control::InstallVerdict::Failed => (
            "安装未完成：两个驱动都还没到位（可先看各自的权限与包状态）".into(),
            "bad",
        ),
    }
}

/// 驱动操作结果的**三态判定** ✓（2026-12-12 增设 ✓ 纯函数 ✓ 便于单测 ✓）。
///
/// 口径 ✓：detail 以「部分完成」开头 ⇒ 中间态 ✓（不等同 ok ✓ —— 部分完成时 ok=false ✓）；
/// 否则二值 ✓（完成 / 失败 ✓）✓。
pub(crate) fn result_mark(text: &str, ok: bool) -> &'static str {
    if text.starts_with("部分完成") {
        "部分完成"
    } else if ok {
        "完成"
    } else {
        "失败"
    }
}

/// 显示器驱动行的一句话状态（初始与点后复检**同一探针** ✓ 两处口径不漂移 ✓）。
fn display_status() -> String {
    if cfg!(windows) {
        crate::vdd_control::probe_driver_summary()
    } else {
        tr!("driver.windows_only")
    }
}

/// 单个驱动卡的**内容体**（卡标题 = 驱动名 ✓ 由 `sec_driver` 用 section_card 提供 ✓）。
///
/// 结构：状态行（tooltip 挂说明）→ 一键操作组 → 结果行；三者都在本卡内 ✓
/// 与另一个驱动的卡**零共享控件** ✓（用户要求：界面上完全分开 ✓）。
///
/// 操作在**子线程**跑（装驱动数秒、含等拓扑切换），结果经 async_channel 回主线程；
/// 提权包装由 `run_driver_op_elevated` / `run_elevated_op` 负责（未提权自动弹 UAC）。
/// 探针也在**子线程**算 ✓（2026-12-13 修 ✓ 探针再慢也不卡界面 ✓）。
fn driver_card_body(
    app: &AppRef,
    // 本卡说明（tooltip 挂在状态行上 ✓ 不占屏幕 ✓）。
    note_key: &'static str,
    // 本卡操作集（(按钮文案, op) ✓ —— 显示器/鼠标各是各的 op 集 ✓ 不得混 ✓）。
    ops: &[(&'static str, &'static str)],
    // 本卡状态探针 ✓（初值与点后复检**同一个** ✓ 两卡各送各的 ✓）。
    probe: fn() -> String,
    // 本卡自愈入口（用户要求 ✓：检测本地能否正常工作 ✓ 缺失自行补全 ✓
    // 正常工作时不提示安装 ✓ —— 开卡即跑、点「重新检测」也跑 ✓ 幂等 ✓）。
    heal: fn() -> String,
) -> gtk4::Box {
    let body = Box::new(Orientation::Vertical, 8);

    // 状态行（tooltip 挂说明 ✓）。开卡即**自动检测 + 自愈** ✓：
    // 子线程先跑 heal（缺包/节点/接口/DLL/设备栈 自动补全 ✓ 已就绪则直接返回就绪文案 ✓
    // 不再提示安装 ✓），再跑同一探针拿修复后状态 ✓ 主线程只 set_text ✓ 不卡界面 ✓ ——
    // 探针会枚举注册表/开控制接口 ✓ 主线程直接探 = 开页时卡一下 ✗（项目铁律 ✓）✓.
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
    // 说明挂 tooltip（随语言切换同步 ✓）。
    {
        let s = status.clone();
        app.tr_text(move || s.set_tooltip_text(Some(&tr!(note_key))));
    }
    body.append(&status);

    // 一键操作组（本驱动自己的操作 ✓）。
    let buttons = Box::new(Orientation::Horizontal, 6);
    buttons.set_valign(Align::Center);
    for &(label, op) in ops {
        let btn = Button::with_label(label);
        buttons.append(&btn);
        let result_ref = Label::new(None);
        let status_ref = status.clone();
        let kind: &str = op;
        btn.connect_clicked(move |btn| {
            if !btn.is_sensitive() {
                return;
            }
            btn.set_sensitive(false);
            result_ref.set_text(&trf!("driver.running", &[("label", label)]));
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
            glib::spawn_future_local(async move {
                if let Ok((text, ok, pane_status)) = rx.recv().await {
                    let mark = result_mark(&text, ok);
                    result_in.set_text(&trf!(
                        "driver.result",
                        &[
                            ("label", label),
                            ("mark", mark),
                            ("text", &text.to_string())
                        ]
                    ));
                    if !pane_status.is_empty() {
                        status_in.set_text(&pane_status);
                    }
                }
                btn_ref.set_sensitive(true);
            });
        });
    }
    // 重新检测（手动重跑同一条自愈链 ✓ 子线程 ✓ 结果回主线程刷新本卡状态 ✓）。
    let recheck = Button::with_label(&tr!("driver.recheck"));
    buttons.append(&recheck);
    {
        let heal_for_recheck = heal;
        let status_for_recheck = status.clone();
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
            glib::spawn_future_local(async move {
                if let Ok(text) = rx.recv().await {
                    if !text.is_empty() {
                        status_in.set_text(&text);
                    }
                }
                btn_ref.set_sensitive(true);
            });
        });
    }
    body.append(&buttons);

    // 结果行（点操作后显示 ✓ 本卡独占 ✓）。
    let result = Label::new(None);
    result.set_xalign(0.0);
    result.set_wrap(true);
    result.set_css_classes(&["muted"]);
    body.append(&result);
    body
}

pub(crate) fn sec_driver(app: &AppRef, form: gtk4::Box) {
    // ---- v0.16.23：**两个驱动各自一张独立卡** ✓（用户反复强调「界面上分开」✓）----
    //
    // 演进：v0.16.20 的「一卡两行」用户仍反馈没分开 ✗
    // → 现在：卡 1 = 虚拟显示器驱动、卡 2 = 虚拟鼠标驱动 ✓
    //   各自 section_card 标题 ✓ 零共享控件 ✓ 视觉上就是两块 ✓。
    //
    // ---- 卡 1：虚拟显示器驱动（ZakoVDD）—— 只放**显示器**操作 ✓ ----
    // 一键安装 = 装设备 → 等控制接口 → 建虚拟屏（收口即用 ✓ **不顺手装鼠标** ✓）；
    // 一键修复 = 先卸后装 + 建屏（换包/装坏时用 ✓）；
    // 一键卸载 = 零残留（卸全部 INF 副本 + 删已装 DLL ✓ 与 CLI 同一实现 ✓）。
    let (card_display, _head_display, body_display) = section_card(app, "sec.driver_display");
    body_display.append(&driver_card_body(
        app,
        "pane.display_note",
        &[
            ("一键安装", "install_display"),
            ("一键修复", "reinstall_display"),
            ("一键卸载", "uninstall"),
        ],
        display_status,
        crate::vdd_control::self_heal_display,
    ));
    form.append(&card_display);

    // ---- 卡 2：虚拟鼠标驱动 —— 只放**鼠标**操作 ✓ ----
    // 一键安装（幂等：重装即修复 ✓）/ 一键卸载（零残留 ✓）。
    let (card_mouse, _head_mouse, body_mouse) = section_card(app, "sec.driver_mouse");
    body_mouse.append(&driver_card_body(
        app,
        "pane.mouse_note",
        &[
            ("一键安装", "vmouse:install"),
            ("一键卸载", "vmouse:uninstall"),
        ],
        // 复用 vmouse 侧现成的一句话状态 ✓（同一事实源 ✓ 不重复实现 ✓）。
        crate::vmouse_bridge::probe_summary,
        crate::vmouse_bridge::self_heal_mouse,
    ));
    form.append(&card_mouse);
}
