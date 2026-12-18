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

/// 治理 wave G1（割裂源①③）：工作区页三层常驻壳收束 + 列表页还原 + 日志面板
/// 高度上限。L1/L3 契约：watch/grid 窗口态收 HeaderBar+图标轨+状态栏（三带不再
/// 包围主内容，主内容 ≥70% 视口）；列表页还原三件；沉浸态既有逻辑未被破坏
/// （既有断言继续生效，本测试不删旧断言）。
fn g1_fn_body(src: &str, needle: &str) -> String {
    let at = src
        .find(needle)
        .unwrap_or_else(|| panic!("缺 {needle} ✓ —— 结构断言前提不成立 ✗"));
    let end = src[at..]
        .find("\n    }")
        .map(|e| at + e)
        .unwrap_or(src.len());
    src[at..end].to_string()
}

#[test]
fn workspace_shell_collapse_and_restore_are_wired() {
    let sess = include_str!("ui/app_session.rs");
    let panel = include_str!("ui/app_panel.rs");
    let widgets = include_str!("ui/widgets.rs");
    let grid = include_str!("ui/grid_panel.rs");
    let conn = include_str!("ui/app_connect.rs");
    let game = include_str!("ui/settings_game.rs");
    // ① 统一壳收束入口：单函数由状态计算三层带可见性（幂等，R2 无不可逆状态）。
    let sync_fn = g1_fn_body(panel, "fn sync_shell_chrome");
    assert!(
        sync_fn.contains("self.page.get() == PAGE_WATCH || self.page.get() == PAGE_GRID"),
        "壳收束未覆盖 watch/grid 工作区页 ✓"
    );
    assert!(
        sync_fn.contains("header.set_visible")
            && sync_fn.contains("set_rail_visible")
            && sync_fn.contains("status_bar.set_visible"),
        "壳收束未同时管理三层带（HeaderBar + 图标轨 + 状态栏）✓"
    );
    // ② 观看页进入路径：收壳接线恰好一次。
    assert_eq!(
        g1_fn_body(sess, "fn enter_watch_page")
            .matches("sync_shell_chrome")
            .count(),
        1,
        "enter_watch_page 收壳接线应恰好一次 ✓"
    );
    // ③ 网格页进入路径：收壳接线恰好一次。
    assert_eq!(
        g1_fn_body(grid, "fn show_grid_page")
            .matches("sync_shell_chrome")
            .count(),
        1,
        "show_grid_page 收壳接线应恰好一次 ✓"
    );
    // ④ 列表页恢复：switch_nav_page 接线恰好一次（恢复 = 同一入口，状态驱动）。
    assert_eq!(
        g1_fn_body(sess, "fn switch_nav_page")
            .matches("sync_shell_chrome")
            .count(),
        1,
        "switch_nav_page 列表页恢复接线应恰好一次 ✓"
    );
    // ⑤ 其余回列表页路径（停会话 / 连接失败 / 游戏模式退出）同样接线。
    assert!(
        g1_fn_body(sess, "fn stop_session").contains("sync_shell_chrome"),
        "stop_session 回首页未还原三层带 ✓"
    );
    assert!(
        g1_fn_body(conn, "fn on_failed").contains("sync_shell_chrome"),
        "on_failed 回首页未还原三层带 ✓"
    );
    assert!(
        game.contains("sync_shell_chrome"),
        "游戏模式退出回首页未还原三层带 ✓"
    );
    // ⑥ 沉浸态逻辑未被破坏：set_immersive 三层带交 sync 单点（不得残留直接
    // header/status_bar set_visible）；浮动退出条与 F11/消息泵退出路径仍在位。
    let imm_fn = g1_fn_body(panel, "fn set_immersive");
    assert!(
        imm_fn.contains("sync_shell_chrome") && !imm_fn.contains("header.set_visible"),
        "set_immersive 未把三层带交 sync_shell_chrome 单点 ✓ —— 沉浸退出路径断裂 ✗"
    );
    assert!(
        imm_fn.contains("immersive_hint.set_visible(immersive)"),
        "沉浸态浮动退出条丢失 ✓ —— 鼠标用户无沉浸退出路径 ✗"
    );
    let build = include_str!("ui/app_build.rs");
    assert!(
        build.contains("set_immersive(ImmersiveMode::Windowed)"),
        "消息泵「离页复位沉浸」兜底丢失 ✓"
    );
    let wp = include_str!("ui/watch_panel.rs");
    assert!(
        wp.contains("set_immersive(ImmersiveMode::Windowed)"),
        "观看页 overlay gear/退出条沉浸退出接线丢失 ✓"
    );
    // ⑦ 图标轨按名定位（App 不持轨字段，app_build 零改动）；fail-open 保持可见。
    assert!(
        widgets.contains("RAIL_WIDGET_NAME") && widgets.contains("fn set_rail_visible"),
        "图标轨缺名锚点或显隐 helper ✓"
    );
    // ⑧ 禁止死胡同：网格页页头有常驻列表页出口（gear，复用既有词条键）。
    assert!(
        grid.contains("emblem-system-symbolic") && grid.contains("tip.stream_settings"),
        "网格页缺常驻列表页出口 ✓ —— 壳收束后成死胡同 ✗"
    );
    // ⑨ 日志面板高度上限收窄至 G1 算式值：204 = 760 − 24 − 70%×760（L1 预算）。
    let ui = include_str!("ui.rs");
    assert!(
        ui.contains("const LOG_HEIGHT_MAX: i32 = 204"),
        "日志面板高度上限未收窄至 G1 算式值（204）✓"
    );
    // ⑩ 下限单源：app_build 的 min_content_height 用 LOG_HEIGHT_MIN 常量（去魔数）。
    assert!(
        build.contains("set_min_content_height(LOG_HEIGHT_MIN)"),
        "日志面板最小高度未走 LOG_HEIGHT_MIN 常量 ✓"
    );
}

