//! 设置页分节：观看（客户端）（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_watch(
    app: &AppRef,
    scroll: gtk4::ScrolledWindow,
    collectors: &mut Vec<SettingCollector>,
) -> (gtk4::Box, gtk4::Box) {
    // ---- 观看（客户端）分区（v0.3.7 重组：客户端专属项独立成节；v0.4.4 入卡）----
    // 本节需要配置快照（借条只在本节内有效，避免与后续 borrow_mut 重叠）。
    let cfg = app.config.borrow();
    let (watch_card, _watch_head, watch_box) = section_card(app, "sec.watch");

    // v0.44.0 重构：「连接后自动进入的窗口形态」旧下拉已删除——同一概念现在只有
    // 一处控制（客户端分区「客户端窗口模式」，写 client_display.window_mode，
    // 设计 §4.3 的位置）。此处不再放第二个入口，避免两处 UI 写两个存储。

    let jitter_row = Box::new(Orientation::Horizontal, 8);
    let jitter_scale = Scale::with_range(Orientation::Horizontal, 10.0, 100.0, 10.0);
    jitter_scale.set_value(cfg.jitter_ms.clamp(10, 100) as f64);
    jitter_scale.set_width_request(220);
    jitter_scale.set_draw_value(true);
    jitter_row.append(&jitter_scale);
    setting_row(&watch_box, "音频起播缓冲（ms）", &jitter_row);
    block_scroll_warp(&jitter_row, &scroll);
    let jitter_val = Label::new(None);
    // 主机自动发现：v0.5 起选设备的唯一来源（无手动输入兜底），恒开不再可关——
    // 原「自动发现局域网主机」开关已移除；旧配置的 auto_discover 字段保留兼容但不再读取。

    let keymap_title = Label::new(None);
    {
        let l = keymap_title.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.keymap_title")));
    }
    keymap_title.set_xalign(0.0);
    watch_box.append(&keymap_title);
    let keymap_hint = Label::new(None);
    {
        let l = keymap_hint.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.keymap_hint")));
    }
    keymap_hint.set_xalign(0.0);
    keymap_hint.set_wrap(true);
    keymap_hint.set_css_classes(&["muted"]);
    watch_box.append(&keymap_hint);

    // R-22：本节采集闭包（音频抖动缓冲）。
    collectors.push(std::boxed::Box::new({
        let jitter_scale = jitter_scale.clone();
        let jitter_val = jitter_val.clone();
        move |cfg: &mut Config| {
            let jitter_ms = (jitter_scale.value() as u32).clamp(10, 100) / 10 * 10;
            jitter_val.set_text(&trf!("watch.jitter", &[("ms", &jitter_ms.to_string())]));
            cfg.jitter_ms = jitter_ms;
            Ok(())
        }
    }));

    (watch_card, watch_box)
}
