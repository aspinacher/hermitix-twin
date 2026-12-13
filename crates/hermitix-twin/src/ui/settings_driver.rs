//! 设置页分节：驱动管理（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。
//!
//! # v0.16.20 列表式重构（用户原话「驱动的界面上应该是完全分开的」✓）
//!
//! 旧实现：三块竖排分栏（显示器 / 鼠标 / 混装栏）+ 顶部总判定行 + 5 秒轮询线程 ✗。
//! 用户口径三条 ✓：
//! ① **两个驱动彻底分开** ✓ → 混装入口从驱动卡**移除** ✓（一次动两个驱动的组合键
//!    本身就是混 ✓；全新机器场景保留在协助页横幅 —— 那里有独立语境 ✓ 不进驱动卡 ✓）。
//! ② **列表形式 + 状态 + 一键安装/一键卸载/一键修复** ✓ → 一个驱动一行 ✓
//!    行内自带 状态 + 一键操作 ✓ 结果本行独占 ✓。
//! ③ **界面注释太多要清爽 + 屏幕空间大量浪费** ✓ → 说明收进 tooltip ✓
//!    总判定行与轮询线程移除 ✓（组合状态就是「混」✓ 每行状态由各自探针维护 ✓）。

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

/// 驱动列表行：**一个驱动一行** ✓（用户要求两个驱动彻底分开 ✓）。
///
/// 行内结构：名称（tooltip 挂说明）│ 状态（本行独占 ✓）│ 一键操作组；
/// 结果行在按钮行下方，点操作后填充（本行独占 ✓ 不与另一行混述 ✓）。
///
/// 操作在**子线程**跑（装驱动数秒、含等拓扑切换），结果经 async_channel 回主线程；
/// 提权包装由 `run_driver_op_elevated` / `run_elevated_op` 负责（未提权自动弹 UAC）。
/// 探针也在**子线程**算 ✓（2026-12-13 修 ✓ 探针再慢也不卡界面 ✓）。
fn driver_row(
    app: &AppRef,
    title_key: &'static str,
    note_key: &'static str,
    // 本行操作集（(按钮文案, op) ✓ —— 显示器/鼠标各是各的 op 集 ✓ 不得混 ✓）。
    ops: &[(&'static str, &'static str)],
    // 本行状态探针 ✓（初值与点后复检**同一个** ✓ 两行各送各的 ✓）。
    probe: fn() -> String,
    // 本行自愈入口（v0.16.20 用户要求 ✓：检测本地能否正常工作 ✓ 缺失自行补全 ✓
    // 正常工作时不提示安装 ✓ —— 开页即跑、点「重新检测」也跑 ✓ 幂等 ✓）。
    heal: fn() -> String,
) -> ListBoxRow {
    let row_box = Box::new(Orientation::Horizontal, 12);
    row_box.set_margin_start(12);
    row_box.set_margin_end(12);
    row_box.set_margin_top(10);
    row_box.set_margin_bottom(10);

    // 名称 + 说明收进 tooltip ✓（用户口径「界面注释太多要清爽」✓ 不占屏幕 ✓）。
    let name = Label::new(None);
    name.set_xalign(0.0);
    name.set_css_classes(&["heading"]);
    app.tr_text({
        let name = name.clone();
        move || {
            name.set_text(&tr!(title_key));
            name.set_tooltip_text(Some(&tr!(note_key)));
        }
    });
    row_box.append(&name);

    // 状态（本行独占 ✓）。开页即**自动检测 + 自愈** ✓（v0.16.20 用户要求 ✓）：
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
    row_box.append(&status);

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
            // **载荷 3 元组** ✓（v0.16.20 起 ✓）：（结果文本, 是否成功, 本行状态文本）。
            // 总判定行已移除 ✓ 不再回传组合判定 ✓（组合状态就是「混」✗）。
            let (tx, rx) = async_channel::unbounded::<(String, bool, String)>();
            std::thread::spawn(move || {
                let outcome = if let Some(sub) = kind.strip_prefix("vmouse:") {
                    crate::vmouse_bridge::run_elevated_op(sub)
                } else {
                    crate::vdd_control::run_driver_op_elevated(kind)
                };
                // 探针在**子线程**算 ✓（主线程只 set_text ✓ 不现场探 ✓）。
                let pane_status = probe();
                let _ = tx.send_blocking((outcome.0, outcome.1, pane_status));
            });
            let result_in = result_ref.clone();
            let btn_ref = btn.clone();
            let status_in = status_ref.clone();
            glib::spawn_future_local(async move {
                if let Ok((text, ok, pane_status)) = rx.recv().await {
                    // **三态** ✓（2026-12-13 修 ✓）：部分完成不得压成「完成」✗。
                    // 口径：detail 以「部分完成」开头 ⇒ 中间态 ✓（run_driver_op 已按此前缀写 ✓）；
                    // 否则二值 ✓（完成 / 失败 ✓ —— 失败时 detail 里带「到哪一步成的」✓）。
                    let mark = result_mark(&text, ok);
                    result_in.set_text(&trf!(
                        "driver.result",
                        &[
                            ("label", label),
                            ("mark", mark),
                            ("text", &text.to_string())
                        ]
                    ));
                    // 本行状态行：点完**真复检** ✓（探针文本来自子线程 ✓ 空串不覆盖 ✓）。
                    if !pane_status.is_empty() {
                        status_in.set_text(&pane_status);
                    }
                }
                // **无论成功失败都要恢复按钮** ✓（2026-12-13 修 ✗）：恢复点在 if 块**外** ✓
                // channel 一断（提权子进程被 kill ✓）也恢复 ✓ 异常路径不许静默卡死 ✓。
                btn_ref.set_sensitive(true);
            });
        });
    }
    // 重新检测（手动重跑同一条自愈链 ✓ 子线程 ✓ 结果回主线程刷新本行状态 ✓）。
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
    row_box.append(&buttons);

    // 结果行（点操作后显示 ✓ 本行独占 ✓）。
    let result = Label::new(None);
    result.set_xalign(0.0);
    result.set_wrap(true);
    result.set_css_classes(&["muted"]);
    let inner = Box::new(Orientation::Vertical, 2);
    inner.append(&row_box);
    inner.append(&result);

    let row = ListBoxRow::new();
    row.set_child(Some(&inner));
    row.set_selectable(false);
    row
}

