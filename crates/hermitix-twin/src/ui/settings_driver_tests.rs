//! 驱动面板的结果三态判定（2026-12-12 增设 ✓）。
//!
//! 为什么值得守：旧实现只有 `完成 / 失败` 二态 ✗ → 「包注册成功但设备没建成」被显示成
//! 「失败」✗ 或更糟的「完成」✗ → 用户原话「完全看不出来驱动安装成功还是失败」✓。

use super::settings_driver::result_mark;

/// 正例：三种状态各归各位 ✓
#[test]
fn result_mark_separates_three_states() {
    assert_eq!(result_mark("包已注册；设备已创建", true), "完成");
    assert_eq!(result_mark("失败：未取得管理员权限", false), "失败");
    // vd.partial // R-191 ✓ 词条键 needle ✓detail 带前缀 + ok=false ✓ → 必须显示中间态 ✓ 不是「失败」✗
    assert_eq!(
        result_mark("vd.partial // R-191 ✓ 词条键 needle ✓包已注册；但设备创建失败", false),
        "部分完成"
    );
}

/// 反例：**没有前缀的部分失败不得冒充实态** ✓
#[test]
fn partial_mark_requires_the_prefix() {
    assert_eq!(result_mark("包注册成功，但设备没建成", false), "失败");
    assert_eq!(result_mark("全部完成", true), "完成");
}

/// **两个驱动彻底分开**的源码级守护（2026-12-13 增设 ✓）。
///
/// 治什么 ✓：用户实测提「我要求的两个驱动分开为什么不分开」✓ —— 根因是显示器栏的
/// **主按钮**是 `install_all`（一次动两个 ✗）✓ → 点一次装两个 ✓ 结果混成一句 ✓
/// **分不清是谁成的** ✗。本守卫锁死三件事 ✓：
/// ① 显示器栏**只有**显示器操作 ✓ ② 鼠标栏**只有**鼠标操作 ✓
/// ③ 混装按钮**不得**出现在任一分栏 ✓（只能底部独立一栏 ✓）✓。
#[test]
fn driver_panes_are_fully_separated() {
    let ui = include_str!("settings_driver.rs");
    // ① 显示器栏：按钮表里不得出现混装 op ✓
    let display_start = ui.find("DriverPane::Display,");
    let display_end = ui.find("DriverPane::Mouse,");
    assert!(
        display_start.is_some() && display_end.is_some(),
        "应能定位两个分栏的构造处 ✓（解析逻辑坏了吗 ✓）"
    );
    let display_block = &ui[display_start.unwrap()..display_end.unwrap()];
    assert!(
        !display_block.contains("install_all"),
        "显示器栏不得含 install_all ✓ —— 混装会让用户分不清哪个驱动成了 ✗（用户实测 ✓）"
    );
    assert!(
        display_block.contains("\"install\""),
        "显示器栏应有 install ✓（只装显示器 ✓）"
    );
    // ② 鼠标栏：只放 vmouse: 前缀 ✓
    let pane_all = ui.find("一次装两个");
    assert!(
        pane_all.is_some(),
        "应有「一次装两个」的独立栏 ✓（方便向 ✓ 明标 ✓）✓ "
    );
    // ---- ③ 混装栏是**第三次** driver_pane 调用 ✓（前两次是显示器/鼠标 ✓ 不得混入 ✓）----
    // 数「调用次数」比数中文锚点可靠 ✓（文案会改 ✓ 调用结构不会 ✓）✓。
    let calls: Vec<usize> = {
        let mut v = Vec::new();
        let mut from = 0usize;
        while let Some(p) = ui[from..].find("= driver_pane(") {
            v.push(from + p);
            from += p + "= driver_pane(".len();
        }
        v
    };
    assert_eq!(
        calls.len(),
        3,
        "应恰好 3 次 driver_pane 调用（显示器/鼠标/混装 ✓）✓ 实为 {n} 次 ✓ —— 增删分栏要同步改本断言 ✓",
        n = calls.len()
    );
    let (a, b, c) = (calls[0], calls[1], calls[2]);
    // 每次调用的「块」= 从该处到下一次调用（或文件尾 ✓）✓。
    let block = |s: usize, e: usize| &ui[s..e];
    assert!(
        !block(a, b).contains("install_all"),
        "第 1 栏（显示器）不得含 install_all ✓ —— 混装会让用户分不清哪个驱动成了 ✗（用户实测 ✓）✓"
    );
    assert!(
        block(a, b).contains("\"install\""),
        "第 1 栏（显示器）应含 install ✓（只装显示器 ✓）✓"
    );
    assert!(
        !block(b, c).contains("install_all"),
        "第 2 栏（鼠标）不得含 install_all ✓ —— 同理 ✓"
    );
    assert!(
        block(b, c).contains("vmouse:install"),
        "第 2 栏（鼠标）应含 vmouse:install ✓（只装鼠标 ✓）✓"
    );
    assert!(
        block(c, ui.len()).contains("install_all"),
        "第 3 栏（混装独立栏）应含 install_all ✓ 并明标「一次装两个」✓"
    );
    assert!(
        block(c, ui.len()).contains("一次装两个"),
        "第 3 栏必须**明标**「一次装两个」✓ —— 否则用户又会以为它只装一个 ✗ ✓"
    );
}

