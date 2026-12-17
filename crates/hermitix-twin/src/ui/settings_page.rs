//! settings_page（P10：从 `ui.rs` 拆出，规则 22 单文件 ≤800 行）。
//!
//! 设置页（治理 wave G4，割裂源⑤）：单行页头（标题 + 四页签 + 诊断 + 保存）
//! + 错误行 + 四个子页签（通用/显示与采集/观看与输入/安全与网络）——旧「标题 +
//! 说明两行页头 + 独立页签带」双带结构退役。互信设备管理（原设备页）并入安全
//! 页签——功能零删减口径。§3.4 修订（2026-12-18 用户裁决）：底部固定诊断区
//! 移除 → 按需弹窗（页头「诊断」按钮，G4 零回退）。采集闭包机制（collectors →
//! 先全部校验再落盘）不变。
use super::*;

/// 设置页：单行页头（标题 + 四页签 + 诊断 + 保存）+ 错误行 + 四个子页签。
pub(crate) fn build_settings_page(app: &AppRef) -> Box {
    let outer = Box::new(Orientation::Vertical, 16);
    outer.set_margin_start(24);
    outer.set_margin_end(24);
    outer.set_margin_top(20);
    outer.set_margin_bottom(20);

    let mut collectors: Vec<SettingCollector> = Vec::new();

    // ---- 四个子页：各带表单与滚动容器（页签切换互不牵动）----
    let form_general = Box::new(Orientation::Vertical, 16);
    let form_display = Box::new(Orientation::Vertical, 16);
    let form_watch = Box::new(Orientation::Vertical, 16);
    let form_security = Box::new(Orientation::Vertical, 16);
    let scroll_general = ScrolledWindow::new();
    scroll_general.set_child(Some(&form_general));
    let scroll_display = ScrolledWindow::new();
    scroll_display.set_child(Some(&form_display));
    let scroll_watch = ScrolledWindow::new();
    scroll_watch.set_child(Some(&form_watch));
    let scroll_security = ScrolledWindow::new();
    scroll_security.set_child(Some(&form_security));
    let (tab_bar, sub_stack) = build_settings_tabs(
        app,
        &[
            ("general", "set.tab.general", scroll_general.clone()),
            ("display", "set.tab.display", scroll_display.clone()),
            ("watch", "set.tab.watch", scroll_watch.clone()),
            ("security", "set.tab.security", scroll_security.clone()),
        ],
    );
    // 调试专用视觉 QA 钩子（HT_UI_SHOT=setsec）：交出子页 stack 供截图切子页签。
    *app.set_sub_stack.borrow_mut() = Some(sub_stack.clone());
    // G4 单行页头：标题 + 四页签 + 诊断 + 保存同排（tab_bar 重 parent 入 head
    // 行）；错误行仍紧跟页头。内容区（sub_stack）上移紧随页头。
    let (save, error_label) = sec_header(app, outer.clone(), &tab_bar);
    outer.append(&sub_stack);

    // ① 通用：运行模式 / 更新 / 共享入口提示 / 静态主机
    sec_role(
        app,
        form_general.clone(),
        scroll_general.clone(),
        &mut collectors,
    );
    sec_update(
        app,
        form_general.clone(),
        scroll_general.clone(),
        &mut collectors,
    );
    let host_pointer = sec_share(app);
    sec_static(app, form_general.clone());
    // ② 显示与采集：视频 / 显示模式 / 虚拟显示器 / 驱动状态
    sec_video(
        app,
        form_display.clone(),
        scroll_display.clone(),
        host_pointer.clone(),
        &mut collectors,
    );
    let (_dual_card, dual_box) = sec_display(app, scroll_display.clone(), &mut collectors);
    sec_vdd(
        app,
        scroll_display.clone(),
        dual_box.clone(),
        &mut collectors,
    );
    sec_driver(app, form_display.clone());
    // ③ 观看与输入：观看 / 按键映射 / 游戏模式
    let (watch_card, watch_box) = sec_watch(app, scroll_watch.clone(), &mut collectors);
    sec_keymap(app, watch_box.clone(), &mut collectors);
    sec_game(
        app,
        form_watch.clone(),
        watch_card.clone(),
        watch_box.clone(),
        &mut collectors,
    );
    // ④ 安全与网络：通用 / 端口 / 加密 + 互信设备管理（原设备页并入）
    let (general_card, general_box) = sec_general(app, scroll_security.clone(), &mut collectors);
    sec_port(
        app,
        scroll_security.clone(),
        general_box.clone(),
        &mut collectors,
    );
    sec_cipher(
        app,
        form_security.clone(),
        scroll_security.clone(),
        general_card.clone(),
        general_box.clone(),
        &mut collectors,
    );
    // P10：互信设备管理并入安全页签（TOFU 信任库 + 授权记录；行内授权位与撤销
    // 按钮由 rebuild_trusted_list 构建，3s 发现刷新随设置页可见自动更新）。
    let (trusted_card, _trusted_head, trusted_content) = section_card(app, "sec.trusted");
    let trusted_scroll = ScrolledWindow::new();
    trusted_scroll.set_child(Some(&app.trusted_list));
    trusted_scroll.set_min_content_height(200);
    trusted_scroll.set_vexpand(true);
    trusted_content.append(&trusted_scroll);
    trusted_card.set_vexpand(true);
    form_security.append(&trusted_card);
    sec_save(app, save.clone(), error_label.clone(), collectors);

    outer
}
