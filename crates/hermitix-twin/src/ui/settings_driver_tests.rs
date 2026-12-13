//! 驱动列表行的**结构守卫**（v0.16.20 列表式重构后全套改写 ✓）。
//!
//! 为什么值得守：驱动卡的历史缺陷全是「结构漂移」型 —— 混装按钮混回分栏 ✓
//! 状态行 clone 了就扔 ✓ 通道载荷顺序搞反 ✓ —— 运行时测试要真装驱动抓不到 ✓
//! → 用源码级守卫锁死结构 ✓（改结构必须同步改断言 ✓ 想悄悄回退就红 ✓）。
//! 守卫里的引号一律用 `char::from(34)` 拼装 ✓（与 cli_tests 同族 ✓ 避免转义地狱 ✓）。

use super::settings_driver::result_mark;

/// **去空白**后的源码（用于跨行稳健匹配 ✓）。
///
/// 为什么必须去空白 ✓：守卫按**源码文本**匹配代码片段 ✓ —— 而 `cargo fmt` 会把长表达式
/// 折成多行 ✓（例：`tx.send_blocking((a, b, c))` → 三行 ✓）→ 不去空白就**假红** ✗
/// （格式一改守卫就炸 ✗ 久了就没人信守卫 ✗）✓ → 统一按「无空白」比对 ✓
/// （语义等价 ✓ 格式无关 ✓）✓。
fn dense(src: &str) -> String {
    src.chars().filter(|c| !c.is_whitespace()).collect()
}

/// 代码片段断言（格式无关 ✓）。
fn has_code(src: &str, snippet: &str) -> bool {
    dense(src).contains(&dense(snippet))
}

/// **开页自动检测 + 自愈**守卫（v0.16.20 用户要求 ✓：检测本地能否正常工作 ✓
/// 正常工作不提示安装 ✓ 缺失自行补全 ✓）。
#[test]
fn driver_card_auto_detects_and_self_heals() {
    let ui = include_str!("settings_driver.rs");
    assert!(
        has_code(ui, "heal: fn() -> String"),
        "driver_card_body 应接受 heal 自愈入口 ✓"
    );
    assert!(
        has_code(ui, "let heal_for_init = heal;"),
        "开页必须先跑自愈再探针 ✓ —— 否则又回到『只提示不修复』✗"
    );
    assert!(
        has_code(ui, "self_heal_display"),
        "显示器行应接 vdd 自愈入口 ✓"
    );
    assert!(
        has_code(ui, "self_heal_mouse"),
        "鼠标行应接 vmouse 自愈入口 ✓"
    );
    assert!(
        has_code(ui, "重新检测"),
        "每张卡应有『重新检测』按钮 ✓（手动重跑同一条自愈链 ✓）"
    );
    // 文案红线：不得再叫用户「去设置页安装」——设置页开页即自动修复 ✓
    let vm = include_str!("../vmouse_bridge.rs");
    assert!(
        !vm.contains("请先在设置页"),
        "vmouse 文案不得再提示『去设置页安装』✓（会被自愈链打脸 ✗）"
    );
    let vdd = include_str!("../vdd_control.rs");
    assert!(
        has_code(vdd, "pub fn self_heal_display()"),
        "vdd 侧必须有 self_heal_display ✓"
    );
    assert!(
        has_code(vm, "pub fn self_heal_mouse()"),
        "vmouse 侧必须有 self_heal_mouse ✓"
    );
}

/// 正例：三种状态各归各位 ✓
#[test]
fn result_mark_separates_three_states() {
    assert_eq!(result_mark("包已注册；设备已创建", true), "完成");
    assert_eq!(result_mark("失败：未取得管理员权限", false), "失败");
    // 「部分完成」前缀 + ok=false ✓ → 必须显示中间态 ✓ 不是「失败」✗（运行时 trf 展开为中文 ✓）
    assert_eq!(
        result_mark("部分完成：包已注册；但设备创建失败", false),
        "部分完成"
    );
}