/// **分栏状态行点后真刷新** + **结果三态**的源码级守护（2026-12-13 增设 ✓）。
///
/// 治什么 ✓：用户实测提两条 ✓
/// ①「安装驱动为什么还是没有提示」✓ —— 根因 ✓：代码把状态标签 clone 出来准备刷新 ✓
///   然后 `let _status_in = ...` **扔了** ✗ 注释却写着「由真复检统一刷新」✓ **是骗人的** ✗
///   → 结果行说「完成」✓ 状态行还写着装之前的「未安装」✗ **两行自相矛盾 ✓ 信谁都不知道** ✗。
/// ②「完全看不出来成功还是失败」✓ —— 根因 ✓：只有 `完成/失败` 二态 ✓
///   「包注册成功但设备没建成」只能显示「失败」✗ 看不出「其实装了一半」✗。
#[test]
fn driver_pane_status_refreshes_after_op() {
    let ui = include_str!("settings_driver.rs");
    // ① 不得再有「clone 了就扔」的占位 ✓（那正是旧缺陷的形态 ✗）✓。
    assert!(
        !ui.contains("let _status_in"),
        "不得再出现 `let _status_in = …` ✓ —— 那是 2026-12-12 修掉的缺陷形态 ✗
         （clone 了状态标签却不用 ✗ 点完不刷新 ✓ 注释还写「由真复检统一刷新」✓ 骗人的 ✗ ✓）"
    );
    // ② 点完必须真刷新自己的状态行 ✓（用同一个 probe 形参 ✓）✓。
    assert!(
        // 2026-12-13 起**形态换了** ✓：探针挪到子线程算 ✓ 主线程只 set_text ✓
        //（旧形态 `status_in.set_text(&probe())` 在主线程算 ✗ 会卡 UI ✗ → R-130 量化后修 ✓）✓。
        // 守护口径随之升级 ✓：要求**载荷里带探针文本** + 主线程**只 set_text 不现场算** ✓
        // —— 两条都满足才算既「真刷新」又「不卡 UI」✓（少一条都回退成旧缺陷 ✗ ✓）✓。
        ui.contains("async_channel::unbounded::<(String, bool, String, String)>()"),
        "操作结果通道必须**同时回传分栏状态文本** ✓ —— 否则主线程只能现场探 ✗（卡 UI ✗ ✓）"
    );
    // ③ probe 必须是**形参** ✓（两栏各送各的探针 ✓ 不共用 ✓）✓。
    assert!(
        ui.contains("probe: fn() -> String"),
        "driver_pane 应接受 `probe: fn() -> String` 形参 ✓（vdd/vmouse 各送各的 ✓）✓"
    );
    // ④ 三态判定必须是纯函数 ✓ 且「部分完成」不被压成二态 ✓。
    assert!(
        ui.contains("pub(crate) fn result_mark"),
        "应有 result_mark 纯函数 ✓（三态判定 ✓ 可单测 ✓）✓"
    );
    // ⑤ 驱动侧必须产出「vd.partial // R-191 ✓ 词条键 needle ✓」前缀 ✓（否则三态永远是空话 ✗）✓。
    let vdd = include_str!("../vdd_control.rs");
    assert!(
        vdd.contains("vd.partial // R-191 ✓ 词条键 needle ✓"),
        "run_driver_op 必须产出「vd.partial // R-191 ✓ 词条键 needle ✓」前缀 ✓ —— 否则 UI 三态判据永远不命中 ✗"
    );
}

