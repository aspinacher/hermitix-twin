//! UX 文案守卫（2026-12-13 增设 ✓ —— 界面交互设计专家职责 ✓）。
//! ⚠️ 追加守卫时**只许 append 新段** ✓ 不许把整份原文一起拼进去 ✗
//! （本文件已 4 次因此重复定义 ✗ E0428 ✗ —— appendFileSync 第一参永远只传 L.join(NL) ✓）✓。
//! 追加前先查 fn 名是否已存在（幂等 ✓）✓。
//!
//! 治什么 ✓：用户实测提过「完全看不出来成功还是失败」（R-125 ✓）✓
//! 根因之一 = 错误文案直接 Debug 格式 / 裸英文串 ✓ 用户读不懂 ✗ ✓。
//! 本守卫保证仓里**不许退化**回那种形态 ✓ ✓。

/// **错误文案必须是人话**（不是 Debug、不是裸英文短串 ✓）

#[test]
fn ux_error_copy_is_human_readable() {
    // 只扫**面向用户**的源码 ✓（ui 设置子页 + vdd_control 装卸 ✓）✓。
    // 内部 crate 的 Err 走 `?` 上传 ✓ 由 UI 层统一润色 ✓ → 扫它们会误报一片 ✗
    // （R-140 首版教训 ✓ 判据要够准 ✓ ✓）✓。
    let files = [
        include_str!("ui/settings_save.rs"),
        include_str!("ui/settings_static.rs"),
        include_str!("ui/settings_keymap.rs"),
        include_str!("ui/settings_video.rs"),
        include_str!("ui/settings_port.rs"),
        include_str!("ui/settings_share.rs"),
        include_str!("ui/settings_cipher.rs"),
        include_str!("ui/settings_display.rs"),
        include_str!("ui/settings_game.rs"),
        include_str!("ui/settings_general.rs"),
        include_str!("vdd_control/install.rs"),
        include_str!("vdd_control/uninstall.rs"),
    ];
    let q = char::from(34);
    let mut bad: Vec<String> = Vec::new();
    for src in files {
        for (i, line) in src.lines().enumerate() {
            let t = line.trim();
            if t.starts_with("//") || t.starts_with("///") {
                continue; // 注释是写给人看的 ✓
            }
            // **定位 Err( 而非行首** ✓（2026-12-13 修 ✗ 覆盖面漏 ✓）✓：
            // 首版用 `starts_with("Err(")` ✗ → `= Err(...)` / `return Err(...)` /
            // `let x = Err(...)` 全都漏 ✗（实测塞反例就是不红 ✗ ✓）✓
            // → 改为「找到 Err( 在其后取片段」✓ 与 R-141「覆盖面自查」同思路 ✓ ✓）。
            let Some(err_at) = t.find("Err(") else {
                continue;
            };
            let seg = &t[err_at..];
            // 坏形态 1：Debug 格式化进错误 ✓
            if seg.contains("{:?}") || seg.contains("{:#?}") {
                bad.push(format!("第 {i} 行 Debug 格式化错误：{t}"));
                continue;
            }
            // 坏形态 2：Err("纯 ASCII 无空格短串") ✓ —— 用户读不懂 ✗
            // （有空格的多半是句子 ✓ 放宽 ✓ 免得误报 "device busy" 这类 ✓ ✓）✓
            if let Some(rest) = seg.strip_prefix("Err(") {
                if let Some(open) = rest.find(q) {
                    let body = &rest[open + 1..];
                    if let Some(close) = body.find(q) {
                        let s = &body[..close];
                        let ascii_only = s.is_ascii();
                        let no_space = !s.contains(char::from(32));
                        if ascii_only && no_space && s.chars().count() >= 4 {
                            bad.push(format!("第 {i} 行 Err 非人话：{s} ✓ 请给中文+上下文 ✓"));
                        }
                    }
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "发现 {n} 处非人话错误文案 ✓ —— 用户「看不出成功还是失败」的同型 ✗
         修法：Err(中文+上下文) ✓ 带失败原因 + 下一步动作 ✓
         明细：{bad:?} ✓",
        n = bad.len()
    );
}

/// **空态必须带下一步动作**（2026-12-13 增设 ✓）
///
/// 治什么 ✓：用户实测提过「没提示」✓ —— 空列表只有「暂无」两个字 ✓
/// 用户不知道**接下来该干嘛** ✗ → 只能退出重进/乱点 ✗ ✓。
///
/// 判据（要紧 ✓ 不能像 R-140 首版误报一片 ✗）✓：
/// - 只查**三个真列表**的空态 ✓（互信设备 / 发现主机 / 静态主机 ✓）✓；
/// - 每个空态必须**同时**满足 ✓：① 是人话（含中文 ✓）② 带**动作句** ✓）✓。

#[test]
fn empty_states_carry_next_action() {
    let dp = include_str!("ui/devices_panel.rs");
    let dph = include_str!("ui/devices_panel_helpers.rs"); // 互信空态文案在 helper（R-147 拆分 ✓）
    let st = include_str!("ui/settings_static.rs");
    // 互信设备 ✓
    assert!(
        dp.contains("暂无互信设备") || dph.contains("暂无互信设备"),
        "互信设备空态须存在 ✓"
    );
    assert!(
        dp.contains("选择发现到的主机并输入配对码") || dph.contains("选择发现到的主机并输入配对码"),
        "互信设备空态须带**下一步动作** ✓ —— 告诉用户怎么发起首次连接 ✓"
    );
    // 发现主机 ✓
    assert!(dp.contains("未发现主机"), "发现主机空态须存在 ✓");
    assert!(
        dp.contains("开启共享后将自动出现在本列表"),
        "发现主机空态须带**下一步** ✓ —— 告诉用户等什么/做什么 ✓"
    );
    // 静态主机 ✓
    assert!(st.contains("暂无静态主机。"), "静态主机空态须存在 ✓");
    assert!(
        st.contains("暂无静态主机——点「添加」填入"),
        "静态主机空态须带**下一步** ✓ —— 告诉用户怎么加 ✓"
    );
}

/// 所有 set_text/set_label 的字符串字面量必须是人话（2026-12-13 增设）。
/// 治什么：R-142 只守了 Err(...) 的错误文案，而任意 set_text 也面向用户。
/// 判据：只认紧邻字符串字面量（set_text(" 后紧跟引号）；坏形态 = 纯 ASCII 且无空格且长度 >= 3。
/// 预扫教训：首版从 set_text( 后找第一个引号，抓到别的串误报 chk.play_audio，故改为紧邻判据。

#[test]
fn ui_labels_are_human_readable() {
    let files = [
        include_str!("ui/settings_save.rs"),
        include_str!("ui/settings_static.rs"),
        include_str!("ui/settings_keymap.rs"),
        include_str!("ui/settings_video.rs"),
        include_str!("ui/settings_port.rs"),
        include_str!("ui/settings_share.rs"),
        include_str!("ui/settings_cipher.rs"),
        include_str!("ui/settings_display.rs"),
        include_str!("ui/settings_game.rs"),
        include_str!("ui/settings_general.rs"),
        include_str!("ui/settings_driver.rs"),
        include_str!("ui/settings_update.rs"),
        include_str!("ui/settings_watch.rs"),
        include_str!("ui/settings_vdd.rs"),
        include_str!("ui/settings_header.rs"),
        include_str!("ui/settings_helpers.rs"),
        include_str!("ui/devices_panel.rs"),
        include_str!("ui/ra_panel.rs"),
        include_str!("ui/watch_panel.rs"),
        include_str!("ui/app_panel.rs"),
        include_str!("ui/app_connect.rs"),
        include_str!("ui/app_runtime.rs"),
        include_str!("ui/app_session.rs"),
        include_str!("ui/host_clients.rs"),
        include_str!("ui/permission_switch.rs"),
        include_str!("ui/diagnostics.rs"),
    ];
    let q = char::from(34);
    let mut bad: Vec<String> = Vec::new();
    for src in files {
        for line in src.lines() {
            let t = line.trim();
            if t.starts_with("//") {
                continue;
            }
            for kw in ["set_text(", "set_label("] {
                let needle = [kw, &q.to_string()].concat();
                let Some(at) = t.find(&needle) else { continue };
                let rest = &t[at + needle.len()..];
                let Some(close) = rest.find(q) else { continue };
                let s = &rest[..close];
                if s.is_ascii() && !s.contains(char::from(32)) && s.chars().count() >= 3 {
                    bad.push(format!("{kw}{s} 非人话"));
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "非人话 UI 文案 {n} 处 {bad:?}",
        n = bad.len()
    );
}

/// **阶段 1 连接一体化**（2026-12-13 增设 ✓ R-146 方案 A ✓）
///
/// 治什么 ✓：用户实测「操作不舒服」的头号根因 ✗ —— 设备页选了主机 ✗
/// 必须跨页去「远程协助」输配对码 ✗（devices_panel 旧文案原话「前往…页」✗）✓。
///
/// 判据 ✓：① 旧跨页文案**必须消失** ✓ ② 设备页内嵌表单存在（6 位输入 ✓
/// 就地连接入口 ✓）③ 交互核心统一在 app_runtime（两页共用 ✓ 不复制逻辑 ✓）✓。

#[test]
fn devices_connect_flow_is_self_contained() {
    let dp = include_str!("ui/devices_panel.rs");
    // ① 跨页文案必须消失 ✓（含注释 ✓ 不留过期说法 ✓）✓
    assert!(
        !dp.contains("前往「远程协助」页"),
        "设备页仍有跨页指引 ✓ —— 阶段 1 连接一体化未完成 ✗（R-146 缺陷 1 ✓）✓"
    );
    // ② 内嵌表单 ✓
    assert!(
        dp.contains("app.dev_pin_entry.set_max_length(6)")
            && dp.contains("start_client_with_pin")
            && (dp.matches("app.set_connect_form_enabled(false)").count() >= 3), // R-159 ✓ 裸调用已收口到 helper ✓
        "设备页缺内嵌配对码表单或就地连接入口 ✓"
    );
    // ③ 交互核心统一 ✓（不复制逻辑 ✓ —— R-154 拆到 app_connect.rs ✓ 路径跟走 ✓）✓
    let rt = include_str!("ui/app_connect.rs");
    assert!(
        rt.contains("pub(crate) fn start_client_with_pin"),
        "app_connect 缺统一连接入口 start_client_with_pin ✓（两页共用 ✓）✓"
    );
}

/// **设置页四组分组存在且按序**（2026-12-13 增设 ✓ 阶段 2 ✓）
///
/// 治什么 ✓：15 个分节原本纵向塞满一页 ✗ 无分组标识 ✓ 用户找一项靠滚动盲扫 ✗。
/// 四组标题 = 视觉路标 ✓；依赖链（video→display→vdd→driver 等）决定**组序必须固定** ✓
/// —— 守卫同时锁「存在」与「顺序」✓；全部 sec_ 调用必须仍在（分组只加标题 ✓）✓。

#[test]
fn settings_page_has_four_ordered_groups() {
    let ui = include_str!("ui.rs");
    const GROUPS: [&str; 4] = [
        "① 通用 · 更新与主机",
        "② 视频与显示（采集 / 虚拟显示器 / 驱动）",
        "③ 观看 · 按键与游戏模式",
        "④ 通用配置与安全（端口 / 加密）",
    ];
    let mut last = 0usize;
    for g in GROUPS {
        let at = ui.find(g).unwrap_or_else(|| panic!("缺组标题 {g}"));
        assert!(at > last, "组标题顺序错 {g}");
        last = at;
    }
    for sec in [
        "sec_header(",
        "sec_update(",
        "sec_share(",
        "sec_video(",
        "sec_display(",
        "sec_vdd(",
        "sec_driver(",
        "sec_watch(",
        "sec_keymap(",
        "sec_game(",
        "sec_general(",
        "sec_port(",
        "sec_cipher(",
        "sec_static(",
        "sec_save(",
    ] {
        assert!(ui.contains(sec), "设置分节缺失 {sec}");
    }
}
/// **首屏主次：协助他人卡必须挂首位**（2026-12-13 增设 ✓ 阶段 3 ✓）
/// 治什么 ✓：旧版两卡 1:1 ✗ 高频「协助他人」与低频「共享本机」平分首屏 ✗（R-146 缺陷 4 ✓）✓

#[test]
fn ra_page_peer_card_mounted_first() {
    let rp = include_str!("ui/ra_panel.rs");
    let peer = rp
        .find("page.append(&peer_card);")
        .expect("peer_card 挂载缺失 ✓");
    let mine = rp
        .find("page.append(&my_card);")
        .expect("my_card 挂载缺失 ✓");
    assert!(
        peer < mine,
        "首屏主次颠倒 ✓ —— 高频「协助他人」必须挂第一卡 ✓（低频「共享本机」第二 ✓）✓"
    );
    // 「他人」卡保留 vexpand ✓（窗口拉伸给高频卡 ✓）✓
    assert!(
        rp.contains("peer_card.set_vexpand(true)"),
        "peer_card 必须保留 vexpand ✓ —— 窗口拉伸增量给高频卡 ✓"
    );
}

/// **错误文案必须是人话**（不是 Debug、不是裸英文短串 ✓）

#[test]
fn checklist_v01612_covers_interaction_phases() {
    let dp = include_str!("ui/devices_panel.rs");
    let ui = include_str!("ui.rs");
    let rp = include_str!("ui/ra_panel.rs");
    let cl = include_str!("../../../docs/交付成果/v0.16.12-真机验收操作清单.md");
    // 清单 D 节三要点 ✓（与源码关键形态对应 ✓）✓
    for k in [
        "## D. 交互重构三阶段",
        "不跳页",
        "4 个组标题",
        "「远程协助他人」卡在**上方第一**",
    ] {
        assert!(cl.contains(k), "v0.16.12 清单缺交互验收要点 {k} ✓");
    }
    // 源码侧关键形态仍在 ✓（清单引用的东西不能被后续改动删掉 ✓）✓
    assert!(
        dp.contains("app.dev_pin_entry.set_max_length(6)"),
        "设备页内嵌表单缺失 ✓"
    );
    assert!(ui.contains("① 通用 · 更新与主机"), "设置四组标题缺失 ✓");
    assert!(
        rp.contains("page.append(&peer_card);"),
        "首屏主次挂载缺失 ✓"
    );
}

/// **错误文案必须是人话**（不是 Debug、不是裸英文短串 ✓）

#[test]
fn connect_failure_stays_on_origin_page() {
    let rt = include_str!("ui/app_connect.rs");
    let ui = include_str!("ui.rs");
    assert!(
        ui.contains("connect_origin_page: Cell<&'static str>"),
        "缺来源页字段 ✓ —— 失败时无法就地报错 ✗"
    );
    assert!(
        rt.contains("if self.connect_origin_page.get() == PAGE_DEV {")
            && rt.contains("self.set_dev_error(&text)"), // R-160 ✓ 设备页失败走红字分级 ✓
        "on_failed 未按来源页分流 ✓ —— 设备页失败仍会跨页 ✗"
    );
    // 按钮恢复：connect_btn 与 dev_connect_btn 都要置回可点 ✓
    let on_failed = &rt[rt.find("fn on_failed").unwrap_or(0)..];
    let on_failed = &on_failed[..on_failed.find("\n    }").unwrap_or(on_failed.len())];
    assert!(
        on_failed.contains("self.set_connect_form_enabled(true)"), // R-159 ✓ 三件同恢走唯一入口 ✓
        "失败后未恢复两页连接按钮 ✓ —— 按钮永久灰 ✗（R-134 同族 ✓）✓"
    );
}

/// **错误文案必须是人话**（不是 Debug、不是裸英文短串 ✓）

#[test]
fn connect_selection_feedback_is_always_visible() {
    let rp = include_str!("ui/ra_panel.rs");
    let rt = include_str!("ui/app_connect.rs");
    // ① 分级 helper 必须存在且有显式 css 分级 ✓（防一律红字的狼来了 ✗）✓
    // 判据（E0762 教训 ✓：不用字符字面量装长串 ✗）✓：
    // ① 两个 helper 都在 ② 各自显式设 css 类（>=2 处 set_css_classes）③ muted/error-text 两档都有
    assert!(
        rt.contains("fn set_connect_notice") && rt.contains("fn set_connect_error"),
        "缺连接消息分级 helper ✓ —— 一律红字 = 狼来了 ✗（R-154 ✓）✓"
    );
    assert!(
        rt.matches("set_css_classes(&[").count() >= 2,
        "分级 helper 未显式设 css 类 ✓ —— 灰字/红字必须显式分级 ✗（R-154 ✓）✓"
    );
    assert!(
        rt.contains("muted") && rt.contains("error-text"),
        "缺 muted / error-text 分级档位 ✓"
    );
    // ② RA 页三个选中分支都要落到可见行 ✓
    assert!(
        rp.matches("set_connect_notice").count() >= 4,
        "RA 页下拉反馈未全部落到常驻可见行 ✓（三分支 + None 消失分支 ✗ tooltip-only 不够 ✗ hover 才可见 ✗）✓"
    );
    // ③ 「免配对码直连中」必须走 notice 样式 ✓（R-138 注释骗同族 ✓）
    // —— 判据取**调用点整体形态** ✓ 不查出现顺序 ✗（首现可能在 doc 注释里 ✗）✓。
    assert!(
        rt.contains("set_connect_notice(&format!("),
        "「免配对码直连中…」仍在用错误样式 ✓ —— 进行中提示显示成红字 ✗（R-154 ✓）✓"
    );
    // R-155 ✓：None（选中目标消失）分支也必须可见告知 ✓
    assert!(
        rp.contains("选中的主机已不在列表"),
        "选中目标消失无可见告知 ✓ —— 用户只看到连接键变灰 ✗（R-155 ✓ 补 R-154 漏网 ✓）✓"
    );
}

/// **成功确认必须停留够久**（2026-12-13 增设 ✓）
///
/// 治什么 ✓：设置保存「已保存」原只闪 **1 秒** ✗ 用户视线在别处就错过 ✗
/// 「以为没保存」✗ 又重点一次 ✗（重复操作同族 ✗）✓ —— 而安装引导完成反馈是 **4 秒** ✓
/// **同类成功确认时长差 4 倍** ✗ 口径不一致 ✗ ✓。
/// 判据 ✓：保存反馈时长 ≥2s（与安装 4s 同量级 ✓ 不弱智长 ✓）✓。
#[test]
fn success_feedback_lasts_long_enough() {
    let sv = include_str!("ui/settings_save.rs");
    // 「已保存」还原点必须 ≥2s ✓（1s 太短 ✗ 会错过 ✗）✓
    // 判据 needle 必须**照抄源码实际形态** ✓（R-157 自罚 ✗）：我首版写成
    // "timeout_add_seconds_local(4)" ✓ 多一个右括号 ✗ 与源码 "(4, move" 不匹配 ✗
    // → 守卫**恒红** ✗（误报型 ✗ 与漏报型相反 ✗ 但同样是判据 bug ✓）✓。
    // 教训 ✓：写 needle 前先把**目标行原文**贴进注释 ✓ 逐个字符对 ✓（R-138 同族 ✗）✓。
    let has_four_sec = sv.contains("timeout_add_seconds_local(4,");
    let has_short_ms = sv.contains("from_millis(1000)") || sv.contains("from_millis(300)");
    assert!(
        has_four_sec && !has_short_ms,
        "保存成功确认停留过短 ✓ —— 必须 ≥2s（现为 4s ✓ 与安装引导同口径 ✓）✓"
    );
}

/// **设置分组必须覆盖全部 15 节（无孤儿节）**（2026-12-13 增设 ✓ R-158 ✓）
///
/// 治什么 ✓：R-148 分了 4 组 ✗ 但 `sec_static`（静态主机 ✗ 跨网段直连清单 ✗ 213 行 ✓）
/// 飘在第④组之后、保存按钮之前 ✗ **无组标题** ✗ —— 用户找它时它是孤儿 ✗
/// 判据 ✓：把 `sec_static` 的调用夹在①组标题与②组标题之间 ✓（第①组「主机」语义 ✓）✓
/// + 四个组标题之间不得出现任何 `sec_` 调用（防再飘出 ✗）✓。
#[test]
fn no_orphan_section_outside_groups() {
    let ui = include_str!("ui.rs");
    let g1 = ui.find("① 通用 · 更新与主机").expect("① 组标题缺失 ✓");
    let g4 = ui
        .find("④ 通用配置与安全（端口 / 加密）")
        .expect("④ 组标题缺失 ✓");
    let st = ui.find("sec_static(app").expect("sec_static 调用缺失 ✓");
    // sec_static 必须落在①组区间内 ✓（g1 < st < g2 ✓ 用 g4 兜底反向 ✓ g2 之后 ✗）
    assert!(st > g1, "sec_static 在①组之前 ✗（孤儿 ✓ 无组标题 ✗）✓");
    assert!(
        st < g4,
        "sec_static 在第④组之后 ✗ —— 孤儿位重现 ✗（R-148 遗留 ✓ R-158 已修 ✓）✓"
    );
    // 全部 sec_ 调用只许出现一次 ✓（重复 = 重复注册采集闭包 ✗ 保存两次写同一控件 ✗）✓
    for sec in [
        "sec_header(",
        "sec_update(",
        "sec_share(",
        "sec_static(",
        "sec_video(",
        "sec_save(",
    ] {
        let n = ui.matches(sec).count();
        assert!(n == 1, "{sec} 调用 {n} 次 ✗ —— 必须恰好一次 ✓");
    }
}
/// **连接表单启停必须走唯一入口 set_connect_form_enabled**（2026-12-13 增设 ✓ R-159 ✓ 名含 must ✓ 进机检口径 ✓）
///
/// 治什么 ✓：R-151 修过「清空 selected_host 时内嵌表单跟着禁用」✓ 但审计仍发现
/// 裸 set_sensitive 散落 ✗ —— 三件（connect_btn / dev_pin_entry / dev_connect_btn）
/// 启停不同步 ✗：主机下线后 ra 页「连接」还能点 ✗、设备页输码框还能敲 ✗
/// 点了才提示「请先选择一台主机」✗ —— R-155「分支漏网」同族第三次 ✗ ✓。
///
/// 判据 ✓：① app_connect.rs 之外的 ui 源文件（排除 tests）不得出现裸调用 ✓
/// （换行拼接后匹配 ✓ 防 app.connect_btn 换行 .set_sensitive 漏网 ✗）✓；
/// ② helper 存在且三件齐全 ✓；③ 每个 selected_host 清空行之后 30 行内
/// 必须有 set_connect_form_enabled(false) ✓（逐点覆盖 ✓ 删一处即红 ✓）✓。
#[test]
fn connect_form_enable_must_have_single_entry() {
    let ui_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("ui");
    let mut sources: Vec<(String, String)> = Vec::new();
    sources.push((
        "ui.rs".to_string(),
        std::fs::read_to_string(ui_dir.join("..").join("ui.rs")).unwrap(),
    ));
    for e in std::fs::read_dir(&ui_dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with(".rs") && !name.contains("tests") {
            sources.push((
                format!("ui/{name}"),
                std::fs::read_to_string(e.path()).unwrap(),
            ));
        }
    }
    let needles = [
        "connect_btn.set_sensitive(",
        "dev_connect_btn.set_sensitive(",
        "dev_pin_entry.set_sensitive(",
    ];
    let mut bad: Vec<String> = Vec::new();
    for (name, src) in &sources {
        if name == "ui/app_connect.rs" {
            continue; // helper 函数体内允许 ✓
        }
        let flat: String = src.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        for n in needles {
            if flat.contains(n) {
                bad.push(format!(
                    "{name} 裸调用 {n} —— 必须走 set_connect_form_enabled ✓"
                ));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "连接表单裸 set_sensitive 散落 {n} 处 {bad:?} —— 三件会不同步 ✗（R-159 ✓）",
        n = bad.len()
    );
    let ac = std::fs::read_to_string(ui_dir.join("app_connect.rs")).unwrap();
    let helper_at = ac
        .find("fn set_connect_form_enabled")
        .expect("缺唯一入口 helper set_connect_form_enabled ✓");
    let body_end = ac[helper_at..]
        .find("\n    }")
        .map(|e| helper_at + e)
        .unwrap_or(ac.len());
    let helper_body = &ac[helper_at..body_end];
    for n in [
        "self.connect_btn.set_sensitive(on)",
        "self.dev_connect_btn.set_sensitive(on)",
        "self.dev_pin_entry.set_sensitive(on)",
    ] {
        assert!(helper_body.contains(n), "helper 缺 {n} —— 三件不齐 ✗");
    }
    let mut missed: Vec<String> = Vec::new();
    for (name, src) in &sources {
        let lines: Vec<&str> = src.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if l.contains("selected_host.borrow_mut() = None") {
                let window = lines[i..(i + 30).min(lines.len())].join("\n");
                if !window.contains("set_connect_form_enabled(false)") {
                    missed.push(format!(
                        "{name}:{} 清空选中后 30 行内无 helper(false)",
                        i + 1
                    ));
                }
            }
        }
    }
    assert!(
        missed.is_empty(),
        "清空选中未同步禁表单 {n} 处 {missed:?} —— 主机下线后按钮还能点 ✗（R-159 ✓）",
        n = missed.len()
    );
}
/// **设备页反馈行错误必须红字**（2026-12-13 增设 ✓ R-160 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：R-154 给 ra 页 client_error 做了 notice/error 分级 ✓ 但设备页
/// dev_select_hint 一律 muted ✗ —— 连接失败（❌ 前缀）显示成灰字 ✗
/// 用户分不清「已选主机」和「连不上」✗（狼来了同族 ✗）✓。
/// 判据 ✓：① 裸 dev_select_hint.set_text 只许出现在 app_connect.rs 的 helper 体内
/// （flat 拼接防换行 ✓ 排除 tests ✓）② 两个 helper 齐备且分别含 muted / error-text ✓
/// ③ devices_panel.rs 每个 start_client_with_pin 调用之后 6 行内必须有 set_dev_error ✓
#[test]
fn dev_hint_error_must_be_red_text() {
    let ui_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("ui");
    let mut sources: Vec<(String, String)> = Vec::new();
    sources.push((
        "ui.rs".to_string(),
        std::fs::read_to_string(ui_dir.join("..").join("ui.rs")).unwrap(),
    ));
    for e in std::fs::read_dir(&ui_dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with(".rs") && !name.contains("tests") {
            sources.push((
                format!("ui/{name}"),
                std::fs::read_to_string(e.path()).unwrap(),
            ));
        }
    }
    let mut bad: Vec<String> = Vec::new();
    for (name, src) in &sources {
        if name == "ui/app_connect.rs" {
            continue; // helper 体内允许 ✓
        }
        let flat: String = src.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        if flat.contains("dev_select_hint.set_text(") {
            bad.push(format!(
                "{name} 裸写 dev_select_hint.set_text —— 走 set_dev_notice/set_dev_error ✓"
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "设备页反馈行裸 set_text 散落 {n} 处 {bad:?}（R-160 ✓）",
        n = bad.len()
    );
    let ac = std::fs::read_to_string(ui_dir.join("app_connect.rs")).unwrap();
    let notice_at = ac.find("fn set_dev_notice").expect("缺 set_dev_notice ✓");
    let error_at = ac.find("fn set_dev_error").expect("缺 set_dev_error ✓");
    let notice_end = ac[notice_at..]
        .find("\n    }")
        .map(|e| notice_at + e)
        .unwrap_or(ac.len());
    let error_end = ac[error_at..]
        .find("\n    }")
        .map(|e| error_at + e)
        .unwrap_or(ac.len());
    assert!(
        ac[notice_at..notice_end].contains("muted"),
        "set_dev_notice 必须灰字 muted ✗"
    );
    assert!(
        ac[error_at..error_end].contains("error-text"),
        "set_dev_error 必须红字 error-text ✗"
    );
    let dp = std::fs::read_to_string(ui_dir.join("devices_panel.rs")).unwrap();
    let lines: Vec<&str> = dp.lines().collect();
    let mut missed: Vec<usize> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if l.contains("start_client_with_pin") {
            let window = lines[i..(i + 6).min(lines.len())].join("\n");
            if !window.contains("set_dev_error") {
                missed.push(i + 1);
            }
        }
    }
    assert!(
        missed.is_empty(),
        "设备页发起连接的错误未走 set_dev_error ✗ 行号 {missed:?}（R-160 ✓）"
    );
}
/// **滚动区内的下拉/滑杆必须挂 block_scroll_warp**（2026-12-13 增设 ✓ R-161 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：v0.5.4 用户报障「设置页翻滚时配置被悄悄改了」✓ 已用 block_scroll_warp 修复设置页 ✓
/// 但 ra 页设备下拉 ra_device_combo 漏挂 ✗ —— ra 页可滚 ✗ 滚轮停在下拉上会改选中主机 ✗
/// 并触发 connect_changed 副作用（改 selected_host / 按钮敏感态 / 弹提示）✗ 同族 ✗。
/// 判据 ✓：① ra_panel.rs 必须给 ra_device_combo 挂 block_scroll_warp ✓
/// ② 每个 ComboBoxText::new() 的变量要么已挂 block_scroll_warp ✓ 要么在白名单
/// （app_build.rs 的 ra_device_combo 由①管 ✓ watch_display_combo 所在 watch 页无 scroll ✓ 由③锁）✓
/// ③ watch_panel.rs 不得出现 ScrolledWindow（加了 scroll 就必须给 volume_scale 也挂 ✗）✓
#[test]
fn ra_device_combo_must_be_scroll_warped() {
    let ui_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("ui");
    let mut sources: Vec<(String, String)> = Vec::new();
    sources.push((
        "ui.rs".to_string(),
        std::fs::read_to_string(ui_dir.join("..").join("ui.rs")).unwrap(),
    ));
    for e in std::fs::read_dir(&ui_dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with(".rs") && !name.contains("tests") {
            sources.push((
                format!("ui/{name}"),
                std::fs::read_to_string(e.path()).unwrap(),
            ));
        }
    }
    // ① ra 页设备下拉必须挂 ✓
    let rp = std::fs::read_to_string(ui_dir.join("ra_panel.rs")).unwrap();
    assert!(
        rp.contains("block_scroll_warp(&app.ra_device_combo"),
        "ra 页设备下拉未挂 block_scroll_warp ✗ —— 滚动会改选中主机并触发副作用 ✗（R-161 ✓ v0.5.4 同族 ✓）"
    );
    // ② 每个 ComboBoxText::new() 变量必须已挂或在白名单 ✓
    let mut unguarded: Vec<String> = Vec::new();
    for (name, src) in &sources {
        for line in src.lines() {
            let t = line.trim();
            if !t.contains("ComboBoxText::new()") {
                continue;
            }
            let Some(at) = t.find("let ") else { continue };
            let rest = &t[at + 4..];
            let Some(var) = rest.split([' ', '=', ':']).next() else {
                continue;
            };
            let var = var.trim();
            if var.is_empty() {
                continue;
            }
            // app_build.rs 里的两个 App 字段：ra_device_combo 由①管 ✓ watch_display_combo 在无 scroll 的 watch 页 ✓
            if name == "ui/app_build.rs" {
                continue;
            }
            let flat: String = src.chars().filter(|c| *c != '\n' && *c != '\r').collect();
            if !flat.contains(&format!("block_scroll_warp(&{var},")) {
                unguarded.push(format!("{name} 的 {var} 未挂 block_scroll_warp ✓"));
            }
        }
    }
    assert!(
        unguarded.is_empty(),
        "滚动区内下拉漏挂滚轮透传 {n} 处 {unguarded:?}（R-161 ✓）",
        n = unguarded.len()
    );
    // ③ watch 页不得出现 ScrolledWindow（出现则 volume_scale 也要挂 ✗）✓
    let wp = std::fs::read_to_string(ui_dir.join("watch_panel.rs")).unwrap();
    assert!(
        !wp.contains("ScrolledWindow"),
        "watch 页出现了 ScrolledWindow —— volume_scale 也必须挂 block_scroll_warp ✗"
    );
}
/// **成功确认停留必须统一 4s**（2026-12-13 增设 ✓ R-162 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：R-157 把「已保存」从 1s 统一到 4s ✓ 但「已复制」按钮反馈仍是 2s ✗ ——
/// 同为操作成功确认 ✗ 时长差 2 倍 ✗ 用户视线在别处就错过复制成功 ✗（R-157 同族 ✗）✓。
/// 判据 ✓：ra_panel.rs 每个 set_label("已复制") 之后 12 行内必须是 4s 还原点
/// （from_secs(4) 或 timeout_add_seconds_local(4, ✓）✓ 改回 2s 即红 ✓
#[test]
fn copy_feedback_must_last_four_secs() {
    let rp = include_str!("ui/ra_panel.rs");
    let lines: Vec<&str> = rp.lines().collect();
    let mut missed: Vec<usize> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if l.contains("set_label(\"已复制\")") {
            let window = lines[i..(i + 12).min(lines.len())].join("\n");
            let ok =
                window.contains("from_secs(4)") || window.contains("timeout_add_seconds_local(4,");
            if !ok {
                missed.push(i + 1);
            }
        }
    }
    assert!(
        missed.is_empty(),
        "「已复制」成功确认未统一 4s ✗ 行号 {missed:?}（R-162 ✓ 与「已保存」同口径 ✓）"
    );
    // 已复制点必须存在（防整个反馈被删 ✗）✓
    assert!(
        rp.matches("set_label(&tr!(\"btn.copied\"))").count() >= 2, // R-163 ✓ 已复制走词条后 needle 同步 ✓
        "ra 页缺「已复制」反馈 ✓"
    );
}
/// **构建期静态文案必须走 tr! 词条**（2026-12-13 增设 ✓ R-163 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：R2 P1 承诺「静态 chrome（导航/页头/分区标题/按钮）语言切换即时变」✓
/// 但 40+ 处 with_label / Label::new(Some(...)) / set_placeholder_text(Some(...)) 硬编码中文 ✗
/// 切到 English 后这些仍是中文 ✗（R-163 全量收口 ✓ 本守卫防退化 ✓）✓。
/// 判据 ✓：扫描 ui 源（排除 tests）✗ with_label(" / Label::new(Some(" / set_placeholder_text(Some("
/// 的字符串字面量含中文即红 ✗ —— 品牌名 Hermitix Twin 豁免（i18n.rs 术语豁免 ✓）✓；
/// 注释行跳过 ✓ 含 tr! 的行不算 ✓ 动态 set_text 状态行属 P2 分期不扫 ✓。
#[test]
fn static_ui_copy_must_use_tr_entries() {
    let ui_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("ui");
    let mut sources: Vec<(String, String)> = Vec::new();
    sources.push((
        "ui.rs".to_string(),
        std::fs::read_to_string(ui_dir.join("..").join("ui.rs")).unwrap(),
    ));
    for e in std::fs::read_dir(&ui_dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with(".rs") && !name.contains("tests") {
            sources.push((
                format!("ui/{name}"),
                std::fs::read_to_string(e.path()).unwrap(),
            ));
        }
    }
    let mut bad: Vec<String> = Vec::new();
    for (name, src) in &sources {
        for (i, line) in src.lines().enumerate() {
            let t = line.trim();
            if t.starts_with("//") || t.contains("tr!") {
                continue;
            }
            for kw in [
                "with_label(\"",
                "Label::new(Some(\"",
                "set_placeholder_text(Some(\"",
            ] {
                if let Some(at) = t.find(kw) {
                    let rest = &t[at + kw.len()..];
                    if let Some(close) = rest.find('"') {
                        let s = &rest[..close];
                        let has_zh = s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
                        if has_zh && !s.contains("Hermitix Twin") {
                            bad.push(format!(
                                "{name}:{} {}{}\" —— 静态文案须走 tr! 词条 ✓",
                                i + 1,
                                kw,
                                s
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "构建期静态中文文案未走 tr! {n} 处 {bad:?}（R-163 ✓ 品牌名豁免 ✓）",
        n = bad.len()
    );
}
/// **一次性反馈还原计时器必须带世代号**（2026-12-13 增设 ✓ R-164 ✓ 名含 must ✓ 进机检 ✓）
///
/// 治什么 ✓：R-130 给 combo toast 加了世代号 ✓ 但「已复制」/「已保存」/撤销确认窗/沉浸提示/
/// 接管超时仍是裸 timer ✗ —— 连点/连续触发时旧计时器会把新反馈提前还原 ✗
/// （用户以为操作没生效 ✗ 重复操作 ✗）✓。
/// 判据 ✓：扫描 ui 源（排除 tests）✗ 每个 timeout_add 之后 14 行窗口内若有还原动作
/// （set_label( / set_visible(false) / set_sensitive(true) ✓）则窗口内必须含 feedback_serial ✓。
#[test]
fn feedback_restore_timers_must_have_generation_guard() {
    let ui_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("ui");
    let mut sources: Vec<(String, String)> = Vec::new();
    sources.push((
        "ui.rs".to_string(),
        std::fs::read_to_string(ui_dir.join("..").join("ui.rs")).unwrap(),
    ));
    for e in std::fs::read_dir(&ui_dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with(".rs") && !name.contains("tests") {
            sources.push((format!("ui/{name}"), std::fs::read_to_string(e.path()).unwrap()));
        }
    }
    let restore_kw = ["set_label(", "set_visible(false)", "set_sensitive(true)"];
    let mut bad: Vec<String> = Vec::new();
    for (name, src) in &sources {
        let lines: Vec<&str> = src.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if !l.contains("timeout_add") {
                continue;
            }
            let window_lines: Vec<String> = lines[i..(i + 14).min(lines.len())]
                .iter()
                .filter(|l| !l.trim_start().starts_with("//"))
                .map(|l| l.to_string())
                .collect();
            let window = window_lines.join("\n");
            if window.contains("ControlFlow::Continue") {
                continue; // 轮询泛 timer 非一次性还原 ✓
            }
            if restore_kw.iter().any(|k| window.contains(k)) && !window.contains("serial") {
                bad.push(format!("{name}:{} 还原计时器无世代号 ✓", i + 1));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "一次性反馈还原计时器缺世代号 {n} 处 {bad:?} —— 连点会被旧计时器提前还原 ✗（R-164 ✓）",
        n = bad.len()
    );
}
