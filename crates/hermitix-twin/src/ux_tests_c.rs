/// B1 阶段2b：twin 审批 UI——审批卡/角标/按钮接线/PIN 空提示/客户端等待态
/// 结构断言（循既有源码文本断言风格；用户裁决 B 审批列表「安推荐来」）。
#[test]
fn approval_ui_and_pin_optional_are_wired() {
    let ap = include_str!("ui/approval_panel.rs");
    // ① 审批卡：分区卡 + 计数角标 + 待批准行 + 反馈行；整卡默认隐藏（pending_count>0 显）。
    assert!(
        ap.contains("approval.title")
            && ap.contains("approval.badge")
            && ap.contains("approval_row"),
        "审批面板缺卡片标题/角标/行结构 ✓"
    );
    assert!(
        ap.contains("card.set_visible(false)"),
        "审批卡应默认隐藏（pending_count>0 由 1s tick 显）✓"
    );
    // ② 按钮档位：批准 = accent 主按钮（§3.4 suggested-action），拒绝 = danger 幽灵。
    assert!(
        ap.contains("suggested-action") && ap.contains("btn-danger-quiet"),
        "批准/拒绝按钮未按 §3.4 主按钮/danger 幽灵分档 ✓"
    );
    // ③ 接线：批准 → Runtime::approval_approve（Err → error-text 反馈行）；拒绝 → approval_reject。
    assert!(
        ap.contains("approval_approve(&fp)") && ap.contains("approval_reject(&fp)"),
        "行按钮未接 Runtime 审批门面 ✓"
    );
    assert!(
        ap.contains("Some(Err(e))") && ap.contains("error-text"),
        "approve Err 缺错误反馈行 ✓"
    );
    // ④ 刷新挂既有 1s tick（refresh_pin_lock_banner 同车，不新造定时器）。
    let hp = include_str!("ui/host_panel.rs");
    assert!(
        hp.contains("approval_panel::refresh_approvals(app)"),
        "审批卡未挂既有轮询周期 ✓"
    );
    assert!(
        hp.contains("approval_panel::build_approval_card(app)"),
        "分享本机页缺审批列表卡 ✓"
    );
    // ⑤ PIN 可选化：审批模式复选框 + 空码提示行 + 两态同步；start_host 空码分支。
    assert!(
        hp.contains("approval_panel::build_approval_mode_row(app)"),
        "配对码卡缺审批模式复选框/提示行 ✓"
    );
    assert!(
        ap.contains("approval_mode_checked()") && ap.contains("sync_pin_card_mode"),
        "PIN 可选化缺两态同步 ✓"
    );
    let sess = include_str!("ui/app_session.rs");
    assert!(
        sess.contains("if approval_mode_checked()"),
        "start_host 缺审批模式 = 空配对码分支 ✓"
    );
    let rt = include_str!("runtime.rs");
    assert!(
        rt.contains("fn approval_pending")
            && rt.contains("fn approval_approve")
            && rt.contains("fn approval_reject"),
        "Runtime 缺审批门面方法 ✓"
    );
    assert!(
        rt.contains("pin.is_empty()"),
        "set_host_pin 缺空码 = 清空（审批模式）分支 ✓"
    );
    // ⑥ 客户端等待态：退避重试状态行 + HOLD 钩子（rt.approval_waiting*）。
    let cs = include_str!("runtime/client_start.rs");
    assert!(
        cs.contains("rt.approval_waiting") && cs.contains("rt.approval_waiting_hold"),
        "客户端等待态缺批准等待文案接线 ✓"
    );
    // ⑦ Runtime 接线：with_approval_hold 注入（阶段2a 挂起协议）；旧策略钩子已移除。
    assert!(
        rt.contains("with_approval_hold(approval_mgr.clone())"),
        "start_host 缺批准挂起注入 ✓"
    );
    assert!(
        !rt.contains("with_approval_policy"),
        "旧策略钩子应已移除（hold 协议取代）✓"
    );
    // ⑧ zh+en 双表同键（阶段2b 新键 16 个）。
    let zh = include_str!("../locales/zh-CN.json");
    let en = include_str!("../locales/en.json");
    for key in [
        "approval.title",
        "approval.badge",
        "approval.hint",
        "approval.approve",
        "approval.reject",
        "approval.row_detail",
        "approval.ago.now",
        "approval.ago.secs",
        "approval.ago.mins",
        "approval.approved_ok",
        "approval.rejected_ok",
        "host.approval_mode_chk",
        "host.approval_mode_hint",
        "status.approval_mode_on",
        "rt.approval_waiting",
        "rt.approval_waiting_hold",
    ] {
        assert!(zh.contains(&format!("\"{key}\"")), "zh 表缺新键 {key} ✓");
        assert!(en.contains(&format!("\"{key}\"")), "en 表缺新键 {key} ✓");
    }
}

/// 阶段2b 遗留②修复：审批模式复选框态持久化接线（config.approval_mode_ui）。
/// 切换 → 写 config + save（失败告警）；启动 → 接回调前从 config 预勾恢复
/// （start_host 读勾选态直接空码 = 启动自动清码）。
#[test]
fn approval_mode_ui_persistence_is_wired() {
    let ap = include_str!("ui/approval_panel.rs");
    // ① 切换持久化：写 config.approval_mode_ui + save（失败告警，与视图偏好同口径）。
    assert!(
        ap.contains("cfg.approval_mode_ui = on") && ap.contains("cfg.save()"),
        "审批模式复选框未写 config 或缺持久化 ✓"
    );
    assert!(
        ap.contains("log.approval_mode_save_failed"),
        "审批模式持久化失败缺告警 ✓"
    );
    // ② 持久化先于 runtime 早退：共享未开启时切换同样落盘（启动恢复依赖它）。
    let persist_pos = ap
        .find("cfg.approval_mode_ui = on")
        .expect("持久化写入应在位");
    let early_return_pos = ap
        .find("主机未启动：只记住勾选态")
        .expect("主机未启动分支应在位");
    assert!(
        persist_pos < early_return_pos,
        "持久化必须先于主机未启动早退，否则未开共享时勾选不落盘 ✓"
    );
    // ③ 启动恢复：接回调前从 config 预勾（零副作用）；start_host 读勾选态走空码。
    assert!(
        ap.contains("app.config.borrow().approval_mode_ui"),
        "审批模式复选框缺启动恢复（重启回 PIN 模式即此缺口）✓"
    );
    let sess = include_str!("ui/app_session.rs");
    assert!(
        sess.contains("if approval_mode_checked()"),
        "start_host 缺审批模式 = 空配对码分支（恢复勾选靠它生效）✓"
    );
    // ④ core config 字段在位（serde 默认 false 由 core config_approval_mode 测试钉死）。
    let core_cfg = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../crates/hermitix-core/src/config.rs"),
    )
    .unwrap();
    assert!(
        core_cfg.contains("pub approval_mode_ui: bool"),
        "core config 缺 approval_mode_ui 字段 ✓"
    );
    // ⑤ zh+en 双表同键（新增持久化告警键）。
    let zh = include_str!("../locales/zh-CN.json");
    let en = include_str!("../locales/en.json");
    assert!(
        zh.contains("\"log.approval_mode_save_failed\"")
            && en.contains("\"log.approval_mode_save_failed\""),
        "双表缺 log.approval_mode_save_failed ✓"
    );
}