/// 治理 wave G2（割裂源②）：页头带治理——工作区四页 22px 大标题 + 副标题
/// 两行页头退役，降为单行 16px medium 标题并入工具行（≤40px，L2 契约）。
/// 红线口径：副标题 locale 键只删调用不删键；设置页页头 = G4 范围本波不动；
/// 观看页 overlay 制（审计判 L2 合规）本波不动。G1 断言见上测，本测试不删不改。
#[test]
fn page_header_band_governance_is_wired() {
    let widgets = include_str!("ui/widgets.rs");
    // ① 降格单点：page_header 只收标题参、用紧凑标题类；旧两行结构（page-title
    // 大标题 + page-subtitle）在共用件零残留。
    assert!(
        widgets.contains("fn page_header(app: &AppRef, title_key: &'static str) -> Label")
            && widgets.contains("set_css_classes(&[\"page-head-title\"])")
            && !widgets.contains("set_css_classes(&[\"page-title\"])")
            && !widgets.contains("set_css_classes(&[\"page-subtitle\"])"),
        "page_header 未降格为单行紧凑标题（L2）✓"
    );
    // ② 工作区四页：全部切单参调用；旧副标题键零引用（只删调用）。
    let conn = include_str!("ui/connect_panel.rs");
    assert!(
        conn.contains("page_header(app, \"conn.title\")") && !conn.contains("conn.subtitle"),
        "首页页头带未并入工具行 ✓"
    );
    let host = include_str!("ui/host_panel.rs");
    assert!(
        host.contains("page_header(app, \"host.title\")") && !host.contains("host.subtitle"),
        "主机页页头带未并入工具行 ✓"
    );
    let apps = include_str!("ui/apps_panel.rs");
    assert!(
        apps.contains("page_header(app, \"apps.title\")") && !apps.contains("apps.subtitle"),
        "应用页页头带未并入工具行 ✓"
    );
    let grid = include_str!("ui/grid_panel.rs");
    assert!(
        grid.contains("page_header(app, \"grid.title\")") && !grid.contains("grid.subtitle"),
        "网格页页头带未并入工具行 ✓"
    );
    // ③ 并带结构（标题与既有控件同排）：首页标题 + 发现状态同 head 行；
    // 网格页标题 + 主机名同 head 行。
    assert!(
        conn.contains("head.append(&page_header")
            && conn.contains("head.append(&app.ra_disc_status)"),
        "首页发现状态未与标题同排 ✓"
    );
    assert!(
        grid.contains("head.append(&page_header")
            && grid.contains("head.append(&app.grid_host)"),
        "网格页主机名未与标题同排 ✓"
    );
    // ④ 样式源：16px medium 紧凑类在位；22px 大标题样式仅设置页保留（G4 范围）。
    let wp = include_str!("ui/watch_panel.rs");
    assert!(
        wp.contains(".page-head-title { font-size: 16px; font-weight: 500;"),
        "紧凑页标题样式（16px medium）缺失 ✓"
    );
    assert!(
        wp.contains(".page-title { font-size: 22px;"),
        "设置页 22px 大标题样式被误删（G4 范围）✓"
    );
    let sh = include_str!("ui/settings_header.rs");
    // G2 占位断言（原「设置页页头本波不动」）按其「G4 范围」标注同步为 G4 单行
    // 状态；设置页头完整断言见下方 G4 测试。
    assert!(
        sh.contains("head.append(&page_header(app, \"set.title\")")
            && !sh.contains("set.subtitle"),
        "设置页页头未完成 G4 单行化（标题走共享 page_header + 副标题调用退役、键保留）✓"
    );
    // ⑤ 红线：副标题 locale 键只删调用不删键（双表仍在）。
    let zh = include_str!("../locales/zh-CN.json");
    let en = include_str!("../locales/en.json");
    for key in [
        "conn.subtitle",
        "host.subtitle",
        "apps.subtitle",
        "grid.subtitle",
    ] {
        assert!(
            zh.contains(&format!("\"{key}\"")) && en.contains(&format!("\"{key}\"")),
            "副标题键被误删（红线：只删调用不删键）{key} ✓"
        );
    }
}