/// **真机验收清单 ↔ 源码**一致性守护（2026-12-13 增设 ✓）。
///
/// 治什么 ✓：清单写给用户**照着点** ✓ 里面写死了按钮文案与标题 ✓ → 源码一改 ✓ 清单就腐 ✗
/// → **用户按旧文案找按钮 ✓ 找不到** ✗ 或误判「修复没生效」✗（本轮就写错过一次 ✗
/// 把标题写成「虚拟显示器驱动（ZakoVDD）」✓ 实际是「驱动 1 / 2：…（锁屏捕获）」✓ → 当场核出 ✗ ✓）✓。
///
/// 口径 ✓：把清单点名的 3 个按钮文案做**双向**核对 ✓（清单⇒源码 ✓ + 源码⇒清单 ✓）✓。
#[test]
fn acceptance_checklist_matches_source() {
    let ui = include_str!("settings_driver.rs");
    let checklist = include_str!("../../../../docs/交付成果/v0.16.11-真机验收操作清单.md");
    let buttons = [
        "安装显示器驱动",
        "安装虚拟鼠标驱动",
        "一次装两个（显示器 + 鼠标）",
    ];
    for b in buttons {
        // **以按钮元组形式存在** ✓（2026-12-13 修 ✗ 漏报实测 ✓）✓：
        // 首版只查 `ui.contains(b)` ✗ → 源码**注释里**也含同样串 ✓
        // → 文案漂了守卫**照绿** ✗（本轮机械换常量抓到 ✓）✓。
        // 升级为 `("文案", "` 形态 ✓ 只认**真按钮** ✓ 注释提及不算 ✓ ✓。
        let as_button = ["(\"", b, "\", \""].concat();
        assert!(
            ui.contains(&as_button),
            "源码无**按钮** {b} ✓（只查纯文本不够 ✗ 注释提及会误判 ✓ 要 (\"文案\", op) 形态 ✓）"
        );
        assert!(
            checklist.contains(b),
            "清单未引用按钮文案 {b} ✓ —— 用户照单点会找不到 ✗"
        );
    }
    // R-174 ✓：源码查词条键，清单（给人看的文档）查中文原文 ✓
    for (key, zh) in [("pane.display", "驱动 1 / 2"), ("pane.mouse", "驱动 2 / 2")] {
        assert!(ui.contains(key), "源码缺标题词条 {key}");
        assert!(
            checklist.contains(zh),
            "清单缺标题 {zh} ✓ —— 用户对不上是哪一栏 ✗"
        );
    }
}

