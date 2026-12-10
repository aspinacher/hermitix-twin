//! report.rs 的单元测试（规则 22 拆出：母件 ≤800 行）。
//!
//! 覆盖：store 副本枚举（不跨 INF 串味）、发布名探测、install_verdict 三态、
//! summary 三档、版本链断格机检、错误码带下一步。
//! 母模块（report）经 `vdd_control` 的 re-export 可见。

/// 造假一个 DriverStore 拷贝：`<inf>_amd64_<hash>\<inf>.inf`。
fn fake_store(root: &std::path::Path, inf: &str, suffix: &str, content: &str) {
    let d = root.join(format!("{inf}.inf_amd64_{suffix}"));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join(format!("{inf}.inf")), content).unwrap();
}

/// 反例（2026-12-11 独立复核中等项 ✓）：「包在 + 节点在 + **接口不在**」时
/// `summary()` **不得**建议「一键创建」✓ —— 那条路此刻打不开控制接口 ✗ 必败 ✗。
/// 必须指向重装/重启 ✓。（`StartupCheck` 早有 control_ready ✓ 本处补齐同源 ✓）
#[test]
fn summary_blames_control_not_channel_when_interface_absent() {
    let r = DriverReport {
        package_registered: true,
        driver_version: "1.0.0".into(),
        bundled_inf_present: true,
        frame_channel_online: false,
        control_ready: false,
        ..Default::default()
    };
    let s = r.summary();
    assert!(
        s.contains("控制接口") && (s.contains("重装") || s.contains("重启")),
        "接口不在必须指向重装/重启 ✓：{s}"
    );
    assert!(
        !s.contains("一键创建"),
        "接口不在时不得建议一键创建 ✓（那条路必败 ✗）：{s}"
    );
}

/// 正例：接口就绪 + 通道不在 → 才建议建屏 ✓（这条路此刻**有效** ✓）。
#[test]
fn summary_suggests_create_when_control_ready() {
    let r = DriverReport {
        package_registered: true,
        driver_version: "1.0.0".into(),
        bundled_inf_present: true,
        frame_channel_online: false,
        control_ready: true,
        ..Default::default()
    };
    let s = r.summary();
    assert!(s.contains("一键创建"), "接口就绪才建议建屏 ✓：{s}");
}

