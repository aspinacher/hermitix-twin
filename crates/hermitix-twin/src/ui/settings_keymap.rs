//! 设置页分节：按键映射录入（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_keymap(
    app: &AppRef,
    watch_box: gtk4::Box,
    collectors: &mut Vec<SettingCollector>,
) {
    // ---- P3 录入区：组合录制 + 生效键表 + 行内红字（方案 4.6；修 A5/A6）----
    // 行内校验：TextView 内容变更即校验（`#` 注释/空行跳过），错误以
    // 「第 N 行：原因」红字显示在下方；保存链路复用同一 parse 入口。
    // 本节需要配置快照（借条只在本节内有效，避免与后续 borrow_mut 重叠）。
    let cfg = app.config.borrow();
    let keymap_inline = Label::new(None);
    keymap_inline.set_xalign(0.0);
    keymap_inline.set_wrap(true);
    keymap_inline.set_css_classes(&["error-text"]);
    watch_box.append(&keymap_inline);

    // 组合录制：按钮进入录制态后，下一次真实按键组合（含修饰，用 gdk 事件
    // 自带的修饰状态）即被捕获，经 core KeyCombo 规范渲染后填入对应槽位；
    // 捕获完成自动退出录制态，不再手打黑话。
    let record_src_btn = Button::new();
    {
        let b = record_src_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.record_src")));
    }
    let record_dst_btn = Button::new();
    {
        let b = record_dst_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.record_dst")));
    }
    let src_slot = Label::new(None);
    {
        let l = src_slot.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.src_empty")));
    }
    let dst_slot = Label::new(None);
    {
        let l = dst_slot.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.dst_empty")));
    }
    src_slot.set_css_classes(&["muted"]);
    dst_slot.set_css_classes(&["muted"]);
    // 槽位 idle 文案走词条（同 settings_game.rs 先例）：录制按钮标签与
    // 槽位提示同源 btn.record_*，切语言时两处保持一致。
    install_combo_recorder(app, &record_src_btn, &src_slot, &tr!("btn.record_src"));
    install_combo_recorder(app, &record_dst_btn, &dst_slot, &tr!("btn.record_dst"));
    // 生效键表：列出全部可映射键（协议键名 + 中文展示名双列），点击插入目标。
    let keylist_btn = Button::new();
    {
        let b = keylist_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.keymap_list")));
    }
    {
        let popover = build_key_table_popover(&keylist_btn, &dst_slot);
        keylist_btn.connect_clicked(move |_| popover.popup());
    }
    let add_binding_btn = Button::new();
    {
        let b = add_binding_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.add_binding")));
    }
    let record_row = Box::new(Orientation::Horizontal, 8);
    record_row.append(&record_src_btn);
    record_row.append(&src_slot);
    record_row.append(&record_dst_btn);
    record_row.append(&dst_slot);
    record_row.append(&keylist_btn);
    record_row.append(&add_binding_btn);
    watch_box.append(&record_row);

    // 自检 ping（v0.6，方案 4.6）：对当前每一条合法映射发一次探针组合
    // （目标修饰 + 安全键 + Tap），主机注入失败以同一 seq 回 Nack，
    // 超时无回执的条目标「未在对端生效」——修 A6「配错映射无反馈」。
    let probe_row = Box::new(Orientation::Horizontal, 8);
    let probe_btn = Button::new();
    {
        let b = probe_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.probe")));
    }
    // tooltip 走 tr_text 登记：语言热切换时随 apply_language 重设（与 btn.probe 同口径）。
    {
        let b = probe_btn.clone();
        app.tr_text(move || b.set_tooltip_text(Some(&tr!("tip.keymap_probe"))));
    }
    let probe_status = Label::new(None);
    probe_status.set_xalign(0.0);
    probe_status.set_wrap(true);
    probe_status.set_css_classes(&["muted"]);
    probe_status.set_hexpand(true);
    probe_row.append(&probe_btn);
    probe_row.append(&probe_status);
    watch_box.append(&probe_row);

    let keymap_view = gtk4::TextView::new();
    keymap_view.set_monospace(true);
    let keymap_text = hermitix_core::render_bindings_text(&cfg.keybindings);
    keymap_view.buffer().set_text(&keymap_text);
    {
        // changed → 行内校验（初次加载合法内容，红字为空）。
        let inline_ref = keymap_inline.clone();
        keymap_view.buffer().connect_changed(move |buffer| {
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            inline_ref.set_text(&match hermitix_core::parse_binding_text(&text) {
                Ok(_) => String::new(),
                Err((line, msg)) => trf!(
                    "keymap.line_err",
                    &[("line", &(line + 1).to_string()), ("msg", &msg.to_string())]
                ),
            });
        });
    }
    {
        // 「添加映射」：两个槽位各解析为一个组合，追加到文本视图末尾；
        // 追加后行内校验立即反馈（重复源/空组合等即红字，不会静默入库）。
        let view_ref = keymap_view.clone();
        let src_ref = src_slot.clone();
        let dst_ref = dst_slot.clone();
        add_binding_btn.connect_clicked(move |_| {
            let src_text = src_ref.text().to_string();
            let dst_text = dst_ref.text().to_string();
            let Ok(from) = hermitix_core::keybinding::KeyCombo::parse_text(&src_text) else {
                src_ref.set_text(&tr!("keymap.src_unparsed"));
                return;
            };
            let Ok(to) = hermitix_core::keybinding::KeyCombo::parse_text(&dst_text) else {
                dst_ref.set_text(&tr!("keymap.dst_unparsed"));
                return;
            };
            let buffer = view_ref.buffer();
            let mut text = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            text.push('\n');
            text.push_str(&format!("{}={}", from.render(), to.render()));
            buffer.set_text(&text);
        });
    }
    let keymap_scroll = ScrolledWindow::new();
    keymap_scroll.set_min_content_height(110);
    keymap_scroll.set_child(Some(&keymap_view));
    watch_box.append(&keymap_scroll);

    // 自检 ping 接线（v0.6，修 A6）：按钮触发从当前已保存配置发探针；
    // 状态行弱引用交 App 保存（Rc<App> 不可字段赋值），handle_message 的
    // UiMessage::InputNack 分支据 seq 消费结果并写同一行。
    *app.probe_status.borrow_mut() = Some(probe_status.clone());
    {
        // 超时轮询：在途探针超过 PROBE_TIMEOUT_MS 无回执 → 记「未在对端生效」。
        let app_tick = app.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let mut run = app_tick.probe_run.borrow_mut();
            let Some(run) = run.as_mut() else {
                return glib::ControlFlow::Break;
            };
            if run.started.elapsed() < Duration::from_millis(PROBE_TIMEOUT_MS) {
                return glib::ControlFlow::Continue;
            }
            let _ = run;
            app_tick.finish_probe();
            glib::ControlFlow::Break
        });
    }
    {
        let app_probe = app.clone();
        probe_btn.connect_clicked(move |_| app_probe.start_probe_from_ui());
    }

    collectors.push(std::boxed::Box::new({
        let keymap_view = keymap_view.clone();
        move |cfg: &mut Config| {
            let buffer = keymap_view.buffer();
            // P3：设置页文本视图为组合语法（Q4 导入视图），存储只存结构化 KeyBinding。
            let keymap = hermitix_core::parse_binding_text(&buffer.text(
                &buffer.start_iter(),
                &buffer.end_iter(),
                false,
            ))
            .map_err(|(line, msg)| {
                trf!(
                    "keymap.row_err",
                    &[("line", &(line + 1).to_string()), ("msg", &msg.to_string())]
                )
            })?;
            cfg.keybindings = keymap;
            Ok(())
        }
    }));
}