/// 反例：**没有前缀的部分失败不得冒充实态** ✓
#[test]
fn partial_mark_requires_the_prefix() {
    assert_eq!(result_mark("包注册成功，但设备没建成", false), "失败");
    assert_eq!(result_mark("全部完成", true), "完成");
}

/// **两个驱动彻底分开**的源码级守护（v0.16.23 按用户最终口径改写 ✓）。
///
/// 用户原话演进 ✓：「驱动的界面上应该是完全分开的」→「先给我把鼠标驱动和显示器驱动的
/// 界面分开」→「已经强调了很多遍还是不给我改」✓。v0.16.20 的「一卡两行」用户实测
/// 仍不够分开 ✗ → v0.16.23 起**一个驱动一张独立卡** ✓。本守卫锁死四件事 ✓：
/// ① 驱动卡源码**零混装** ✓：组合安装 op（一次动两个驱动的）不得出现在本文件
///    —— 全新机器场景只保留在协助页横幅 ✓（那里有独立语境 ✓）；
/// ② 恰好 **2 次** section_card 调用 ✓（一个驱动一张独立卡 ✓ 一卡两行也是混 ✗）；
/// ③ 显示器卡**只有**显示器操作 ✓（一键安装/一键修复/一键卸载 ✓ 不含 vmouse ✓）；
/// ④ 鼠标卡**只有**鼠标操作 ✓（vmouse: 前缀 ✓ 不含显示器 op ✓）。
#[test]
fn driver_cards_are_fully_separated() {
    let ui = include_str!("settings_driver.rs");
    let q = char::from(34);
    // ① 零混装：组合 op 与「一次装两个」字样都不得出现 ✓
    //（查裸词 ✓ —— 连注释里都不许提 ✓ 提了就会有人照着抄回来 ✗）✓。
    assert!(
        !ui.contains("install_all"),
        "驱动卡源码不得出现组合安装 op ✓ —— 用户要求两个驱动彻底分开 ✓
         组合入口只允许在协助页横幅（ra_panel.rs）✓"
    );
    assert!(
        !ui.contains("一次装两个"),
        "驱动卡源码不得再出现「一次装两个」✓ —— 那是旧混装栏的文案 ✗"
    );
    // ② 恰好 2 次 section_card 调用 ✓（数「调用次数」比数中文锚点可靠 ✓）。
    //    v0.16.23：一个驱动一张卡 ✓ —— 若退回「一卡两行」会只有 1 次 ✓ 立刻红 ✓。
    let calls: Vec<usize> = {
        let mut v = Vec::new();
        let mut from = 0usize;
        while let Some(p) = ui[from..].find("section_card(app, ") {
            v.push(from + p);
            from += p + "section_card(app, ".len();
        }
        v
    };
    assert_eq!(
        calls.len(),
        2,
        "应恰好 2 次 section_card 调用（显示器一张卡 / 鼠标一张卡 ✓）✓ 实为 {n} 次 ✓ —— 改回一卡两行会变 1 次 ✓ 立刻红 ✓",
        n = calls.len()
    );
    let (a, b) = (calls[0], calls[1]);
    let block = |s: usize, e: usize| &ui[s..e];
    let quoted = |s: &str| format!("{q}{s}{q}");
    // ③ 显示器卡：只有显示器 op ✓（一键安装/一键修复/一键卸载 ✓ 不含 vmouse ✓）。
    for op in ["install_display", "reinstall_display", "uninstall"] {
        assert!(
            block(a, b).contains(&quoted(op)),
            "显示器行应有 op {op} ✓（一键安装/一键修复/一键卸载 ✓）"
        );
    }
    assert!(
        !block(a, b).contains("vmouse:"),
        "显示器卡不得含任何鼠标操作 ✓ —— 混卡就是没分开 ✗"
    );
    // ④ 鼠标卡：只有 vmouse: 前缀 op ✓。
    for op in ["vmouse:install", "vmouse:uninstall"] {
        assert!(
            block(b, ui.len()).contains(&quoted(op)),
            "鼠标行应有 op {op} ✓（一键安装/一键卸载 ✓）"
        );
    }
    for op in ["install_display", "reinstall_display", "uninstall"] {
        assert!(
            !block(b, ui.len()).contains(&quoted(op)),
            "鼠标行不得含显示器 op {op} ✓ —— 混行就是没分开 ✗"
        );
    }
}

