use super::settings_driver::result_mark;

fn dense(src: &str) -> String {
    src.chars().filter(|c| !c.is_whitespace()).collect()
}

fn has_code(src: &str, snippet: &str) -> bool {
    dense(src).contains(&dense(snippet))
}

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
        has_code(ui, "tr!(\"driver.recheck\")"),
        "每张卡应有『重新检测』按钮（driver.recheck ✓ 手动重跑同一条自愈链 ✓）"
    );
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

#[test]
fn result_mark_separates_three_states() {
    assert_eq!(result_mark("包已注册；设备已创建", true), "完成");
    assert_eq!(result_mark("失败：未取得管理员权限", false), "失败");
    assert_eq!(
        result_mark("部分完成：包已注册；但设备创建失败", false),
        "部分完成"
    );
}

#[test]
fn partial_mark_requires_the_prefix() {
    assert_eq!(result_mark("包注册成功，但设备没建成", false), "失败");
    assert_eq!(result_mark("全部完成", true), "完成");
}

#[test]
fn driver_cards_are_fully_separated() {
    let ui = include_str!("settings_driver.rs");
    let q = char::from(34);
    assert!(
        !ui.contains("install_all"),
        "驱动卡源码不得出现组合安装 op ✓ —— 用户要求两个驱动彻底分开 ✓
         组合入口只允许在协助页横幅（ra_panel.rs）✓"
    );
    assert!(
        !ui.contains("一次装两个"),
        "驱动卡源码不得再出现「一次装两个」✓ —— 那是旧混装栏的文案 ✗"
    );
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

#[test]
fn driver_card_status_refreshes_after_op() {
    let ui = include_str!("settings_driver.rs");
    assert!(
        !ui.contains("let _status_in"),
        "不得再出现 `let _status_in = …` ✓ —— clone 了状态标签却不用 ✗ 点完不刷新 ✓"
    );
    assert!(
        has_code(ui, "async_channel::unbounded::<(String, bool, String)>()"),
        "操作结果通道必须是 3 元组 ✓ —— 否则载荷契约漂移 ✗"
    );
    assert!(
        has_code(ui, "probe: fn() -> String"),
        "driver_card_body 应接受 `probe: fn() -> String` 形参 ✓（vdd/vmouse 各送各的 ✓）✓"
    );
    assert!(
        has_code(ui, "let probe_for_init = probe;"),
        "初值必须用与复检**同一个**探针 ✓ —— 两套口径会漂移 ✗"
    );
    assert!(
        !has_code(ui, "status.set_text(&probe());"),
        "不得在主线程直接调探针填初值 ✓ —— 探针会枚举注册表/开控制接口 ✗ 卡界面 ✗"
    );
    assert!(
        ui.contains("pub(crate) fn result_mark"),
        "应有 result_mark 纯函数 ✓（三态判定 ✓ 可单测 ✓）✓"
    );
    let vdd = include_str!("../vdd_control.rs");
    assert!(
        vdd.contains("vd.partial"),
        "run_driver_op 必须产出「vd.partial」前缀 ✓ —— 否则 UI 三态判据永远不命中 ✗"
    );
}

#[test]
fn acceptance_checklist_matches_source() {
    let ui = include_str!("settings_driver.rs");
    let checklist = include_str!("../../../../docs/交付成果/v0.16.23-真机验收操作清单.md");
    let q = char::from(34);
    // i18n 收口（修复轮 2 批次 E）：按钮文案外置词条键——源码须有 (词条键, op)
    // 元组形态；另验 zh 词条值 = 按钮文案、清单仍引用文案（用户照单点）。
    let buttons = [
        ("btn.install", "一键安装"),
        ("driver.op.reinstall", "一键修复"),
        ("driver.op.uninstall", "一键卸载"),
    ];
    crate::i18n::set_lang(crate::i18n::Lang::ZhCn);
    for (key, b) in buttons {
        let as_key = format!("({q}{key}{q}, {q}");
        assert!(
            has_code(ui, &as_key),
            "源码无**按钮**词条 {key} ✓（要 (词条键, op) 元组形态 ✓ 注释提及不算 ✓）"
        );
        assert_eq!(
            crate::tr!(key),
            b,
            "词条 {key} 的 zh 值必须是按钮文案 {b} ✓"
        );
        assert!(
            checklist.contains(b),
            "清单未引用按钮文案 {b} ✓ —— 用户照单点会找不到 ✗"
        );
    }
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

#[test]
fn op_result_channel_carries_row_status() {
    let ui = include_str!("settings_driver.rs");
    assert!(
        has_code(ui, "tx.send_blocking((outcome.0, outcome.1, pane_status))"),
        "发送端顺序必须是 (结果, ok, 本卡状态) ✓ —— 顺序错了 UI 就显示反 ✗"
    );
    assert!(
        has_code(ui, "if let Ok((text, ok, pane_status)) = rx.recv().await"),
        "接收端解构必须与发送端同序 ✓ —— 否则结果与状态对调 ✗"
    );
    let seg = &ui[ui.find("rx.recv().await").unwrap()..];
    assert!(
        has_code(seg, "status_in.set_text(&pane_status)"),
        "本卡状态必须写进 status_in ✓"
    );
    assert!(
        has_code(ui, "!pane_status.is_empty()"),
        "本卡状态要判非空再 set ✓ —— 空串覆盖会把好状态擦成空白 ✗"
    );
}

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
    assert!(
        !has_code(ui, "StartupCheck::probe()"),
        "驱动卡不得再探组合判定 ✓ —— 组合状态就是「混」✗ 每卡状态各自探 ✓"
    );
}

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