pub(crate) fn sec_driver(app: &AppRef, form: gtk4::Box) {
    // ---- 驱动管理：**独立卡片 + 列表式两行** ✓（v0.16.20 按用户口径重构 ✓）----
    //
    // 旧结构（v0.16.19）：三块竖排分栏 + 顶部总判定 + 轮询线程 ✗
    // → 纵向占约 20 行视觉块 ✗（用户：屏幕空间大量浪费 ✗）
    // → 混装入口仍是「两个驱动混在一起」✗（用户：驱动的界面上应该完全分开 ✗）。
    //
    // 新结构：一个驱动一行 ✓ 行内自带 状态 + 一键安装/修复/卸载 ✓
    // → 显示器行 3 键 ✓ 鼠标行 2 键 ✓ 互不沾边 ✓ 完全分开 ✓
    // → 说明进 tooltip ✓ 总判定与轮询移除 ✓ 卡片瘦身为约 4 行视觉块 ✓。
    let (_card, _head, content) = section_card(app, "sec.driver_mgmt");
    form.append(&_card);

    let list = ListBox::new();
    list.set_selection_mode(SelectionMode::None);

    // ---- 行 1：虚拟显示器驱动（ZakoVDD）—— 只放**显示器**操作 ✓ ----
    // 一键安装 = 装设备 → 等控制接口 → 建虚拟屏（收口即用 ✓ **不顺手装鼠标** ✓）；
    // 一键修复 = 先卸后装 + 建屏（换包/装坏时用 ✓）；
    // 一键卸载 = 零残留（卸全部 INF 副本 + 删已装 DLL ✓ 与 CLI 同一实现 ✓）。
    let row_display = driver_row(
        app,
        "pane.display",
        "pane.display_note",
        &[
            ("一键安装", "install_display"),
            ("一键修复", "reinstall_display"),
            ("一键卸载", "uninstall"),
        ],
        display_status,
        crate::vdd_control::self_heal_display,
    );
    // ---- 行 2：虚拟鼠标驱动 —— 只放**鼠标**操作 ✓ ----
    // 一键安装（幂等：重装即修复 ✓）/ 一键卸载。上游缺口（HID 设备接口未注册）
    // 重装/重启均无效 ✓ —— 不放「一键修复」假按钮 ✓（诚实终止 ✓）。
    let row_mouse = driver_row(
        app,
        "pane.mouse",
        "pane.mouse_note",
        &[
            ("一键安装", "vmouse:install"),
            ("一键卸载", "vmouse:uninstall"),
        ],
        // 复用 vmouse 侧现成的一句话状态 ✓（同一事实源 ✓ 不重复实现 ✓
        // —— 两处各写一份文案必然漂移 ✗）✓.
        crate::vmouse_bridge::probe_summary,
        crate::vmouse_bridge::self_heal_mouse,
    );

    // **每行只挂一次** ✓（重复挂 = UI 上出现重复行 ✗ 用户以为有两个功能 ✗）。
    list.append(&row_display);
    list.append(&row_mouse);
    content.append(&list);
}
