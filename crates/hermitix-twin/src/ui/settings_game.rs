//! 设置页分节：游戏模式（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_game(
    app: &AppRef,
    form: gtk4::Box,
    watch_card: gtk4::Box,
    watch_box: gtk4::Box,
    collectors: &mut Vec<SettingCollector>,
) {
    // 玩 FPS/主机游戏时，客户端的 Win 键、Alt+Tab 等若泄漏到主机会把
    // 桌面搞乱（切窗口/开开始菜单）。开启后由 game_mode 模块装全局
    // 键盘钩子吞掉这些组合；退出组合键（可自定义）用来解除控制模式。
    let gm_check = CheckButton::new();
    {
        let c = gm_check.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.game_mode"))));
    }
    gm_check.set_active(crate::game_mode::is_active());
    watch_box.append(&gm_check);

    // 退出组合键：复用键位映射同款录制器（避免第二套录制逻辑）。
    let gm_record_btn = Button::new();
    {
        let b = gm_record_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.record_exit")));
    }
    let gm_exit_slot = Label::new(None);
    {
        let text = app.game_exit_combo.borrow().clone();
        // 默认值提示走词条；let 绑定保证临时 String 活过 set_text 调用（E0716）。
        let default_text = tr!("lbl.game_exit_default");
        gm_exit_slot.set_text(if text.trim().is_empty() {
            &default_text
        } else {
            &text
        });
    }
    gm_exit_slot.set_css_classes(&["muted"]);
    // idle_label = 录制结束/取消后按钮恢复文案——与按钮主标签同用 btn.record_exit 词条
    // （P1 口径：动态文本不登记热切换，语言切换后由重建/重启刷新）。
    install_combo_recorder(app, &gm_record_btn, &gm_exit_slot, &tr!("btn.record_exit"));
    let gm_row = Box::new(Orientation::Horizontal, 8);
    gm_row.append(&gm_record_btn);
    gm_row.append(&gm_exit_slot);
    watch_box.append(&gm_row);
    let gm_hint = Label::new(None);
    gm_hint.set_xalign(0.0);
    gm_hint.set_wrap(true);
    gm_hint.set_css_classes(&["muted"]);
    gm_hint.set_text(&tr!("hint.game_mode_hook"));
    watch_box.append(&gm_hint);
    // 开关联动：把意图写进 AppRef，会话建立时由 runtime 读取并安装钩子。
    {
        let app_gm = app.clone();
        gm_check.connect_toggled(move |c| app_gm.game_mode_on.set(c.is_active()));
    }
    //
    // `game_mode::install` 把我方配置的退出组合键装进全局键盘钩子，
    // 按下后钩子只置一个标志位——**必须有人轮询它才会有效果**。
    // 第 16 轮只装了钩子没做轮询，等于用户配了退出键却毫无作用。
    //
    // 轮询周期 200ms：人按完键到响应 <0.2s 可感知为「即时」，
    // 而每秒只做一次原子读，开销可忽略。
    {
        let app_exit = app.clone();
        glib::timeout_add_local(Duration::from_millis(200), move || {
            // 未启用游戏模式时完全不读——避免无谓唤醒全局（钩子不在时这本身就是空转）。
            if !crate::game_mode::is_active() {
                return glib::ControlFlow::Continue;
            }
            if !crate::game_mode::take_exit_requested() {
                return glib::ControlFlow::Continue;
            }
            // 用户按了退出组合键：结束观看会话。
            // end_watch_session 内部会 uninstall 钩子（幂等），
            // 所以不必在此重复卸——重复卸只会多写一次日志。
            logsink::push_ui(LogLevel::Info, &tr!("log.game_exit"));
            app_exit.end_watch_session();
            if app_exit.page.get() == PAGE_WATCH {
                app_exit.page.set(PAGE_HOME);
                app_exit.stack.set_visible_child_name(PAGE_HOME);
                app_exit.sync_nav_selection();
                app_exit.sync_session_chip();
                app_exit.sync_shell_chrome(); // G1：游戏模式退出回首页 → 还原三层带。
                app_exit
                    .header_status
                    .set_text(&tr!("status.game_exit_done"));
            }
            glib::ControlFlow::Continue
        });
    }
    // 退出组合键不单独设回调：录制器直接写 Label，保存时从 Label 读回
    // （Label 是唯一可视源，也顺便是唯一数据源，避免两份状态不一致）。

    form.append(&watch_card);

    collectors.push(std::boxed::Box::new({
        let app = app.clone();
        let gm_exit_slot = gm_exit_slot.clone();
        move |cfg: &mut Config| {
            cfg.game_mode = app.game_mode_on.get();
            cfg.game_exit_combo = gm_exit_slot.text().to_string();
            Ok(())
        }
    }));
}