/// 正例：`published_name_for_in` 按 INF 名取**该包自己的**发布名 ✓ ——
/// 不得把 zakovdd 的发布名返给 zakovirtualmouse ✗（2026-12-11 vmouse 侧
/// 同型缺陷的根因 ✓：不同驱动包必须各自探测 ✓）。
#[test]
fn published_name_for_in_filters_by_inf_name() {
    let tmp = std::env::temp_dir().join(format!("pubname-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    fake_store(&tmp, "ZakoVDD", "aaaa1111", "x");
    fake_store(&tmp, "ZakoVirtualMouse", "bbbb2222", "y");
    let vdd = published_name_for_in(&tmp, "ZakoVDD");
    let vm = published_name_for_in(&tmp, "ZakoVirtualMouse");
    assert!(
        vdd.to_lowercase().contains("zakovdd.inf_"),
        "应取到 VDD 包：{vdd}"
    );
    assert!(
        vm.to_lowercase().contains("zakovirtualmouse.inf_"),
        "应取到鼠标包：{vm}"
    );
    assert_ne!(vdd, vm, "两个包必须各自取到自己的 ✓ 不得混用 ✗");
    // 便捷包装（DRIVER_STORE 真值 ✓）必须与可测变体同口径 ✓ —— 它现仅供
    // 测试/诊断 ✓（生产走 unregister_all_copies ✓）→ 本断言守住它没烂 ✗。
    let real = published_name_for("ZakoVirtualMouse");
    assert!(
        real.is_empty() || real.to_lowercase().contains("zakovirtualmouse.inf_"),
        "便捷包装必须按 INF 名取 ✓（不得返回显示器包 ✗）：{real}"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

use super::{
    published_name_for, published_name_for_in, DriverReport, InstallVerdict, StartupCheck,
};

/// 全就绪（2026-12-07 之前的理想态）。
const ALL_ON: StartupCheck = StartupCheck {
    display_installed: true,
    display_can_install: true,
    display_channel_online: true,
    mouse_installed: true,
    display_control_ready: true,
};

#[test]
fn all_ready_install_verdict_is_success() {
    // 两驱动齐备且帧通道在线 ✓ → 才配得上「安装成功」✓。
    assert_eq!(ALL_ON.install_verdict(), InstallVerdict::Succeeded);
}

/// 反例：**只注册了包、设备没起来、鼠标也没装** ✓ → 必须判失败 ✓。
///
/// 这条正是用户实测缺口 ✓：旧逻辑在这里也显示「完成」✓ → 用户以为装好了 ✓。
#[test]
fn registered_but_device_absent_is_not_success() {
    let c = StartupCheck {
        display_installed: true,
        display_can_install: true,
        display_channel_online: false,
        mouse_installed: false,
        display_control_ready: false,
    };
    assert_eq!(
        c.install_verdict(),
        InstallVerdict::Failed,
        "包注册 ≠ 安装成功 ✓：设备不在线 ✓ → 不得显示成功 ✓"
    );
}

/// 反例：一个到位、另一个没到位 ✓ → 部分完成 ✓ 并指明缺哪个 ✓。
#[test]
fn one_driver_in_place_is_partly_done() {
    let only_mouse = StartupCheck {
        display_installed: false,
        display_can_install: true,
        display_channel_online: false,
        mouse_installed: true,
        display_control_ready: false,
    };
    assert_eq!(
        only_mouse.install_verdict(),
        InstallVerdict::PartlyDone("虚拟显示器驱动".into())
    );
    let only_display = StartupCheck {
        display_installed: true,
        display_can_install: true,
        display_channel_online: true,
        mouse_installed: false,
        display_control_ready: true,
    };
    assert_eq!(
        only_display.install_verdict(),
        InstallVerdict::PartlyDone("虚拟鼠标驱动".into())
    );
}

/// 正例：显示驱动齐但缺鼠标 ✓ 也不得报成功 ✓（用户要求两驱动分开看 ✓）。
#[test]
fn success_requires_both_drivers() {
    assert_ne!(ALL_ON.install_verdict(), InstallVerdict::Failed);
    let missing_mouse = StartupCheck {
        mouse_installed: false,
        ..ALL_ON
    };
    assert_ne!(missing_mouse.install_verdict(), InstallVerdict::Succeeded);
}

/// 反例（2026-12-11 独立复核高危 A ✓）：**控制接口不在时不得判显示器侧就绪** ✓
/// —— 否则界面说「还差虚拟鼠标驱动」✓ 而 banner body 说「已注册但未激活
/// 需先重装」✗ → 自相矛盾 ✓ → 用户被误导点错按钮 ✗。
#[test]
fn verdict_requires_control_ready_not_just_registered() {
    let c = StartupCheck {
        display_installed: true,
        display_can_install: true,
        display_channel_online: false,
        mouse_installed: true,
        display_control_ready: false,
    };
    assert_eq!(
        c.install_verdict(),
        InstallVerdict::PartlyDone("虚拟显示器驱动".into()),
        "接口不在 = 显示器侧未就绪 ✓ 不得因为鼠标装好就报成功 ✗"
    );
    // 同一状态的提示必须指向重装/激活 ✓ 而不是建屏 ✗。
    let body = c.prompt_body();
    assert!(
        body.contains("重装") || body.contains("激活"),
        "prompt_body 必须指向重装/激活 ✓：{body}"
    );
}

#[test]
fn all_ready_needs_no_prompt() {
    assert!(!ALL_ON.needs_prompt());
    assert!(ALL_ON.ops().is_empty());
    assert!(ALL_ON.prompt_body().is_empty());
}

#[test]
fn fresh_machine_prompts_install_plus_config() {
    // 全新机器：显示驱动没装、鼠标没装 → 装包 + 建屏 + 鼠标三步。
    let c = StartupCheck {
        display_installed: false,
        display_can_install: true,
        display_channel_online: false,
        mouse_installed: false,
        display_control_ready: true,
    };
    assert!(c.needs_prompt());
    assert_eq!(c.ops(), vec!["vdd:install", "vdd:config", "vmouse:install"]);
    assert_eq!(c.cta_label(), "一键安装并配置");
    assert!(c.prompt_body().contains("UAC"));
}

#[test]
fn installed_but_channel_offline_prompts_config() {
    // 真机当前状态（2026-12-07 实测）：驱动已注册、帧通道离线、鼠标未装。
    let c = StartupCheck {
        display_installed: true,
        display_can_install: true,
        display_channel_online: false,
        mouse_installed: false,
        display_control_ready: true,
    };
    assert!(c.needs_prompt());
    assert!(c.display_monitor_missing());
    assert_eq!(c.ops(), vec!["vdd:config", "vmouse:install"]);
    assert!(c.prompt_body().contains("锁屏"));
}

#[test]
fn monitor_only_cta_is_open_virtual_screen() {
    let c = StartupCheck {
        display_installed: true,
        display_can_install: true,
        display_channel_online: false,
        mouse_installed: true,
        display_control_ready: true,
    };
    assert_eq!(c.ops(), vec!["vdd:config"]);
    assert_eq!(c.cta_label(), "开启虚拟屏");
}

#[test]
fn mouse_only_cta_is_install_mouse() {
    let c = StartupCheck {
        display_installed: true,
        display_can_install: true,
        display_channel_online: true,
        mouse_installed: false,
        display_control_ready: true,
    };
    assert_eq!(c.ops(), vec!["vmouse:install"]);
    assert_eq!(c.cta_label(), "安装鼠标驱动");
    assert!(c.prompt_body().contains("HID"));
}

/// 2026-12-07 真机状态：包已注册、控制接口不在（驱动没跑）→ 必须先 install 再 config。
#[test]
fn registered_but_control_down_needs_install_then_config() {
    let c = StartupCheck {
        display_installed: true,
        display_can_install: true,
        display_channel_online: false,
        mouse_installed: true,
        display_control_ready: false,
    };
    assert!(c.display_needs_activate());
    assert!(c.needs_prompt());
    assert_eq!(c.ops(), vec!["vdd:install", "vdd:config"]);
    assert!(c.prompt_body().contains("未激活"));
}

/// 控制接口在、只是没建屏 → 只 config，不 install。
#[test]
fn control_up_but_no_monitor_needs_config_only() {
    let c = StartupCheck {
        display_installed: true,
        display_can_install: true,
        display_channel_online: false,
        mouse_installed: true,
        display_control_ready: true,
    };
    assert!(!c.display_needs_activate());
    assert_eq!(c.ops(), vec!["vdd:config"]);
}
#[test]
fn no_bundled_inf_gives_no_install_prompt() {
    // 随包 INF 不在（装不了）时不该弹安装提示——给了也没行动可点。
    let c = StartupCheck {
        display_installed: false,
        display_can_install: false,
        display_channel_online: false,
        mouse_installed: true,
        display_control_ready: true,
    };
    assert!(!c.needs_prompt());
    assert!(c.ops().is_empty());
}

#[test]
fn installed_with_online_channel_is_not_monitor_missing() {
    assert!(!ALL_ON.display_monitor_missing());
    assert!(!ALL_ON.display_missing());
    assert!(!ALL_ON.mouse_missing());
}