/// **行状态点后真刷新** + **结果三态**的源码级守护（v0.16.20 载荷改 3 元组 ✓）。
///
/// 治什么 ✓：旧实现把状态标签 clone 出来就 `_` 掉 ✗ → 结果行说「完成」✓
/// 状态行还写着装之前的「未安装」✗ 自相矛盾 ✓。本守卫锁死：探针必须是**形参** ✓
/// 载荷必须**带本卡状态文本** ✓ 主线程**只 set_text 不现场算** ✓（卡 UI 缺陷 ✗）✓。
#[test]
fn driver_card_status_refreshes_after_op() {
    let ui = include_str!("settings_driver.rs");
    // ① 不得再有「clone 了就扔」的占位 ✓（那正是旧缺陷的形态 ✗）✓。
    assert!(
        !ui.contains("let _status_in"),
        "不得再出现 `let _status_in = …` ✓ —— clone 了状态标签却不用 ✗ 点完不刷新 ✓"
    );
    // ② 载荷 3 元组 ✓：（结果, ok, 本卡状态）—— 组合判定行已移除 ✓ 不再回传 ✓。
    assert!(
        has_code(ui, "async_channel::unbounded::<(String, bool, String)>()"),
        "操作结果通道必须是 3 元组 ✓ —— 否则载荷契约漂移 ✗"
    );
    // ③ probe 必须是**形参** ✓（两行各送各的探针 ✓ 不共用 ✓）。
    assert!(
        has_code(ui, "probe: fn() -> String"),
        "driver_card_body 应接受 `probe: fn() -> String` 形参 ✓（vdd/vmouse 各送各的 ✓）✓"
    );
    // ④ 初值也走**同一探针** ✓ 且**在子线程**算 ✓（初值与复检两处口径一致 ✓
    //    不漂移 ✓；主线程直接探 = 开页时卡一下 ✗ 项目铁律 ✓）。
    assert!(
        has_code(ui, "let probe_for_init = probe;"),
        "初值必须用与复检**同一个**探针 ✓ —— 两套口径会漂移 ✗"
    );
    assert!(
        !has_code(ui, "status.set_text(&probe());"),
        "不得在主线程直接调探针填初值 ✓ —— 探针会枚举注册表/开控制接口 ✗ 卡界面 ✗"
    );
    // ⑤ 三态判定必须是纯函数 ✓ 且「部分完成」不被压成二态 ✓。
    assert!(
        ui.contains("pub(crate) fn result_mark"),
        "应有 result_mark 纯函数 ✓（三态判定 ✓ 可单测 ✓）✓"
    );
    // ⑥ 驱动侧必须产出「vd.partial」前缀 ✓（否则三态永远是空话 ✗）✓。
    let vdd = include_str!("../vdd_control.rs");
    assert!(
        vdd.contains("vd.partial"),
        "run_driver_op 必须产出「vd.partial」前缀 ✓ —— 否则 UI 三态判据永远不命中 ✗"
    );
}