/// 治理 wave G3（割裂源④⑥）：边框减密 + 一次性 CSS 迁入主题。④磁贴/行/卡片/
/// entry/frame 去常驻边框——默认无框；hover/focus/selected 状态反馈保留（R2
/// 状态可辨性：选中态保留 accent 描边）。⑥页面级取色类（.app-grid-brick/
/// .app-tile-fb 等）迁入 theme.rs build_css 按板物化，ensure_*_css + INSTALLED
/// 门零残留（换主题后全页面零残留）。G1/G2 断言不删不改（见上两测）。
#[test]
fn border_density_reduction_and_css_migration_are_wired() {
    let theme = include_str!("theme.rs");
    let wp = include_str!("ui/watch_panel.rs");
    let gp = include_str!("ui/grid_panel.rs");
    let ap = include_str!("ui/apps_panel.rs");
    // ① 一次性 CSS 零残留：ensure_*_css 与 INSTALLED 门在面板文件全退役。
    assert!(
        !gp.contains("ensure_grid_css") && !gp.contains("INSTALLED"),
        "grid_panel 一次性 CSS 残留 ✗ —— 必须迁入 theme.rs build_css（G3 源⑥）"
    );
    assert!(
        !ap.contains("ensure_apps_tile_css") && !ap.contains("INSTALLED"),
        "apps_panel 一次性 CSS 残留 ✗ —— 必须迁入 theme.rs build_css（G3 源⑥）"
    );
    // ② 主题自有类在位：页面级取色类在 build_css（两板按 brand_200/text_1
    //    物化，迁移现有色值、不创色板新值）。
    for needle in [
        ".app-grid-brick {{ background-color: {brand_200};",
        ".app-grid-letter {{ color: {text_1};",
        ".app-grid-icon {{ color: {text_1};",
        ".app-tile-fb {{ background-color: {brand_200}; color: {text_1};",
    ] {
        assert!(
            theme.contains(needle),
            "theme.rs build_css 缺迁入类规则 {needle} ✓ —— G3 源⑥迁移不完整"
        );
    }
    // ③ 静态版式层承接圆角/字号（原一次性 CSS 的版式声明迁移，色值零）。
    assert!(
        wp.contains(".app-grid-brick { border-radius: 14px;")
            && wp.contains(".app-grid-letter { font-size: 36px; font-weight: 700;")
            && wp.contains(".app-tile-fb { border-radius: 10px; font-size: 20px; font-weight: 700;")
            && wp.contains(".app-art { border-radius: 10px; }"),
        "watch_panel 静态层缺应用砖版式类（圆角/字号迁移不完整）✓"
    );
    // ④ 常驻边框退役：磁贴/行 2px 预留、卡片/entry/frame 常驻描边不得残留。
    assert!(
        !theme.contains("border: 2px solid transparent") && !wp.contains("border-width: 2px"),
        "磁贴/行 2px 常驻边框残留 ✗（G3 源④）"
    );
    assert!(
        theme.contains(".section-card {{ background-color: {surface_2}; }}")
            && theme.contains(".guide-card {{ background-color: {surface_3}; }}")
            && theme.contains(".pair-card {{ background-color: {surface_2}; }}")
            && theme.contains("entry {{ background-color: {surface_2}; color: {text_1}; border-color: transparent;")
            && theme.contains("frame > border {{ border-color: transparent;"),
        "卡片/entry/frame 常驻边框未退役（应改 surface 层对比+间距分层）✗"
    );
    assert!(
        wp.contains(".section-card { border-radius: 14px; padding: 16px 20px; }")
            && wp.contains(".guide-card { padding: 20px 24px; border-radius: 14px; }")
            && wp.contains(".pair-card { border-radius: 16px; padding: 20px 24px; }")
            && wp.contains(".host-tile { border-radius: 14px; padding: 12px 16px;")
            && wp.contains(".host-row { border-radius: 10px; padding: 5px 12px; min-height: 34px;"),
        "watch_panel 静态层磁贴/行/卡片仍带常驻边框宽度 ✗（G3 源④）"
    );
    // ⑤ hover/focus/selected 状态边框接线（R2 状态可辨性：不得丢失可见反馈）。
    assert!(
        theme.contains(".host-tile:hover {{ background-color: {surface_3}; border: 1px solid {border_strong};")
            && theme.contains("flowboxchild:selected .host-tile {{ background-color: {surface_3}; border: 1px solid {accent};")
            && theme.contains(".host-row {{ background-color: {surface_2}; border-color: transparent;")
            && theme.contains(".host-row:hover {{ background-color: {surface_3};")
            && theme.contains("entry:focus-within {{ border-color: {accent};"),
        "磁贴/行/entry 状态边框接线缺失（R2：hover/focus/selected 可见反馈）✗"
    );
}

