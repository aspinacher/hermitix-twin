//! vdd_control 的orchestrator段（按规则 22 从 vdd_control.rs 拆出）。

/// 自动安装配置：建虚拟显示器 + 设克隆拓扑。
///
/// 两步都是锁屏捕获的硬前提：
/// 1. CREATEMONITOR——没有虚拟屏，VDD 无帧可读；
/// 2. 克隆（Duplicate）拓扑——VDD 必须镜像物理屏，锁屏画面才到得了它
///    （实测依据见交接文档 §27.5：扩展拓扑下锁屏帧读不到）。
///
/// 返回 `(结果, 帧通道是否在线)`，让调用方能立刻回报「配好了没」。
pub fn auto_configure() -> (InstallOutcome, bool) {
    #[cfg(windows)]
    {
        // 0) 记录变更前的显示拓扑（设计 §6.3：会话结束要能恢复用户原配置）。
        //    写文件而非进程内变量——本函数在提权子进程里跑，父进程/后续会话还要用来恢复。
        let snap_path = hermitix_core::paths::topology_snapshot_path();
        match crate::display::snapshot_topology() {
            Some(s) => {
                if let Ok(json) = serde_json::to_string_pretty(&s) {
                    let _ = std::fs::write(&snap_path, json);
                    println!("已记录变更前拓扑：{:?}（主屏 {:?}）", s.mode, s.primary_gdi);
                }
            }
            None => {
                // 读不到拓扑：删掉可能存在的旧快照，避免用过期配置恢复。
                let _ = std::fs::remove_file(&snap_path);
                println!("未能读取当前拓扑——不记录快照（恢复将不可用）");
            }
        }

        // 0) 建屏前快照：diff 是认出新虚拟屏的唯一可靠方式
        //（GDI 设备名由枚举顺序决定，与驱动名无关）。
        let before: Vec<String> = crate::display::enumerate_displays()
            .iter()
            .map(|d| d.name.clone())
            .collect();

        // 1) 打开控制接口。
        let ch = match ControlChannel::open() {
            Ok(c) => c,
            Err(ControlError::NotFound) => {
                return (InstallOutcome::fail(tr!("vd.no_ctrl"), 3), false);
            }
            Err(e) => {
                return (
                    InstallOutcome::fail(trf!("vd.open_ctrl_fail", &[("e", &e.to_string())]), 1),
                    false,
                );
            }
        };

        // 2) 建虚拟显示器。
        let reply = match ch.command("CREATEMONITOR") {
            Ok(r) => r,
            Err(e) => {
                return (
                    InstallOutcome::fail(trf!("vd.createmon_fail", &[("e", &e.to_string())]), 1),
                    false,
                );
            }
        };
        println!("CREATEMONITOR: {reply}");

        // 3) 轮询等新屏出现（驱动注册 + 系统枚举需要时间；最长 10 秒）。
        let mut vdd_gdi: Option<String> = None;
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let after: Vec<String> = crate::display::enumerate_displays()
                .iter()
                .map(|d| d.name.clone())
                .collect();
            if let Some(gdi) = crate::display::pick_new_display(&before, &after) {
                vdd_gdi = Some(gdi);
                break;
            }
        }
        let Some(vdd_gdi) = vdd_gdi else {
            //   ① 驱动 CreateMonitor 对已存在的屏幂等成功（Monitor already exists）；
            //   ② EnumDisplayMonitors 是**会话相关**的——RDP/远程会话里枚举不到
            //      console 会话的 ZAK#### 虚拟屏（实测：RDP 里只见 Remote Display
            //      Adapter，而 WMI 里 ZAK2333 2560x1440 状态 OK）。
            // 两种情况下 CREATEMONITOR 都已成功下发、屏在系统里已建成，
            // 只是当前进程看不到。绝不再误报「未枚举到新虚拟屏」让用户反复重装。
            // 拓扑设置（设主屏 + 克隆）依赖 GDI 名，当前会话拿不到就跳过，
            // 如实说明；客户端连入时由运行时的 display 模块按实际会话处理。
            let online = crate::vdd_channel::VddChannel::probe().is_some();
            let detail = if online {
                "CREATEMONITOR 已下发且帧通道在线（虚拟屏已就绪）".to_string()
            } else {
                format!(
                    "CREATEMONITOR 已下发（回执：{reply}）；当前会话枚举不到虚拟屏 GDI 名（常见于 RDP/远程会话或虚拟屏已存在），跳过设主屏/克隆；虚拟屏由驱动侧维护，客户端连接后按实际会话生效"
                )
            };
            println!("{detail}");
            return (InstallOutcome::ok(detail), online);
        };

        //    客户端显式设置 → 用它；客户端「跟随流」→ 用主机流分辨率；
        //    两者都未设置 → 保持驱动默认（如实说明，不猜）。
        //    SETMODES 是尽力而为：个别驱动版本不支持时记录回执继续，
        //    克隆 + 主屏才是硬要求。
        let cfg = hermitix_core::Config::load();
        let target = cfg
            .client_display
            .profile
            .resolution
            .or(cfg.host_display.profile.resolution);
        let fps = cfg
            .client_display
            .profile
            .fps
            .or(cfg.host_display.profile.fps)
            .unwrap_or(60);
        let res_note;
        if let Some(r) = target {
            let cmd = format!("SETMODES {}x{}x{}", r.width, r.height, fps);
            match ch.command(&cmd) {
                Ok(reply) => {
                    println!("{cmd}: {reply}");
                    res_note = trf!(
                        "vd.res_client",
                        &[
                            ("w", &r.width.to_string()),
                            ("h", &r.height.to_string()),
                            ("f", &fps.to_string())
                        ]
                    );
                }
                Err(e) => {
                    println!("{cmd} 失败：{e}");
                    res_note = trf!("vd.res_default", &[("e", &e.to_string())]);
                }
            }
        } else {
            res_note = "分辨率保持驱动默认（客户端与主机均未显式设置）".into();
        }

        // 5) 克隆到物理屏（锁屏捕获前提：VDD 必须镜像物理屏）。
        let rep = crate::display::apply_display_mode(hermitix_core::DisplayMode::Duplicate);
        if !rep.applied {
            return (
                InstallOutcome::fail(trf!("vd.clone_fail", &[("d", &rep.detail)]), 1),
                crate::vdd_channel::VddChannel::probe().is_some(),
            );
        }

        //    物理屏只是镜像；登录屏/任务栏随之到虚拟屏，锁屏帧也到得了它）。
        if let Err(e) = crate::display::set_primary_display(&vdd_gdi) {
            return (
                InstallOutcome::fail(trf!("vd.clone_primary_fail", &[("e", &e.to_string())]), 1),
                crate::vdd_channel::VddChannel::probe().is_some(),
            );
        }

        // 7) 汇总。
        let online = crate::vdd_channel::VddChannel::probe().is_some();
        let detail = format!(
            "自动配置完成：虚拟屏 {vdd_gdi} 已设为主屏并克隆到物理屏，{res_note}，帧通道{}。",
            if online {
                "在线"
            } else {
                "暂未在线（可稍后用 vmouse/vdd driver 复核）"
            }
        );
        (InstallOutcome::ok(detail), online)
    }
    #[cfg(not(windows))]
    {
        (InstallOutcome::fail(tr!("vd.non_win"), 0), false)
    }
}
/// 未提权时的人话提示（UI 与 CLI 共用同一句，避免两处措辞不一致）。
pub const NEED_ADMIN: &str =
    "需要管理员权限：请在开始菜单右键本程序 → 以管理员身份运行，然后重试。";

