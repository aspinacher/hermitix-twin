//! hermitix-twin/src/game_mode.rs 的测试（按规则 22 拆出）。

#[cfg(test)]
use super::*;

#[test]
fn exit_combo_parses_default() {
    let (mods, vk) = parse_exit_combo("ctrl+alt+shift+q").unwrap();
    assert_eq!(mods, MOD_CTRL | MOD_ALT | MOD_SHIFT);
    assert_eq!(vk, vk::Q);
}

#[test]
fn exit_combo_rejects_win_modifier() {
    // Win 组合被系统保留，必须明确拒绝而不是假装能用。
    assert!(parse_exit_combo("win+q").is_err());
    assert!(parse_exit_combo("ctrl+win+q").is_err());
}

#[test]
fn exit_combo_requires_modifier() {
    // 单键退出会误触，必须拒绝。
    assert!(parse_exit_combo("q").is_err());
    assert!(parse_exit_combo("f12").is_err());
}

#[test]
fn exit_combo_rejects_unknown_and_multi_main() {
    assert!(parse_exit_combo("ctrl+alt+nonsense").is_err());
    assert!(parse_exit_combo("ctrl+q+w").is_err());
    assert!(parse_exit_combo("ctrl+alt").is_err()); // 只有修饰没有主键
}

#[test]
fn function_keys_map_correctly() {
    assert_eq!(name_to_vk("f1"), Some(0x70));
    assert_eq!(name_to_vk("f12"), Some(0x7B));
    assert_eq!(name_to_vk("f13"), None); // 超出范围
}

#[test]
fn letters_and_digits_map_to_uppercase_vk() {
    assert_eq!(name_to_vk("q"), Some(0x51));
    assert_eq!(name_to_vk("Q"), Some(0x51));
    assert_eq!(name_to_vk("5"), Some(0x35));
}

#[test]
fn default_blocked_contains_win_keys_only() {
    // 用户裁决：Ctrl+Alt+Del 不拦截（也拦不住），默认清单只含 Win 单键。
    let list = default_blocked();
    assert!(list.contains(&vk::LWIN));
    assert!(list.contains(&vk::RWIN));
    assert_eq!(list.len(), 2);
}

/// 轮询契约：take_exit_requested 必须「取走」而不是「查看」。
///
/// 这是退出组合键能否生效的关键：若它只读不清，同一个标志会被轮询
/// 反复消费，表现为「按一次退出，界面反复跳」。
#[test]
fn exit_flag_is_taken_not_peeked() {
    // 未安装时：取走必为 false，且不 panic。
    if !crate::game_mode::is_active() {
        assert!(!crate::game_mode::take_exit_requested());
        return;
    }
    // 已安装（可能是同进程其他测试留下的）：取走后应清零。
    if crate::game_mode::take_exit_requested() {
        assert!(
            !crate::game_mode::take_exit_requested(),
            "取走一次后必须清零，否则会被重复消费"
        );
    }
}

