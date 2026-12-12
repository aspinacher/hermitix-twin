//! 设置页分节：端口模式（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_port(
    app: &AppRef,
    scroll: gtk4::ScrolledWindow,
    general_box: gtk4::Box,
    collectors: &mut Vec<SettingCollector>,
) {
    // ---- v0.14.0 端口模式（R4）----
    // 自动 = 从宣告端口起找第一个空闲端口，被占用则退避并重新广播 mDNS；
    // 固定 = 严格按宣告端口监听，被占用则**明确报错**（不静默换端口——
    // 那会让已互信客户端连不上且无从排查）。
    // 注意：用户显式填了自定义端口时，无论此档如何都按固定语义处理，
    // 否则会重演 v0.9.7「宣告 X 却听 48010」的老缺陷。
    // 本节需要配置快照（借条只在本节内有效，避免与后续 borrow_mut 重叠）。
    let cfg = app.config.borrow();
    let port_mode_combo = ComboBoxText::new();
    port_mode_combo.append(Some("auto"), &tr!("opt.port.port_mode.auto"));
    port_mode_combo.append(Some("fixed"), &tr!("opt.port.port_mode.fixed"));
    port_mode_combo.set_active_id(Some(match cfg.port_mode {
        hermitix_core::PortMode::Auto => "auto",
        hermitix_core::PortMode::Fixed => "fixed",
    }));
    setting_row(&general_box, "端口模式", &port_mode_combo);
    block_scroll_warp(&port_mode_combo, &scroll);
    let port_hint = Label::new(None);
    port_hint.set_xalign(0.0);
    port_hint.set_wrap(true);
    port_hint.set_css_classes(&["muted"]);
    port_hint.set_text(
    "自动模式下若宣告端口被占用会改听其他端口，并自动重新广播；已互信的客户端会通过局域网发现自动跟上，无需重新配对。"
);
    general_box.append(&port_hint);

    // R-22：本节采集闭包（端口模式：只写配置，下次 start_host 生效）。
    collectors.push(std::boxed::Box::new({
        let port_mode_combo = port_mode_combo.clone();
        move |cfg: &mut Config| {
            cfg.port_mode = match port_mode_combo.active_id().as_deref() {
                Some("fixed") => hermitix_core::PortMode::Fixed,
                _ => hermitix_core::PortMode::Auto,
            };
            Ok(())
        }
    }));
}