/// **真机验收清单 ↔ 源码**一致性守护（v0.16.20 改钉新清单 ✓）。
///
/// 治什么 ✓：清单写给用户**照着点** ✓ 里面写死了按钮文案与行名 ✓ → 源码一改 ✓
/// 清单就腐 ✗ → 用户按旧文案找按钮找不到 ✗ 或误判「修复没生效」✗。
/// 口径 ✓：按钮文案**双向**核对 ✓（清单⇒源码 + 源码⇒清单 ✓）✓。
#[test]
fn acceptance_checklist_matches_source() {
    let ui = include_str!("settings_driver.rs");
    let checklist = include_str!("../../../../docs/交付成果/v0.16.23-真机验收操作清单.md");
    let q = char::from(34);
    let buttons = ["一键安装", "一键修复", "一键卸载"];
    for b in buttons {
        // **以按钮元组形式存在** ✓（只认真按钮 ✓ 注释提及不算 ✓）：
        // 形态 = ( q 文案 q , q —— 与 ops 表里的元组逐字对齐 ✓。
        let as_button = format!("({q}{b}{q}, {q}");
        assert!(
            has_code(ui, &as_button),
            "源码无**按钮** {b} ✓（要 (文案, op) 元组形态 ✓ 注释提及不算 ✓）"
        );
        assert!(
            checklist.contains(b),
            "清单未引用按钮文案 {b} ✓ —— 用户照单点会找不到 ✗"
        );
    }
    // 卡名：源码查词条键 ✓ 清单查中文原文 ✓（键改值要同步改这里 ✓）。
    // v0.16.23：卡标题用 sec.driver_display / sec.driver_mouse（两卡彻底分开 ✓）。
    for (key, zh) in [
        ("sec.driver_display", "虚拟显示器驱动"),
        ("sec.driver_mouse", "虚拟鼠标驱动"),
    ] {
        assert!(has_code(ui, key), "源码缺行名词条 {key}");
        assert!(
            checklist.contains(zh),
            "清单缺行名 {zh} ✓ —— 用户对不上是哪一行 ✗"
        );
    }
}

/// **每张卡只挂一次**（2026-12-13 增设 ✓ v0.16.23 改独立卡挂载 ✓）。
///
/// 治什么 ✓：旧实现把分栏 append 写了两次 ✗ → UI 上出现重复栏 ✗
/// 用户以为有两个功能 ✗。口径 ✓：每张卡 append 到 form 恰好一次 ✓。
/// v0.16.23 用户反复强调「界面上分开」✓ → 判据从 list.append 改为 form.append ✓。
#[test]
fn each_driver_card_mounted_exactly_once() {
    let ui = include_str!("settings_driver.rs");
    for name in ["card_display", "card_mouse"] {
        let needle = format!("form.append(&{name})");
        let n = ui.matches(&needle).count();
        assert_eq!(
            n, 1,
            "{name} 被 form.append 了 {n} 次 ✓ —— 每张卡只能挂**一次** ✓\n\
             挂两次 = UI 上出现重复卡 ✗（用户会以为有两个功能 ✗）✓。"
        );
        assert!(
            has_code(ui, &needle),
            "{name} 未被 form.append ✓ —— 卡根本不在 UI 上 ✗（比重复更糟 ✗）✓"
        );
    }
}

/// **载荷契约**守护（v0.16.20 起 3 元组 ✓）。
///
/// 治什么 ✓：「结构变更但没人测功能」最容易悄悄坏 ✗（回传顺序搞反 ✓
/// 静态守卫全过 ✓ 但 UI 显示的是别家的文本 ✗）✓。
#[test]
fn op_result_channel_carries_row_status() {
    let ui = include_str!("settings_driver.rs");
    // ① 发送端：第 3 位必须是本卡状态 ✓（探针在子线程先算的那个 ✓）。
    assert!(
        has_code(ui, "tx.send_blocking((outcome.0, outcome.1, pane_status))"),
        "发送端顺序必须是 (结果, ok, 本卡状态) ✓ —— 顺序错了 UI 就显示反 ✗"
    );
    // ② 接收端：解构顺序必须与发送端一致 ✓。
    assert!(
        has_code(ui, "if let Ok((text, ok, pane_status)) = rx.recv().await"),
        "接收端解构必须与发送端同序 ✓ —— 否则结果与状态对调 ✗"
    );
    // ③ 用途必须对 ✓：pane_status 进 status_in ✓（写反了用户完全没法读 ✗）。
    let seg = &ui[ui.find("rx.recv().await").unwrap()..];
    assert!(
        has_code(seg, "status_in.set_text(&pane_status)"),
        "本卡状态必须写进 status_in ✓"
    );
    // ④ 不允许空跑 ✓：空串时不要覆盖已有文本 ✓（子线程探测失败时 ✗）。
    assert!(
        has_code(ui, "!pane_status.is_empty()"),
        "本卡状态要判非空再 set ✓ —— 空串覆盖会把好状态擦成空白 ✗"
    );
}