/// 治理 wave G4（最后一环，割裂源⑤⑦）：设置页双带单行化 + 首页孤儿控件
/// 归位/去重/扁平化。L1-L4 契约：设置页 chrome 收敛为单一 ≤40px 页头行
/// （标题 + 四页签 + 保存 + 诊断）；首页无容器漂浮孤儿件、空状态文案唯一、
/// 嵌套滚动扁平化且滚动能力零回归。G1/G2/G3 断言不删不改（见上三测；G2 的
/// 设置页头占位断言按其「G4 范围」标注同步为 G4 状态）。
#[test]
fn settings_single_head_and_home_orphan_cleanup_are_wired() {
    let sh = include_str!("ui/settings_header.rs");
    let st = include_str!("ui/settings_tabs.rs");
    let sp = include_str!("ui/settings_page.rs");
    let cp = include_str!("ui/connect_panel.rs");
    let dp = include_str!("ui/devices_panel.rs");
    let wp = include_str!("ui/watch_panel.rs");
    // ① 设置页 = 单 head 行装配：标题 + 页签 + 诊断 + 保存同在 head 行。
    assert!(
        sh.contains("head.append(&page_header(app, \"set.title\")")
            && sh.contains("head.append(tab_bar)")
            && sh.contains("head.append(&diag_btn)")
            && sh.contains("head.append(&save)"),
        "设置页单行页头装配不全（标题/页签/诊断/保存须同 head 行）✓"
    );
    // ② 诊断入口恰一次（diag-removal 成果零回退）：全 ui 目录扫描，唯一创建点。
    let ui_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("ui");
    let mut diag_hits = 0usize;
    for e in std::fs::read_dir(&ui_dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with(".rs") {
            let src = std::fs::read_to_string(e.path()).unwrap();
            diag_hits += src.matches("diag_open_btn").count();
        }
    }
    assert_eq!(diag_hits, 1, "diag_open_btn 须恰一次 ✓ —— 诊断入口唯一");
    // ③ 独立页签行零残留：页签栏不带带样式（下边距带退役），页容器不再裸挂
    // 页签栏（tab_bar 由 sec_header 重 parent 入 head 行）。
    assert!(
        !st.contains("seg-bar") && !sp.contains("outer.append(&tab_bar)"),
        "独立页签带残留 ✗ —— G4 单行化未达成"
    );
    // ④ 旧双带结构退役：页头无「标题 + 副标题」竖列；副标题键只删调用不删键。
    assert!(
        !sh.contains("page-subtitle") && !sh.contains("head_col"),
        "旧「标题 + 副标题」两行页头残留 ✗"
    );
    let zh = include_str!("../locales/zh-CN.json");
    let en = include_str!("../locales/en.json");
    assert!(
        zh.contains("\"set.subtitle\"") && en.contains("\"set.subtitle\""),
        "set.subtitle 键被误删（红线：只删调用不删键）✓"
    );
    // ⑤ 保存/诊断减重接线：紧凑档 .head-btn（仅版式零色值）+ accent 主按钮档保留。
    // v0.17.2 缺陷波 F3②：垂直 padding 4→2px（行高收敛 ≤40px，min-height 32 红线保留）。
    assert!(
        sh.contains("set_css_classes(&[\"suggested-action\", \"head-btn\"])")
            && sh.contains("set_css_classes(&[\"flat\", \"head-btn\"])")
            && wp.contains(".head-btn { padding: 2px 12px; min-height: 32px; }"),
        "设置页按钮减重接线不全（.head-btn 紧凑档 + 色档分工）✓"
    );
    // ⑥ 首页孤儿归位：音频开关并入页头行（与刷新/视图分段同排）。
    assert!(
        cp.contains("head.append(&app.client_audio)"),
        "首页音频开关未并入页头行 ✓ —— 容器漂浮孤儿未归位"
    );
    // ⑦ 首页内容容器：视图栈 + 空提示 + 错误行同容器（孤儿归位）。
    assert!(
        cp.contains("home_content")
            && cp.contains("content.append(&view_stack)")
            && cp.contains("content.append(&app.conn_empty_hint)")
            && cp.contains("content.append(&app.client_error)"),
        "首页空提示/错误行未归位内容容器 ✓"
    );
    // ⑧ 空状态去重：右上状态行空态不再重复（保留底部完整版唯一）。
    assert!(
        dp.contains("disc_text == tr!(\"discovery.none\")") && cp.contains("empty.devices"),
        "空状态文案右上重复未去重 ✓ —— 保留底部完整版（conn_empty_hint）"
    );
    // ⑨ 嵌套滚动扁平化：视图栈不再带内层 ScrolledWindow（外层页级滚动已提供）。
    assert!(
        !cp.contains("grid_scroll"),
        "首页视图栈内层 ScrolledWindow 残留 ✗ —— 嵌套滚动未扁平化"
    );
    // ⑩ R2 扁平化不丢滚动能力：页级滚动容器仍在位（home_bg_root = 滚动根）。
    assert!(
        cp.contains("ScrolledWindow::new()") && cp.contains("home_bg_root"),
        "首页页级滚动容器缺失 ✓ —— 扁平化丢滚动能力"
    );
}

