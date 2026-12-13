//! 设置页分节：页头（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

/// 搭建设置页脚手架（**全页唯一一份** ✓）并返回 (保存按钮, 内容 form, 错误标签)。
pub(crate) fn sec_header(
    app: &AppRef,
    outer: gtk4::Box,
) -> (gtk4::Button, gtk4::Box, gtk4::Label, gtk4::ScrolledWindow) {
    // ---- 页头：标题 + 说明 + 「保存并应用」（页面态常驻，不再随弹窗销毁）----
    let head = Box::new(Orientation::Horizontal, 10);
    let head_col = Box::new(Orientation::Vertical, 2);
    let title = Label::new(None);
    app.tr_text({
        let t = title.clone();
        move || t.set_text(&tr!("set.title"))
    });
    title.set_css_classes(&["page-title"]);
    title.set_xalign(0.0);
    head_col.append(&title);
    let hint = Label::new(None);
    app.tr_text({
        let h = hint.clone();
        move || h.set_text(&tr!("set.subtitle"))
    });
    hint.set_css_classes(&["page-subtitle"]);
    hint.set_xalign(0.0);
    head_col.append(&hint);
    head.append(&head_col);
    let head_spacer = Box::new(Orientation::Horizontal, 0);
    head_spacer.set_hexpand(true);
    head.append(&head_spacer);
    let save = Button::new();
    app.tr_text({
        let b = save.clone();
        move || b.set_label(&tr!("btn.save_apply"))
    });
    save.set_css_classes(&["suggested-action"]);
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

    let scroll = ScrolledWindow::new();
    scroll.set_vexpand(true);
    let form = Box::new(Orientation::Vertical, 16);
    scroll.set_child(Some(&form));
    outer.append(&scroll);

    (save, form, error_label, scroll)
}