/// **驱动卡不得有常驻后台探测**（v0.16.20 增设 ✓）。
///
/// 治什么 ✓：旧实现有 5 秒轮询线程 ✗ —— 停止位/destroy 钩子一大堆 ✓
/// 漏一处就是**泄漏到进程结束** ✗（真踩过 ✓）。v0.16.20 直接移除轮询 ✓
///（每卡状态 = 初值 + 点后复检 ✓ 够用 ✓）→ 本守卫反过来锁死**零轮询** ✓：
/// 再有人往驱动卡加定时探测/停止位机件 → 立刻红 ✓。
#[test]
fn driver_card_has_no_background_polling() {
    let ui = include_str!("settings_driver.rs");
    assert!(
        !ui.contains("timeout_add_seconds"),
        "驱动卡不得有定时轮询 ✓ —— 常驻线程 + 停止位机件是泄漏源 ✗
         （每卡状态 = 初值 + 点后复检 ✓ 够用 ✓）"
    );
    assert!(
        !ui.contains("AtomicBool"),
        "驱动卡不得有轮询停止位机件 ✓ —— 有它就说明又加了常驻线程 ✗"
    );
    // 组合判定（两个驱动混成一句）不得回到驱动卡 ✓ —— 用户要求完全分开 ✓。
    // 判据查**调用形态**（`StartupCheck::probe()` ✓）而不是类型名 ✓ ——
    // 类型名会出现在文档注释里 ✓（那是说明 ✗ 不是调用 ✗）✓。
    assert!(
        !has_code(ui, "StartupCheck::probe()"),
        "驱动卡不得再探组合判定 ✓ —— 组合状态就是「混」✗ 每卡状态各自探 ✓"
    );
}

/// **按钮必须在异常路径也恢复**（2026-12-13 增设 ✓）。
///
/// 治什么 ✓：旧写法把 `btn_ref.set_sensitive(true)` 放在 `if let Ok(...)` **里面** ✗
/// → channel 一断（提权子进程被 kill / 结果文件读不到）→ 按钮**永久灰掉** ✗
/// → 用户看到「点了没反应 ✓ 按钮还灰着」✓ 只能重开页 ✗（R-133 同族 ✓）。
#[test]
fn button_always_restored_after_op() {
    let ui = include_str!("settings_driver.rs");
    let if_start = ui.find("if let Ok(").expect("应有 if let Ok ✓");
    let mut depth = 0i32;
    let mut if_end = None;
    for (i, c) in ui[if_start..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    if_end = Some(if_start + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let if_end = if_end.expect("应能配平出 if 块结束 ✓");
    let inside = &ui[if_start..if_end];
    let outside = &ui[if_end..];
    assert!(
        !inside.contains("btn_ref.set_sensitive(true)"),
        "按钮恢复**不得**写在 if let Ok 块内 ✓ —— channel 断时 if 不进 ✗
         按钮就永久灰掉 ✗（用户只能重开页 ✗）✓"
    );
    assert!(
        outside.contains("btn_ref.set_sensitive(true)"),
        "按钮恢复必须在 if 块**之后** ✓ —— 成功/失败/超时/断链**全都**要恢复 ✓"
    );
}