/// **每个驱动栏只挂一次**（2026-12-13 增设 ✓）。
///
/// 治什么 ✓：本轮实测把自己坑了 ✓ —— `dual_box.append(&pane_all)` **写了两次** ✗
/// → UI 上出现**两个**「一次装两个」栏 ✗ 用户以为有两个功能 ✗（R-128 的「分开」直接被毁 ✗ ✓）✓。
///
/// 口径 ✓：数 `dual_box.append(&pane_` 的出现次数 ✓ 三次（显示器/鼠标/混装 ✓）✓
/// 且**每个变量名只出现一次** ✓ —— 重复即红 ✓ ✓。
#[test]
fn each_driver_pane_mounted_exactly_once() {
    let ui = include_str!("settings_driver.rs");
    for name in ["pane_display", "pane_mouse", "pane_all"] {
        let needle = format!("dual_box.append(&{name})");
        let n = ui.matches(&needle).count();
        assert_eq!(
            n, 1,
            "{name} 被 dual_box.append 了 {n} 次 ✓ —— 每个驱动栏只能挂**一次** ✓\n\
             挂两次 = UI 上出现重复栏 ✗（本轮实测踩过 ✗ 用户会以为有两个功能 ✗ ✓）✓。"
        );
    }
    // 三个栏都必须真的出现过 ✓（防有人把整行删了 ✗ 那更糟 ✓ 栏不见了 ✗ ✓）✓。
    for name in ["pane_display", "pane_mouse", "pane_all"] {
        assert!(
            ui.contains(&format!("dual_box.append(&{name})")),
            "{name} 未被 dual_box.append ✓ —— 栏根本不在 UI 上 ✗（比重复更糟 ✗ ✓）✓"
        );
    }
}

/// **载荷契约**守护（2026-12-13 增设 ✓）。
///
/// 治什么 ✓：R-131 把探针挪到子线程 ✓ 载荷从 2 元组变 4 元组 ✓ —— 这种
/// 「**结构变更但没人测功能**」最容易悄悄坏 ✗（比如回传顺序搞反 ✓ 静态守卫全过 ✓
/// 但 UI 显示的是 verdict 文本、状态行显示的是操作结果 ✗ ✓）✓。
///
/// 口径 ✓：把**真觉得会搞反的三处**逐个体格检查 ✓：
/// ① 元组第 3 位是 pane_status ✓ ② 第 4 位是 verdict_text ✓ ③ 主线程取用顺序一致 ✓。
#[test]
fn op_result_channel_carries_probe_texts() {
    let ui = include_str!("settings_driver.rs");
    // ① 发送端：第 3 位必须是 pane_status ✓（先算的那个 ✓）✓。
    assert!(
        ui.contains("tx.send_blocking((outcome.0, outcome.1, pane_status, verdict_text))"),
        "发送端顺序必须是 (结果, ok, pane_status, verdict_text) ✓ —— 顺序错了 UI 就显示反 ✗"
    );
    // ② 接收端：解构顺序必须与发送端一致 ✓。
    assert!(
        ui.contains("if let Ok((text, ok, pane_status, verdict_text)) = rx.recv().await"),
        "接收端解构必须与发送端同序 ✓ —— 否则第 3/4 位对调 ✗（UI 上状态行显示总判定 ✓ ✓）"
    );
    // ③ 用途必须对 ✓：pane_status 进 status_in ✓ verdict_text 进 verdict_in ✓
    //（写反了就是「分栏状态显示总判定、总判定显示分栏状态」✗ 用户完全没法读 ✗ ✓）✓。
    let seg = &ui[ui.find("rx.recv().await").unwrap()..];
    let status_pos = seg.find("status_in.set_text(&pane_status)");
    let verdict_pos = seg.find("verdict_in.set_text(&verdict_text)");
    assert!(
        status_pos.is_some() && verdict_pos.is_some(),
        "两个文本都必须各就其位 ✓（pane→status_in ✓ verdict→verdict_in ✓）✓"
    );
    // ④ 都不允许空跑 ✓：空串时不要覆盖已有文本 ✓（子线程探测失败时 ✗ ✓）。
    assert!(
        ui.contains("!pane_status.is_empty()") && ui.contains("!verdict_text.is_empty()"),
        "两个文本都要判非空再 set ✓ —— 空串覆盖会把好状态擦成空白 ✗"
    );
}