/// 屏蔽规则表（游戏模式的功能本体）。
///
/// 两面都会出事，所以两面都要锁：
/// 该拦的没拦 → 客户端按键泄漏到主机桌面；
/// 不该拦的拦了 → 用户在客户端里打不了字。
#[test]
fn blocking_rules_cover_both_directions() {
    use super::vk::{D, F4, L, LWIN, Q, RWIN, TAB};
    use super::{blocked_combos, decide_key, KeyEvent, KeyVerdict};
    let blocked = crate::game_mode::default_blocked_list();
    let combos = blocked_combos();
    // 无退出键时的判定（退出键由专门测试覆盖）。
    let verdict = |vk_, c, a, sh, win| {
        decide_key(
            &KeyEvent {
                vk: vk_,
                is_down: true,
                ctrl: c,
                alt: a,
                shift: sh,
                win_held: win,
            },
            0,
            0,
            &blocked,
            combos,
        )
    };

    // 该拦的没拦 → 客户端按键泄漏到主机桌面。
    let should_swallow = [
        ("Win 左键", LWIN, false, false, false, false),
        ("Win 右键", RWIN, false, false, false, false),
        ("Win+L 锁屏", L, false, false, false, true),
        ("Win+D 显示桌面", D, false, false, false, true),
        ("Win+Tab 任务视图", TAB, false, false, false, true),
        ("Alt+Tab", TAB, false, true, false, false),
        ("Alt+F4 关窗", F4, false, true, false, false),
        ("Ctrl+Alt+Tab", TAB, true, true, false, false),
        ("Ctrl+Alt+Esc", 0x1B, true, true, false, false),
    ];
    for (name, vk_, c, a, sh, win) in should_swallow {
        assert_eq!(
            verdict(vk_, c, a, sh, win),
            KeyVerdict::Swallow,
            "应吞掉：{name}"
        );
    }

    // 不该拦的拦了 → 用户在客户端里打不了字（比不装钩子更糟）。
    let should_pass = [
        ("普通字母 Q", Q, false, false, false, false),
        ("字母 L（无 Win）", L, false, false, false, false),
        ("回车", 0x0D, false, false, false, false),
        ("空格", 0x20, false, false, false, false),
        ("F4 单键（无 Alt）", F4, false, false, false, false),
        ("Tab 单键（无修饰）", TAB, false, false, false, false),
        ("Ctrl+Q（非退出键）", Q, true, false, false, false),
    ];
    for (name, vk_, c, a, sh, win) in should_pass {
        assert_eq!(
            verdict(vk_, c, a, sh, win),
            KeyVerdict::Pass,
            "应放行：{name}"
        );
    }
}
#[test]
fn key_up_events_always_pass() {
    use super::vk::{F4, LWIN, TAB};
    use super::{blocked_combos, decide_key, KeyEvent, KeyVerdict};
    let blocked = crate::game_mode::default_blocked_list();
    // 抬起事件：即使所有修饰都按住、且主键本会被拦，也必须放行。
    for vk in [LWIN, TAB, F4] {
        let v = decide_key(
            &KeyEvent {
                vk,
                is_down: false,
                ctrl: true,
                alt: true,
                shift: true,
                win_held: true,
            },
            0,
            0,
            &blocked,
            blocked_combos(),
        );
        assert_eq!(v, KeyVerdict::Pass, "抬起事件必须放行 vk={vk:#x}");
    }
}
#[test]
fn exit_combo_requires_exact_modifiers() {
    use super::{blocked_combos, decide_key, KeyEvent, KeyVerdict};
    use super::{MOD_ALT, MOD_CTRL, MOD_SHIFT};
    let blocked = crate::game_mode::default_blocked_list();
    let combos = blocked_combos();
    let (mods, main) = crate::game_mode::parse_exit_combo("ctrl+alt+shift+q").unwrap();
    assert_eq!(main, super::vk::Q);
    assert_eq!(mods, MOD_CTRL | MOD_ALT | MOD_SHIFT);

    let verdict = |c: bool, a: bool, s: bool, evk: u32, m: u32| {
        decide_key(
            &KeyEvent {
                vk: main,
                is_down: true,
                ctrl: c,
                alt: a,
                shift: s,
                win_held: false,
            },
            evk,
            m,
            &blocked,
            combos,
        )
    };

    // 精确命中。
    assert_eq!(
        verdict(true, true, true, main, mods),
        KeyVerdict::ExitRequested,
        "退出组合键必须被识别"
    );

    // 少一个修饰 → 不触发（且不吞，让 Q 正常进游戏）。
    assert_eq!(
        verdict(true, false, true, main, mods),
        KeyVerdict::Pass,
        "修饰不全时不得触发退出"
    );

    // 多一个修饰 → 同样不触发。
    assert_eq!(
        verdict(true, true, false, main, mods),
        KeyVerdict::Pass,
        "修饰超出时不得触发退出"
    );

    // 退出键未配置（exit_vk=0）时，修饰再全也不该触发。
    assert_eq!(verdict(true, true, true, 0, 0), KeyVerdict::Pass);
}

/// 全局键盘钩子的**唯一**测试（装 → 验活 → 发退出键 → 验置位 → 卸 → 验幂等）。
///
/// # 为什么必须只有一个测试
///
/// `ACTIVE`/`HOOK`/`EXIT_PENDING` 是**进程级全局状态**，而 Rust 默认**并行**跑测试。
/// v0.35.0 实测：曾拆成两个 #[test]（生命周期 + 端到端），
/// `cargo test -p hermitix-twin --bins game_mode` 默认并行跑 **5/5 全失败**
/// （一个在装、另一个在卸或发键）。加 `--test-threads=1` 能过，但那只是把问题
/// 推给调用方的命令行 Flag——**用最自然的命令跑就会失败**。
///
/// 合并成一个测试，从根上消除竞争，不依赖任何外部 Flag。
///
/// # 为什么这条最关键
///
/// 游戏模式会吞掉本机的 Win 键、Win+L/D/Tab、Alt+Tab、Alt+F4。
/// 若 uninstall 不幂等、或留下半装状态，**用户的本机键盘就再也听使唤了**
/// ——比不装钩子严重得多。
///
/// # 两个不伤用户机器的约束
///
/// 1. 只合成退出组合键本身——它会被钩子吞掉，不会漏进任何窗口，
///    所以不会替用户按出快捷键（合成普通按键会真的敲进用户正在编辑的文档）。
/// 2. **先卸钩子、后断言**：所有观察量先存本地，uninstall 必定执行，
///    断言失败也不会把钩子留在系统里吞用户的键。
///
/// 是否启用真实按键合成。**默认关**——本测试会往用户桌面真发
/// Ctrl+Alt+Shift+Q（2026-12-07 曾两次把用户键盘卡死；stuck_key_sweep 已加同款门，
/// 这是第二个合成入口——按「枚举每个合成入口逐个门控」的纪律补上）。
fn liveness_enabled() -> bool {
    std::env::var("HERMITIX_INPUT_LIVENESS").ok().as_deref() == Some("1")
}