///
/// 但 `IddCxMonitorArrival` 返 0xC000000D（INVALID_DATA）——屏在驱动层建成、系统拒绝挂载。
/// 此时再点「一键配置」只会重复同一个失败，横幅必须把真相说明白，
/// 而不是把用户推进一个必败的循环。
pub fn frame_channel_hint(
    display_installed: bool,
    control_ready: bool,
    channel_online: bool,
) -> String {
    if channel_online {
        return String::new();
    }
    if !display_installed {
        // 词条化（低-7 F 连带）：本函数唯一生产消费点是 report.rs 的横幅正文
        // prompt_body，en 环境不得漏中文；zh 输出与旧字面量逐字一致。
        return tr!("driver.prompt.hint_driver_missing");
    }
    if !control_ready {
        return tr!("driver.prompt.not_activated");
    }
    // 包在、接口在、通道不在 = 屏建了但系统没挂载（arrival 被拒）
    tr!("driver.prompt.hint_not_mounted")
}
/// 驱动管理操作（UI 子线程与 CLI 共用的唯一入口）。
///
/// op 取 install / reinstall / config / restore / install_display /
/// reinstall_display / install_all；返回 (人话结果, 是否成功)。
/// install_display / reinstall_display 是**显示器单驱动的完整链**（装 → 等接口 →
///
/// **UI 不自己拼流程**：CLI 与 UI 必须走同一条实现，
/// 否则改一处忘一处，两处行为就漂移（本项目已多次踩过）。
pub fn run_driver_op(op: &str) -> (String, bool) {
    #[cfg(windows)]
    {
        match op {
            "install" => {
                if !is_elevated() {
                    return (NEED_ADMIN.to_string(), false);
                }
                // 时直接返回成功，绝不重装设备。
                // 重装期间控制接口会短暂消失 → install_all 第 ③ 步 config 撞上这个
                // 窗口报「控制接口不存在」→ 用户越点「一键安装」越坏。
                // 真正需要换包时用 reinstall（显式先卸后装）。
                if control_interface_present() && probe_driver().package_registered {
                    return (
                        "显示器驱动已安装且控制接口在线——跳过重装（如需换包请用「重装」）".into(),
                        true,
                    );
                }
                let Some(inf) = bundled_inf_path() else {
                    return (
                        "找不到随包分发的 ZakoVDD.inf——无法自包含安装。".into(),
                        false,
                    );
                };
                // 旧逻辑 install_is_upgrade → unregister_all_copies 会**卸掉当前设备
                // 同一条 install_all 链的第 ③ 步 config「控制接口不存在」→ 用户看到
                // 「驱动还是装不上」。SetupCopyOEMInf 本身幂等（同内容不重复添加），
                // 不同内容的新 INF 会生成新副本；旧副本留着不影响当前绑定。
                // 清理旧副本改由用户显式 uninstall 完成（那里才该卸）。
                let r1 = register_driver_package(&inf.display().to_string());
                if !r1.ok {
                    return (r1.detail, false);
                }
                let r2 = install_device("Root\\ZakoVDD");
                if !r2.ok {
                    return (
                        trf!("vd.partial", &[("a", &r1.detail), ("b", &r2.detail)]),
                        false,
                    );
                }
                (format!("{}；{}", r1.detail, r2.detail), true)
            }
            "reinstall" => {
                if !is_elevated() {
                    return (NEED_ADMIN.to_string(), false);
                }
                // 先卸；卸不动不阻断（本来就没装也要能装上）。
                let u = unregister_driver_package("");
                let Some(inf) = bundled_inf_path() else {
                    return (
                        "找不到随包分发的 ZakoVDD.inf——无法自包含安装。".into(),
                        false,
                    );
                };
                let r1 = register_driver_package(&inf.display().to_string());
                if !r1.ok {
                    return (
                        trf!("vd.reg_fail", &[("a", &u.detail), ("b", &r1.detail)]),
                        false,
                    );
                }
                let r2 = install_device("Root\\ZakoVDD");
                if !r2.ok {
                    return (
                        trf!("vd.but", &[("a", &r1.detail), ("b", &r2.detail)]),
                        false,
                    );
                }
                (format!("{}；{}；{}", u.detail, r1.detail, r2.detail), true)
            }
            // 恢复 auto_configure 之前记录的拓扑（设计 §6.3 的「结束恢复」）。
            "restore" => {
                let snap_path = hermitix_core::paths::topology_snapshot_path();
                let Ok(text) = std::fs::read_to_string(&snap_path) else {
                    return (
                        "没有可恢复的拓扑快照（未做过自动配置，或快照已删）".into(),
                        true,
                    );
                };
                let Ok(snap) = serde_json::from_str::<crate::display::TopologySnapshot>(&text)
                else {
                    return (
                        trf!(
                            "vd.snap_corrupt",
                            &[("p", &(snap_path.display()).to_string())]
                        ),
                        false,
                    );
                };
                match crate::display::restore_topology(&snap) {
                    Ok(()) => {
                        let _ = std::fs::remove_file(&snap_path);
                        (
                            trf!("vd.restored", &[("m", &format!("{:?}", snap.mode))]),
                            true,
                        )
                    }
                    Err(e) => (e, false),
                }
            }
            "config" => {
                if !is_elevated() {
                    return (NEED_ADMIN.to_string(), false);
                }
                let (r, _online) = auto_configure();
                (r.detail, r.ok)
            }
            //
            "uninstall" => {
                if !is_elevated() {
                    return (NEED_ADMIN.to_string(), false);
                }
                let r = unregister_all_copies("ZakoVDD");
                let mut lines: Vec<String> = vec![r.detail.clone()];
                if r.ok {
                    let d = remove_installed_dll("ZakoVDD.dll");
                    lines.push(d.detail);
                }
                (lines.join("\n"), r.ok)
            }
            // **显示器驱动完整安装链**（① 装 → ①b store 核对 → ② 等接口 → ③ 建屏
            "install_display" | "reinstall_display" | "install_all" => {
                let first = if op == "reinstall_display" {
                    "reinstall"
                } else {
                    "install"
                };
                let mut steps: Vec<String> = Vec::new();
                let a = run_driver_op(first);
                steps.push(trf!("vd.step_disp", &[("d", &a.0)]));
                if !a.1 {
                    return (trf!("vd.stuck1", &[("s", &steps.join("\n"))]), false);
                }
                let copies = store_copies_in(std::path::Path::new(DRIVER_STORE), "ZakoVDD");
                if copies.is_empty() {
                    return (
                        format!(
                            "{}\n（卡在第 ①b 步：驱动存储里没有 ZakoVDD 副本）",
                            steps.join("\n")
                        ),
                        false,
                    );
                }
                let dirs: Vec<&str> = copies.iter().map(|c| c.dir_name.as_str()).collect();
                steps.push(format!(
                    "①b store 核对：{} 个副本 {}",
                    copies.len(),
                    dirs.join("、")
                ));
                let (ready, wdetail) =
                    wait_control_interface_ready(std::time::Duration::from_secs(20));
                steps.push(trf!("vd.step_ctrl", &[("d", &wdetail)]));
                if !ready {
                    return (
                        format!(
                            "{}\n（卡在第 ② 步：接口没就绪就没有后续 ✓）",
                            steps.join("\n")
                        ),
                        false,
                    );
                }
                let b = run_driver_op("config");
                steps.push(trf!("vd.step_monitor", &[("d", &b.0)]));
                if !b.1 {
                    return (trf!("vd.stuck3", &[("s", &steps.join("\n"))]), false);
                }
                // ③b 帧通道复检：config 返回 ok 只代表调用没报错。
                // 帧通道（Global\ZakoVDD_Meta_*）是驱动在 **swapchain assign 后**才
                // 创建的（SharedFrameExporter::PushFrame → EnsureSharedTexture），
                // 也就是**用户开启共享、Windows 投递第一帧之后**才存在。
                // 安装阶段没有 swapchain → 帧通道必然离线，这是设计正常态，
                let chan = crate::vdd_channel::VddChannel::probe();
                match chan {
                    Some(slots) => {
                        steps.push(trf!("vd.step_frames", &[("s", &slots.to_string())]));
                    }
                    None => {
                        steps.push(
                            "③b 帧通道：未在线（正常——帧通道在开启共享后才建立；不影响驱动安装）"
                                .to_string(),
                        );
                    }
                }
                if op != "install_all" {
                    return (steps.join("\n"), true);
                }
                let c = crate::vmouse_bridge::install();
                steps.push(trf!("vd.step_mouse", &[("d", &c.0)]));
                if !c.1 {
                    return (steps.join("\n"), false);
                }
                let (online, why) = crate::vmouse_bridge::VmouseBridge::probe_reason();
                steps.push(trf!("vd.step_mouse_check", &[("w", &why)]));
                // CM_PROB_FAILED_START：DLL 刚落地，UMDF 宿主需重启才重载）不该
                // 把整条链判成失败，否则用户看到「装不上」而其实显示器早已可用。
                // 成功时照常报成功；失败时成功返回 + 明确提示「重启后生效」。
                if online {
                    (steps.join("\n"), true)
                } else {
                    steps.push(
                        // （Status=OK / CM_PROB_NONE，WUDFHost 也加载了 DLL），
                        // 生效」会误导用户去重启，而重启并不会改变结果。
                        "⑥ 汇总：显示器驱动已就绪（虚拟屏已建成）。虚拟鼠标驱动已安装且设备已启动，但驱动未注册 HID 设备接口，暂不可用（需上游驱动补 WdfDeviceCreateDeviceInterface，重装/重启均无效）。"
                            .to_string(),
                    );
                    (steps.join("\n"), true)
                }
            }
            other => (trf!("vd.unknown_op", &[("o", other)]), false),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = op;
        ("驱动管理仅 Windows 可用。".into(), false)
    }
}

#[cfg(windows)]
pub fn self_heal_display() -> String {
    let r = probe_driver();
    if r.package_registered && r.control_ready {
        return r.summary();
    }
    let (text, ok) = run_driver_op_elevated("install_display");
    let after = probe_driver();
    if ok && after.control_ready {
        after.summary()
    } else {
        format!("自动修复未完成：{text}")
    }
}

#[cfg(not(windows))]
pub fn self_heal_display() -> String {
    "驱动管理仅 Windows 可用。".into()
}

// ================= 按规则 22 拆出的子模块（公开路径经 re-export 不变） =================
mod ioctl;
pub use self::ioctl::*;
mod report;
#[cfg(test)]
mod report_tests;
pub use self::report::*;
mod cert;
mod elevated;
mod install;
#[cfg(test)]
mod install_tests;
mod uninstall;
pub use self::cert::*;
pub use self::elevated::*;
pub use self::install::*;
pub use self::uninstall::*;
mod cli;
#[cfg(test)]
mod cli_tests;
pub use self::cli::*;

/// 以管理员身份重启自己（runas），把当前参数（含 --result）原样带上。
///
/// 与 vmouse 侧的 `elevate_self` 同构：驱动能力必须由程序自己提权重启提供，
/// 导致一键安装弹不出 UAC）。
#[cfg(windows)]
fn elevate_self(args: &[String]) -> i32 {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("取自身路径失败：{e}");
            return 1;
        }
    };
    // 跳过 argv[0]（本进程路径），只带子命令与参数。
    let param = HSTRING::from(args[1..].join(" "));
    let file = HSTRING::from(exe.as_os_str().to_string_lossy().to_string());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpParameters: windows::core::PCWSTR(param.as_ptr()),
        lpVerb: windows::core::w!("runas"),
        fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok.is_ok() {
        // 等提权子进程干完（它会把结果写进 --result 指定的文件）。
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::WaitForSingleObject;
        let wait = unsafe { WaitForSingleObject(info.hProcess, 180_000) };
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(info.hProcess) };
        if wait != WAIT_OBJECT_0 {
            eprintln!("等待提权操作超时");
            return 1;
        }
        // 本机 ShellExecuteExW(runas) 会返回成功、子进程句柄也会 signaled，
        let result_done = args
            .windows(2)
            .find(|w| w[0] == "--result")
            .map(|w| std::path::Path::new(&w[1]).exists())
            .unwrap_or(false);
        if result_done {
            println!("已请求管理员权限并完成（结果见 --result 文件）");
            return 0;
        }
        eprintln!("提权通道未真正执行（ShellExecute runas 返回成功但目标程序未运行；");
        eprintln!("本机 UAC/组策略可能禁用了该提权路径）。请用管理员身份打开终端再执行。");
        1
    } else {
        let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
        let why = if code == 1223 {
            "用户取消了提权（UAC 点了取消）"
        } else {
            "提权启动失败"
        };
        eprintln!("{why}（win32={code}）");
        1
    }
}

