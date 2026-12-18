//! 设置页分节：页头（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 治理 wave G4（割裂源⑤）：页头单行化——标题（共享 page_header，16px medium）
//! + 四页签（调用方传入，文本按钮档）+ 诊断 + 保存并入同一 ≤40px 行；旧「标题 +
//! 副标题竖列 + 独立页签带」双带结构退役（副标题键只删调用不删键）。
//! 错误行仍挂 `outer`（弱引用持有，进入设置页由 switch_nav_page 清空）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

/// 设置页页头（G4 单行）：标题 + 四页签 + 占位 + 诊断弹窗入口 + 保存。
/// 返回 (保存按钮, 错误行)——保存按钮交 sec_save 接线，错误行弱引用交 app。
pub(crate) fn sec_header(
    app: &AppRef,
    outer: gtk4::Box,
    tab_bar: &gtk4::Box,
) -> (gtk4::Button, gtk4::Label) {
    // ---- G4 单行页头（L2 ≤40px）：标题 + 页签 + 占位 + 诊断 + 保存 ----
    let head = Box::new(Orientation::Horizontal, 10);
    // 标题 = 共享紧凑页头（16px medium，G2 单点；文案经 i18n 登记，语言切换
    // 即时重设）。22px 大标题与副标题行退役（样式键保留，只删调用）。
    head.append(&page_header(app, "set.title"));
    // 四页签同排：页签栏由 build_settings_tabs 构建（文本按钮档 + 选中高亮
    // 单一事实源 = stack visible child，机制零改动），此处仅重 parent 入行。
    // v0.17.2 缺陷波 F3②：页签栏挂 .settings-head-tabs 标记，供静态版式层
    // 收敛页头行按钮高度（≤40px）；页签机制零改动。
    tab_bar.add_css_class("settings-head-tabs");
    head.append(tab_bar);
    let head_spacer = Box::new(Orientation::Horizontal, 0);
    head_spacer.set_hexpand(true);
    head.append(&head_spacer);
    // 诊断弹窗入口（2026-12-18 用户裁决：设置页底部固定诊断区移除 → 按需
    // 弹窗；G4 零回退）。
    let diag_btn = Button::new();
    app.tr_text({
        let b = diag_btn.clone();
        move || b.set_label(&tr!("sec.diag"))
    });
    // 减重（G4）：紧凑档 .head-btn（仅版式 padding/min-height，零色值）收敛
    // 按钮高度入 ≤40px 行；色档 flat 不变。
    diag_btn.set_css_classes(&["flat", "head-btn"]);
    diag_btn.set_valign(Align::Center);
    diag_btn.set_widget_name("diag_open_btn");
    {
        let app_c = app.clone();
        diag_btn.connect_clicked(move |_| show_diagnostics_dialog(&app_c));
    }
    head.append(&diag_btn);
    let save = Button::new();
    app.tr_text({
        let b = save.clone();
        move || b.set_label(&tr!("btn.save_apply"))
    });
    // 保存减重（G4）：accent 主按钮档保留（suggested-action，全应用 §3.4
    // 同档）+ 紧凑档 .head-btn 收敛高度。
    save.set_css_classes(&["suggested-action", "head-btn"]);
    save.set_valign(Align::Center);
    head.append(&save);
    outer.append(&head);
    let error_label = Label::new(None);
    error_label.set_wrap(true);
    error_label.set_xalign(0.0);
    error_label.set_css_classes(&["error-text"]);
    outer.append(&error_label);
    // 进入设置页时由 switch_nav_page 清空（弱引用持有）。
    *app.set_error_label.borrow_mut() = Some(error_label.downgrade());

    (save, error_label)
}
