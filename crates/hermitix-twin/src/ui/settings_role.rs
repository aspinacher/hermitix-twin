//! 设置页分节：运行模式（仅客户端 / 仅服务端 / 双角色）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_role(
    app: &AppRef,
    form: gtk4::Box,
    scroll: gtk4::ScrolledWindow,
    collectors: &mut Vec<SettingCollector>,
) {
    let cfg = app.config.borrow();
    let (card, _head, content) = section_card(app, "sec.role");
    form.append(&card);

    let role_combo = ComboBoxText::new();
    role_combo.append(Some("client"), &tr!("opt.role.client"));
    role_combo.append(Some("host"), &tr!("opt.role.host"));
    role_combo.append(Some("dual"), &tr!("opt.role.dual"));
    role_combo.set_active_id(Some(match cfg.role {
        hermitix_core::RoleMode::Client => "client",
        hermitix_core::RoleMode::Host => "host",
        hermitix_core::RoleMode::Dual => "dual",
    }));
    setting_row(&content, &tr!("lbl.role"), &role_combo);
    block_scroll_warp(&role_combo, &scroll);

    let hint = Label::new(Some(&tr!("hint.role")));
    hint.set_wrap(true);
    hint.set_xalign(0.0);
    hint.set_css_classes(&["dim-label"]);
    content.append(&hint);

    // 闭包由 settings_save 统一调用，参数就是待落盘的 Config（避免双重借用）。
    collectors.push(std::boxed::Box::new(move |cfg: &mut Config| {
        cfg.role = match role_combo.active_id().as_deref() {
            Some("client") => hermitix_core::RoleMode::Client,
            Some("host") => hermitix_core::RoleMode::Host,
            _ => hermitix_core::RoleMode::Dual,
        };
        Ok(())
    }));
}