#[test]
fn global_keyboard_hook_lifecycle_and_exit_combo() {
    if !liveness_enabled() {
        eprintln!("跳过：未设 HERMITIX_INPUT_LIVENESS=1（真实按键合成有副作用，默认不跑）");
        return;
    }
    use super::synth_key;
    use super::vk::{LCTRL, LMENU, LSHIFT, Q};

    // ---- 1) 未安装就卸：必须是安全的 no-op ----
    if !crate::game_mode::is_active() {
        let st = crate::game_mode::uninstall();
        assert!(!st.installed, "未安装时 uninstall 不该报告已安装");
        assert!(!st.detail.is_empty(), "必须说明为什么没卸");
    }

    // ---- 2) 安装 ----
    let st =
        crate::game_mode::install(crate::game_mode::default_blocked_list(), "ctrl+alt+shift+q");
    // 环境相关测试：如实报告实走哪条分支，免得「通过」被误读成「全路径都验过了」。
    eprintln!(
        "[hook] install {}: {}（本环境实走「{}」分支）",
        if st.installed { "成功" } else { "失败" },
        st.detail,
        if st.installed {
            "完整生命周期 + 端到端退出键"
        } else {
            "失败不留半装状态"
        }
    );
    if !st.installed {
        // 装不上：只验证「不留半装状态」这一半，**不假装另一半也过了**。
        assert!(
            !crate::game_mode::is_active(),
            "安装失败却置了 ACTIVE——这是半装状态，会导致误卸/卸不掉"
        );
        assert!(
            st.detail.contains("失败") || st.detail.contains("无效"),
            "安装失败必须给原因：{}",
            st.detail
        );
        assert!(
            !crate::game_mode::uninstall().installed,
            "失败后也必须能安全卸载"
        );
        return;
    }
    assert!(
        crate::game_mode::is_active(),
        "安装成功但 is_active() 为 false——状态不一致"
    );

    // ---- 3) 端到端：合成退出组合键 ----
    // 锁屏/UAC 安全桌面下 SendInput 合成键到不了本会话的低层钩子
    // （2026-12-07 实测：解锁时全绿、锁屏时报「钩子却没置退出标志」）。
    // 这是环境边界不是代码回归——此时只验生命周期（装→卸→幂等），
    // 端到端分支留给解锁环境；**绝不跳过卸载**（钩子挂着用户键盘就被锁了）。
    if crate::winsession::on_secure_desktop() {
        eprintln!("[hook] 安全桌面（锁屏/UAC）下跳过端到端退出键分支，只验生命周期");
        let un = crate::game_mode::uninstall();
        assert!(!un.installed, "卸载回报已安装——状态不一致");
        assert!(
            !crate::game_mode::is_active(),
            "卸载后 is_active() 仍为 true——钩子还挂着，用户键盘被锁"
        );
        let again = crate::game_mode::uninstall();
        assert!(!again.installed, "二次卸载不该报告已安装");
        assert!(!crate::game_mode::is_active(), "二次卸载后状态被改坏");
        return;
    }
    let stale = crate::game_mode::take_exit_requested(); // 排掉历史残留
    unsafe {
        synth_key(LCTRL, false);
        synth_key(LMENU, false);
        synth_key(LSHIFT, false);
        synth_key(Q, false); // 主键最后按下，与真实按键序一致
    }
    // 钩子回调靠**安装线程的消息循环**驱动，等待时必须泵消息——
    // 只 sleep 不泵的话，回调要等测试框架偶然帮忙泵一次才有机会跑，
    // 表现为「单跑常常过、全量跑时灵时不灵」（v0.34.0 实测到的 flaky）。
    let mut fired = false;
    for _ in 0..200 {
        unsafe { pump_messages() };
        if crate::game_mode::take_exit_requested() {
            fired = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let still_active = crate::game_mode::is_active();
    let un = crate::game_mode::uninstall();

    // ---- 4) 断言（钩子已卸）----
    if stale {
        eprintln!("[hook] 注意：测试开始前 EXIT_PENDING 已有残留（已排掉）");
    }
    assert!(
        fired,
        "端到端失败：合成了 Ctrl+Alt+Shift+Q，钩子却没置退出标志。"
    );
    assert!(
        still_active,
        "卸钩前钩子已停止——说明有别的路径提前卸载了它（生命周期泄漏）"
    );
    assert!(!un.installed, "卸载回报已安装——状态不一致");
    assert!(
        !crate::game_mode::is_active(),
        "卸载后 is_active() 仍为 true——钩子还挂着，用户键盘被锁"
    );
    // ---- 5) 幂等：再卸一次 ----
    let again = crate::game_mode::uninstall();
    assert!(!again.installed, "二次卸载不该报告已安装");
    assert!(!crate::game_mode::is_active(), "二次卸载后状态被改坏了");
    eprintln!("[hook] OK：装 → 退出键置位 → 卸 → 幂等，全链路通过");
}