#[cfg(not(windows))]
fn elevate_self(_args: &[String]) -> i32 {
    eprintln!("非 Windows 平台");
    1
}

use crate::{tr, trf};
#[cfg(test)]
mod tests {

    use super::frame_channel_hint;

    #[test]
    fn unregister_calls_must_use_published_name() {
        let src = include_str!("vdd_control.rs");
        let bad = src
            .lines()
            .filter(|l| {
                let t = l.trim();
                t.starts_with("unregister_driver_package(")
                    && !t.contains("&published")
                    && !t.contains("unregister_driver_package(\"\")")
            })
            .collect::<Vec<_>>();
        assert!(
            bad.is_empty(),
            "卸载驱动包只能用发布名或空参（由 probe 推导）✓，不得传原始 INF 名 ✓：{bad:?}"
        );
    }

    #[test]
    fn online_gives_no_hint() {
        assert_eq!(frame_channel_hint(true, true, true), "");
    }

    #[test]
    fn not_installed_is_plain() {
        assert_eq!(frame_channel_hint(false, false, false), "驱动未安装");
    }

    #[test]
    fn installed_but_control_down_needs_activate() {
        let h = frame_channel_hint(true, false, false);
        assert!(h.contains("未激活"), "got: {h}");
    }

    /// 本机实测状态：包在、接口在、通道不在 → 必须点明「屏建了但系统没挂载」，
    /// 给重启建议，而不是让用户反复点注定失败的配置。
    #[test]
    fn control_up_channel_down_blames_arrival() {
        let h = frame_channel_hint(true, true, false);
        assert!(h.contains("未挂载"), "got: {h}");
        assert!(h.contains("重启"), "got: {h}");
        assert!(!h.contains("未激活"), "不能和另一种状态混淆: {h}");
    }
}