/// v0.17.2 缺陷波 F3：首页空态居中 + 设置页头按钮行 ≤40px 的结构断言。
#[test]
fn v0172_f3_empty_hint_centered_and_head_buttons_within_40() {
    let cp = include_str!("ui/connect_panel.rs");
    let sh = include_str!("ui/settings_header.rs");
    let wp = include_str!("ui/watch_panel.rs");
    // ① 首页空态提示：内容区视觉居中（vexpand 承接剩余高度 + valign 居中），
    // 不再贴底悬空；有候选时本行隐藏，零影响。
    assert!(
        cp.contains("app.conn_empty_hint.set_valign(Align::Center)")
            && cp.contains("app.conn_empty_hint.set_vexpand(true)"),
        "首页空态提示未居中（vexpand + valign Center）✗ —— 贴底悬空回退"
    );
    // ② 设置页头按钮行 ≤40px：.head-btn 垂直 padding 2px（min-height 32 红线保留）；
    // 页签栏经 .settings-head-tabs 标记同档收敛（settings_header 装配 + watch_panel 版式层）。
    assert!(
        wp.contains(".head-btn { padding: 2px 12px; min-height: 32px; }")
            && wp.contains(".settings-head-tabs .seg-btn { padding: 2px 12px; }")
            && sh.contains("tab_bar.add_css_class(\"settings-head-tabs\")"),
        "设置页头按钮行收敛不全（.head-btn 2px + 页签同档 + 装配标记）✗"
    );
    // ②-b min-height ≥32 触控红线在 .head-btn 档不被破坏。
    let head_btn_line = wp
        .lines()
        .find(|l| l.contains(".head-btn {"))
        .unwrap_or_default()
        .to_string();
    assert!(
        head_btn_line.contains("min-height: 32px"),
        ".head-btn min-height 32px 触控红线被破 ✗"
    );
}
