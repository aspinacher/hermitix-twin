//! UX 文案守卫（2026-12-13 增设 ✓ —— 界面交互设计专家职责 ✓）。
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
    let st = include_str!("ui/settings_static.rs");
    // 互信设备 ✓
    assert!(dp.contains("暂无互信设备"), "互信设备空态须存在 ✓");
    assert!(
        dp.contains("选择发现到的主机并输入配对码"),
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