/// **轮询线程必须可停止**（2026-12-13 增设 ✓）。
///
/// 治什么 ✓：R-131 把轮询从 glib::timeout_add_seconds_local（GTK **自动取消** ✓）
/// 改成裸线程 ✗ → **丢了自动取消的保证** ✓ → 设置页关掉后线程仍每 5 秒探驱动 ✗
/// **泄漏到进程结束** ✓（不致命 ✓ 但它是漏 ✗ —— 「研发阶段错误实现直接重构」✓）✓。
///
/// 口径 ✓：四件事齐备才算可停止 ✓：
/// ① AtomicBool 停止位 ② 循环每次查它 ③ 长睡分段且每段查
/// ④ connect_destroy 置位 ✓。
#[test]
fn poll_thread_is_stoppable() {
    let ui = include_str!("settings_driver.rs");
    assert!(
        ui.contains("AtomicBool::new(false)"),
        "轮询线程必须有 AtomicBool 停止位 ✓ —— 否则关掉设置页后线程仍在跑 ✗（泄漏 ✓）✓"
    );
    assert!(
        ui.contains("while !stop_for_thread.load(Ordering::Relaxed)"),
        "线程循环必须每次查停止位 ✓ —— 只在开头查不够 ✗（睡 5s 期内置位要等一整轮 ✗ ✓）"
    );
    assert!(
        ui.contains("for _ in 0..10") && ui.contains("from_millis(500)"),
        "长睡必须分段 ✓（每段查一次停止位 ✓）→ 停止响应从 5s 降到 0.5s ✓"
    );
    assert!(
        ui.contains("connect_destroy") && ui.contains("stop_for_destroy"),
        "必须用 connect_destroy 在控件销毁时置停止位 ✓ —— 只靠 channel 断不可靠 ✗
         （glib future 与线程生命周期不一定一致 ✗ ✓）✓"
    );
}

/// **按钮必须在异常路径也恢复**（2026-12-13 增设 ✓）。
///
/// 治什么 ✓：旧写法把 `btn_ref.set_sensitive(true)` 放在 `if let Ok(...)` **里面** ✗
/// → channel 一断（提权子进程被 kill / 结果文件读不到 ✓）→ if 不进 ✓
/// → 按钮**永久灰掉** ✗ → 用户看到「点了没反应 ✓ 按钮还灰着」✓ 只能重开页 ✗。
///
/// 口径 ✓：恢复调用必须出现在 `if let Ok(` 之后、且**缩进回到 if 同级** ✓
/// —— 即不在 if 块内 ✓（R-133 同族：异常路径不许静默卡死 ✓ ✓）✓。
#[test]
fn button_always_restored_after_op() {
    let ui = include_str!("settings_driver.rs");
    // 从**整份源码**定位 ✓（不要从 recv 词起切片 ✗ —— `if let Ok(` 在它**前面** ✗
    // 第一版就这么错的 ✓ 守卫因此误报 ✓ 而代码本来是对的 ✗ 教训同 R-129 ✓：
    // **守卫自己也要能证伪 ✓ 不能拿错锚点下结论 ✗ ✓）✓。
    let after = ui;
    // if 块的结束：从 `if let Ok(` 起做花括号配平 ✓
    let if_start = after.find("if let Ok(").expect("应有 if let Ok ✓");
    let mut depth = 0i32;
    let mut if_end = None;
    for (i, c) in after[if_start..].char_indices() {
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
    let inside = &after[if_start..if_end];
    let outside = &after[if_end..];
    assert!(
        !inside.contains("btn_ref.set_sensitive(true)"),
        "按钮恢复**不得**写在 if let Ok 块内 ✓ —— channel 断时 if 不进 ✗
         按钮就永久灰掉 ✗（用户只能重开页 ✗ ✓）✓"
    );
    assert!(
        outside.contains("btn_ref.set_sensitive(true)"),
        "按钮恢复必须在 if 块**之后** ✓ —— 成功/失败/超时/断链**全都**要恢复 ✓"
    );
}
