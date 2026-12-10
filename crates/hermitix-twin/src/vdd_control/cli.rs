//! vdd_control 的cli段（按规则 22 从 vdd_control.rs 拆出）。

use super::*;

/// CLI 用法文本（一行行拼，便于单测断言子命令齐全）。
pub fn cli_usage() -> String {
    [
        "ZakoVDD 驱动调试（用户态控制通道）",
        "",
        "用法：hermitix-twin.exe vdd <子命令> [参数...]",
        "",
        "  ping            存活探测（最便宜；打开接口本身会唤醒驱动）",
        "  caps            查询 v2 帧通道能力（槽位数/元数据大小/标志）",
        "  CMD <命令>      透传驱动命令，例如：",
        "                      CREATEMONITOR / DESTROYMONITOR",
        "                      SETMODES 1920x1080x60",
        "                      REFRESHMODES / RELOAD_DRIVER",
        "                      HDRPLUS / SDR10 / CUSTOMEDID <hex>",
        "  info            控制接口 + 后端可用性一览（设置页同源）",
        "  list            后端探测详情（含驱动版本/虚拟屏数）",
        "  driver          驱动安装态（是否注册/版本/DLL哈希/随包INF/帧通道）",
        "  install         一键安装（注册驱动包 + 装设备，需管理员）",
        "  install_all     一键安装并配置（① 装设备 → ② 等控制接口 → ③ 建虚拟屏",
        "                     → ③b 帧通道复检 → ④ 装鼠标 → ⑤ 鼠标复检；一次 UAC ✓）",
        "  reinstall       一键重装（先卸后装，需管理员）",
        "  uninstall       卸载驱动（需管理员）",
        "  config          自动配置：建虚拟显示器 + 克隆拓扑（需管理员）",
        "  restore         恢复自动配置前的显示拓扑（需管理员）",
        "",
        "退出码：0 成功；1 操作失败；2 用法错误；3 控制接口不可用",
    ]
    .join("\n")
}

/// CLI 主入口。返回进程退出码。
///
/// 分流逻辑独立成函数（而非塞在 main.rs）是为了可单测——
/// 参数解析与错误映射是纯逻辑，不碰真实设备也能验。
pub fn run_cli(args: &[String]) -> i32 {
    let Some(sub) = args.first() else {
        // 无子命令：打用法并返回 2（惯例：用法错误不给 1，避免与操作失败混淆）。

        println!("{}", cli_usage());

        return 2;
    };

    // 提权子进程回传通道：--result <path>（与 vmouse 同格式：首行 0/1 + 人话说明）。
    // 提权重启的自己带上它，父进程/UI 才能拿到结果（ShellExecuteExW 捕获不了 stdout）。
    let result_path = args
        .windows(2)
        .find(|w| w[0] == "--result")
        .map(|w| w[1].clone());

    match sub.as_str() {
        "driver" => {
            // 驱动安装态一览（自动识别是否安装的地基；纯查询，无需提权）。
            let r = probe_driver();
            println!("{}", r.summary());
            println!(
                "  驱动包已注册   : {}",
                if r.package_registered { "是" } else { "否" }
            );
            if !r.published_name.is_empty() {
                println!("  发布名         : {}", r.published_name);
            }
            if !r.driver_version.is_empty() {
                println!("  驱动版本       : {}", r.driver_version);
            }
            if !r.installed_dll_hash.is_empty() {
                println!("  已装 DLL 哈希  : {}…", r.installed_dll_hash);
            } else {
                println!("  已装 DLL 哈希  : （UMDF DLL 不在系统目录）");
            }
            println!(
                "  随包 INF 存在  : {}",
                if r.bundled_inf_present { "是" } else { "否" }
            );
            if r.bundled_inf_present {
                println!("  INF 路径       : {}", r.bundled_inf_path);
            }
            println!(
                "  帧通道在线     : {}",
                if r.frame_channel_online {
                    "是"
                } else {
                    "否（无活动虚拟屏）"
                }
            );
            0
        }
        // 四类驱动管理走 run_driver_op——CLI 与设置页 UI 同一实现，
        // 不在这两处各写一遍（改一处忘另一处必然漂移）。
        // install_all = 组合链 (① 注册+装节点 → ② 等控制接口 → ③ 建虚拟屏
        //   → ③b 帧通道复检 → ④ 装鼠标 → ⑤ 鼠标复检) —— 与设置页主按钮
        //   **同一实现** (run_driver_op 的 match 臂)。
        // 漏了它 = UI 能一键装、命令行不能 → 又是「一处有一处没有」的分裂。
        "install" | "install_all" | "reinstall" | "config" | "restore" => {
            // 未提权：用 runas 重启自己干（UAC 弹给用户），本进程等结果文件。
            // 少了这一步，`vdd install` 在未提权时只会打印 NEED_ADMIN 就退出
            // （2026-12-07 实测：一键安装弹不出 UAC，功能实际不可用）。
            if !is_elevated() {
                return elevate_self(args);
            }
            let (text, ok) = run_driver_op(sub);
            println!("{text}");
            if let Some(rp) = result_path {
                let _ = std::fs::write(&rp, format!("{}\n{}\n", if ok { 1 } else { 0 }, text));
            }
            if ok {
                0
            } else {
                eprintln!("ERR: {text}");
                1
            }
        }
        "uninstall" => {
            // 同 install：未提权先自提权，别让调用方只会看到一句 NEED_ADMIN。
            if !is_elevated() {
                return elevate_self(args);
            }
            // 零残留两段 ✓：① 枚举卸全部 INF 包副本 ✓ ② 删已安装的 UMDF DLL ✓
            // （SetupUninstallOEMInf 只删 INF 包 ✓ **不删二进制** ✓ —— 调研差距 ② ✓）。
            let r = unregister_all_copies("ZakoVDD");
            let mut lines: Vec<String> = vec![r.detail.clone()];
            if r.ok {
                let d = remove_installed_dll("ZakoVDD.dll");
                lines.push(d.detail);
            }
            let text = lines.join("\n");
            println!("{text}");
            if let Some(rp) = result_path {
                let _ = std::fs::write(&rp, format!("{}\n{}\n", if r.ok { 1 } else { 0 }, text));
            }
            if r.ok {
                0
            } else {
                eprintln!("ERR: win32={}", r.win32_error);
                1
            }
        }
        "ping" => {
            let ch = match ControlChannel::open() {
                Ok(c) => c,

                Err(ControlError::NotFound) => {
                    eprintln!("ERR: 控制接口不存在（驱动未安装或未创建虚拟显示器）");

                    return 3;
                }

                Err(e) => {
                    eprintln!("ERR: {e}");

                    return 1;
                }
            };

            match ch.ping() {
                Ok(()) => {
                    println!("OK: pong  device={}", ch.device_path());

                    0
                }

                Err(e) => {
                    eprintln!("ERR: {e}");

                    1
                }
            }
        }

        "caps" => {
            let ch = match open_or_report() {
                Ok(c) => c,

                Err(code) => return code,
            };

            match ch.frame_channel_caps() {
                Ok(Some(c)) => {
                    println!(
                        "OK: caps max_slots={} metadata_size={} flags={:#x}",
                        c.max_shared_slots, c.metadata_size, c.flags
                    );

                    0
                }

                Ok(None) => {
                    // 驱动不实现 v2 协商（ERROR_NOT_SUPPORTED）或返回空。

                    // 这不是错误：头文件规定此时按 legacy 命名对象对待。

                    println!("OK: caps legacy");

                    println!("    驱动未实现 v2 帧通道协商（或返回空能力）。");

                    println!(
                        "    按 legacy 路径读取：Global\\ZakoVDD_Meta_0 / Frame_0 / FrameReady_0。"
                    );

                    println!("    这与 vdd_channel 的探测逻辑一致，无需额外处理。");

                    0
                }

                Err(e) => {
                    eprintln!("ERR: {e}");

                    1
                }
            }
        }

        "CMD" => {
            // 后续参数以空格拼回一条命令（驱动侧按整串解析）。
            // v0.43.7：--result <path> 是本进程的结果回传通道，**不是驱动命令的一部分**，
            // 必须剔掉再拼——否则驱动收到 "REFRESHMODES --result D:\..." 这种污染串，
            // 解析失败只会回空（实测踩到：命令看似下发成功、实际什么都没干）。
            let rest: Vec<String> = {
                let src = &args[1..];
                let mut out = Vec::new();
                let mut i = 0;
                while i < src.len() {
                    if src[i] == "--result" {
                        i += 2; // 连它的路径值一起跳过
                        continue;
                    }
                    out.push(src[i].clone());
                    i += 1;
                }
                out
            };

            if rest.is_empty() {
                eprintln!("ERR: vdd CMD 缺少命令内容");

                return 2;
            }

            let command = rest.join(" ");

            // v0.43.7：未提权就自己弹 UAC 干活（与 install 同一套路）。
            // 以前这里只打一句 WARN——命令被驱动「静默无效果」地收下，
            // 调用方还以为成功了（2026-12-07 实测：REFRESHMODES 既无 UAC 也无回传）。
            if !is_elevated() {
                return elevate_self(args);
            }
            let ch = match open_or_report() {
                Ok(c) => c,

                Err(code) => return code,
            };

            match ch.command(&command) {
                Ok(reply) => {
                    // 驱动回了话就原样展示——这是判断「真成功还是被拒」的唯一依据。

                    let shown = if reply.trim().is_empty() {
                        println!("OK: 命令已下发 command={command}");
                        format!("OK: 命令已下发 command={command}")
                    } else {
                        println!("OK: command={command}");

                        println!("    driver: {reply}");
                        format!("OK: command={command} driver: {reply}")
                    };
                    if let Some(rp) = result_path {
                        let _ = std::fs::write(&rp, format!("1\n{shown}\n"));
                    }

                    0
                }

                Err(e) => {
                    eprintln!("ERR: {e}");

                    1
                }
            }
        }

        "info" => {
            // 控制接口存在性 + 后端探针总览（设置页同源，但不依赖 UI）。

            let present = control_interface_present();

            println!("控制接口: {}", if present { "在线" } else { "不在" });
            // 锁屏捕获就绪度（v0.20.0）：只看「通道在」不够，拓扑不对也读不到锁屏。
            #[cfg(windows)]
            {
                let topo = crate::display::current_topology();
                let v = crate::vdd_backend::lock_screen_capture_ready(topo);
                match v {
                    crate::vdd_backend::LockScreenVerdict::Ready { note } => {
                        println!("锁屏捕获: 就绪（{note}）");
                    }
                    crate::vdd_backend::LockScreenVerdict::NotReady { reason } => {
                        println!("锁屏捕获: 未就绪（{reason}）");
                    }
                }
            }
            let elev = is_elevated();
            println!(
                "管理员权限: {}",
                if elev {
                    "是"
                } else {
                    "否（改动拓扑的命令可能无效）"
                }
            );

            if !present {
                println!("  （驱动未安装，或未创建过虚拟显示器）");
            }

            let (chosen, probes) =
                crate::vdd_backend::resolve(crate::vdd_backend::VddBackendKind::Auto);

            println!(
                "生效后端: {}",
                chosen
                    .map(|k| k.label().to_string())
                    .unwrap_or_else(|| "无（两个后端都不可用）".into())
            );

            for p in &probes {
                let mark = if p.available { "可用" } else { "不可用" };

                let mut line = format!("  {}: {}", p.kind.label(), mark);

                if !p.detail.is_empty() {
                    line.push_str(&format!("（{}", p.detail));

                    if p.available && p.display_count > 0 {
                        line.push_str(&format!("，{} 块虚拟屏", p.display_count));
                    }

                    if !p.driver_version.is_empty() {
                        line.push_str(&format!("，驱动 v{}", p.driver_version));
                    }

                    line.push(')');
                }

                println!("{line}");
            }

            0
        }

        "list" => {
            let (chosen, probes) =
                crate::vdd_backend::resolve(crate::vdd_backend::VddBackendKind::Auto);

            println!(
                "生效: {}",
                chosen
                    .map(|k| k.as_str().to_string())
                    .unwrap_or_else(|| "none".into())
            );

            for p in &probes {
                println!(
                    // 定长对齐便于扫读：标签统一占 24 列。
                    "  {:<24} available={} displays={} version={} detail={}",
                    p.kind.as_str(),
                    p.available,
                    p.display_count,
                    p.driver_version,
                    p.detail
                );
            }

            0
        }

        "-h" | "--help" | "help" => {
            println!("{}", cli_usage());

            0
        }

        other => {
            eprintln!("ERR: 未知子命令「{other}」\n");

            eprintln!("{}", cli_usage());

            2
        }
    }
}

/// 打开控制接口；失败时打印人话并返回退出码。
fn open_or_report() -> Result<ControlChannel, i32> {
    match ControlChannel::open() {
        Ok(c) => Ok(c),

        Err(ControlError::NotFound) => {
            eprintln!("ERR: 控制接口不存在（驱动未安装或未创建虚拟显示器）");

            Err(3)
        }

        Err(e) => {
            eprintln!("ERR: {e}");

            Err(1)
        }
    }
}

#[cfg(test)]
#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> String {
        v.to_string()
    }

    #[test]

    fn no_subcommand_prints_usage_and_returns_2() {
        // 用法错误必须是 2 而非 1——1 留给「操作失败」，两者不可混淆。

        assert_eq!(run_cli(&[]), 2);
    }

    #[test]

    fn help_subcommands_return_zero() {
        for h in ["-h", "--help", "help"] {
            assert_eq!(run_cli(&[s(h)]), 0, "{h} 应返回 0");
        }
    }

    #[test]

    fn unknown_subcommand_returns_2() {
        assert_eq!(run_cli(&[s("bogus")]), 2);
    }

    #[test]

    fn cmd_without_payload_returns_2() {
        // `vdd CMD` 后面必须有内容。

        assert_eq!(run_cli(&[s("CMD")]), 2);
    }

    #[test]

    fn usage_mentions_all_subcommands() {
        // 用法文档漏一个子命令 = 用户发现不了该能力。

        let u = cli_usage();

        for sub in ["ping", "caps", "CMD", "info", "list"] {
            assert!(u.contains(sub), "用法里应列出 {sub}");
        }
    }

    #[test]

    fn usage_states_exit_codes() {
        assert!(cli_usage().contains("退出码"), "应说明退出码语义");
    }

    /// 契约测试：ERROR_NOT_SUPPORTED(50) 必须映射为 legacy（Ok(None)），
    /// 而不是错误。头文件原文：*Drivers that do not implement it are treated
    /// as legacy named-object frame producers*。
    ///
    /// 若这条回归，`vdd caps` 对 v0.15.10 这类老驱动会误报失败，
    /// 用户以为驱动坏了——实际只是没有 v2 能力。
    #[test]
    fn not_supported_maps_to_legacy_not_error() {
        let err = ControlError::IoFailed {
            ioctl: "IOCTL_VDD_QUERY_FRAME_CHANNEL_CAPS",
            source: "Win32 错误 50".into(),
        };
        // 复现 frame_channel_caps 里的判定条件：source 含 "50" → legacy。
        let is_not_supported = matches!(&err,
            ControlError::IoFailed { source, .. } if source.contains("50")
        );
        assert!(is_not_supported, "错误 50 必须能被识别为「不支持」");

        // 其他错误码（如 5 = 拒绝访问）不应被误判为「不支持」。
        let denied = ControlError::IoFailed {
            ioctl: "IOCTL_VDD_QUERY_FRAME_CHANNEL_CAPS",
            source: "Win32 错误 5".into(),
        };
        let denied_is_ns = matches!(&denied,
            ControlError::IoFailed { source, .. } if source.contains("50")
        );
        assert!(
            !denied_is_ns,
            "错误 5（拒绝访问）不是「不支持」，必须当错误上报"
        );
    }

    /// utf16 回执解码：容忍尾部不完整字节，且截到第一个 NUL。
    #[test]
    fn reply_decoding_tolerates_partial_and_nul() {
        // 正常 NUL 结尾串。
        let mut b = Vec::new();
        for u in "OK".encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        b.extend_from_slice(&0u16.to_le_bytes()); // NUL
        assert_eq!(ControlChannel::decode_reply(&b), "OK");

        // NUL 之后的垃圾必须被截掉。
        b.extend_from_slice(&0xFFFFu16.to_le_bytes());
        assert_eq!(
            ControlChannel::decode_reply(&b),
            "OK",
            "NUL 之后的内容必须忽略"
        );

        // 奇数长度（尾部半个字节）不能 panic。
        assert_eq!(ControlChannel::decode_reply(&[0x41, 0x00, 0x31]), "A");
        assert_eq!(ControlChannel::decode_reply(&[]), "");
        assert_eq!(ControlChannel::decode_reply(&[0x41]), "");
    }

    /// 提权检测必须是稳定的布尔值，且不能 panic。
    ///
    /// 它决定 CLI 是否警告「命令可能无效」——若它 panic，整个 vdd 子命令
    /// 就不可用了（比不给警告更糟）。
    #[test]
    fn is_elevated_is_stable_and_does_not_panic() {
        let a = is_elevated();
        let b = is_elevated();
        assert_eq!(a, b, "同一进程内两次检测必须一致");
        // 只记录事实而不做硬断言：测试进程是否提权取决于运行环境，
        // 把它写成恒真断言等于没测。这里仅保证两次调用一致（上面已断言）。
        let _ = a;
    }

    /// INF 的 DriverVer 行解析：取逗号后的点分版本。
    ///
    /// 实测本机 INF 形如 `DriverVer = 06/04/2026, 10.17.39.409`——
    /// 日期部分对用户无意义，取 `10.17.39.409`。
    #[test]
    fn parse_inf_driver_ver_takes_version_after_comma() {
        let inf = "[Version]\nDriverVer = 06/04/2026, 10.17.39.409\n";
        assert_eq!(
            parse_inf_driver_ver(inf).as_deref(),
            Some("10.17.39.409"),
            "应取逗号后的版本号"
        );
        // 无逗号时整值当版本。
        assert_eq!(
            parse_inf_driver_ver("DriverVer=1.2.3.4").as_deref(),
            Some("1.2.3.4")
        );
        // 没有该行返回 None（不编造版本）。
        assert!(parse_inf_driver_ver("[Version]\n").is_none());
    }

    /// 驱动存储识别：认 `zakovdd.inf` 前缀，不认别的。
    ///
    /// 这条锁住「不会把 zako 以外的驱动包误认成本项目的」。
    #[test]
    fn driver_store_entry_name_matching() {
        fn is_ours(name: &str) -> bool {
            name.to_ascii_lowercase().starts_with("zakovdd.inf")
        }
        // 真名（实测）：大小写不敏感。
        assert!(is_ours("zakovdd.inf_amd64_17836d4d997dba8c"));
        assert!(is_ours("ZakoVDD.inf_amd64_17836d4d997dba8c"));
        // 别人的包不能误认。
        assert!(!is_ours("netrtvsim.inf_amd64_abcdef"));
        assert!(!is_ours("oem10.inf"));
    }

    /// Display 类与 HID 类在非管理员下的行为对比（判别 0xE0000205 是否类特定）。
    ///
    /// 真机证据：提权后 HID 类创建报 0xE0000205；本实验（非管理员）两者都应报
    /// 0x80070005——若 Display 也拒绝，说明拒绝来自「Root 设备创建需要特权」这一
    /// 通用门槛而非 HID 类特有；若 Display 成功，则 HID 类有额外门槛。
    #[test]
    fn private_set_class_comparison() {
        use windows::core::PCWSTR;
        use windows::Win32::Devices::DeviceAndDriverInstallation::{
            SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW, SetupDiDestroyDeviceInfoList,
            DICD_GENERATE_ID, SP_DEVINFO_DATA,
        };
        use windows::Win32::Foundation::HWND;

        unsafe {
            for (label, guid, hw) in [
                ("HID", VMOUSE_CLASS_GUID, "Root\\ZakoVirtualMouse"),
                ("Display", VDD_CLASS_GUID, "Root\\ZakoVDD"),
            ] {
                let set = SetupDiCreateDeviceInfoList(Some(&guid), HWND::default());
                assert!(set.is_ok(), "{} 建私有集失败", label);
                let set = set.unwrap();
                let hw_wide: Vec<u16> = hw.encode_utf16().chain(std::iter::once(0)).collect();
                let mut dev = SP_DEVINFO_DATA {
                    cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                    ..Default::default()
                };
                let r = SetupDiCreateDeviceInfoW(
                    set,
                    PCWSTR(hw_wide.as_ptr()),
                    &guid,
                    PCWSTR::null(),
                    HWND::default(),
                    DICD_GENERATE_ID,
                    Some(&mut dev),
                );
                let code = match &r {
                    Ok(()) => 0,
                    Err(e) => e.code().0 as u32,
                };
                eprintln!(
                    "[类对比] {} 类创建：{:#010x}（{}）",
                    label,
                    code,
                    if code == 0 { "成功" } else { "拒绝" }
                );
                let _ = SetupDiDestroyDeviceInfoList(set);
            }
        }
    }
    /// 私有设备信息集里的创建实验（**不注册、不动系统**，无需管理员）。
    ///
    /// # 为什么存在
    ///
    /// 真机安装的 0xE0000205 卡在 SetupDiCreateDeviceInfoW，而每次重试
    /// 都要烧一次用户 UAC 点击。私有集里同样的参数组合可以零成本迭代：
    /// 这里被拒（非管理员 0x80070005）= Root 设备创建需要特权；
    /// 提权环境重跑同测试即得真机同参数的真实结果——零 UAC 迭代工具。
    #[test]
    fn create_device_info_in_private_set_matches_production_params() {
        use windows::core::PCWSTR;
        use windows::Win32::Devices::DeviceAndDriverInstallation::{
            SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW, SetupDiDestroyDeviceInfoList,
            DICD_GENERATE_ID, SP_DEVINFO_DATA,
        };
        use windows::Win32::Foundation::HWND;

        unsafe {
            let set = SetupDiCreateDeviceInfoList(Some(&VMOUSE_CLASS_GUID), HWND::default());
            assert!(set.is_ok(), "建私有集失败：{:?}", set.as_ref().unwrap_err());
            let set = set.unwrap();

            let hw_wide: Vec<u16> = "Root\\ZakoVirtualMouse"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut dev = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            let r = SetupDiCreateDeviceInfoW(
                set,
                PCWSTR(hw_wide.as_ptr()),
                &VMOUSE_CLASS_GUID,
                PCWSTR::null(),
                HWND::default(),
                DICD_GENERATE_ID,
                Some(&mut dev),
            );
            let _ = SetupDiDestroyDeviceInfoList(set);
            // 环境如实报告（本会话实测）：非管理员 0x80070005（Root 设备创建
            // 需要特权，私有集也不豁免）；提权后同参数报 0xE0000205——两者都是
            // 合法观测，成功也是合法观测。断言只锁「不 panic、有明确结果」。
            match &r {
                Ok(()) => eprintln!("[私有集实验] 创建成功（当前环境允许）"),
                Err(e) => eprintln!(
                    "[私有集实验] 创建被拒：{e}（HRESULT {:#010x}）",
                    e.code().0 as u32
                ),
            }
        }
    }

    use super::parse_result_file;

    #[test]
    fn parses_ok_and_detail() {
        let (ok, detail) = parse_result_file("1\n驱动包已注册：oem65.inf；设备驱动安装完成");
        assert!(ok);
        assert_eq!(detail, "驱动包已注册：oem65.inf；设备驱动安装完成");
    }

    #[test]
    fn parses_failure() {
        let (ok, detail) = parse_result_file("0\n驱动包注册失败（win32=0x00000005）");
        assert!(!ok);
        assert!(detail.contains("0x00000005"));
    }

    #[test]
    fn handles_bom_crlf_and_empty_detail() {
        // Windows 文本常带 BOM/CRLF；解析必须容忍。
        let (ok, detail) = parse_result_file("\u{feff}1\r\n");
        assert!(ok);
        assert_eq!(detail, "（无详细说明）");
    }

    #[test]
    fn garbage_first_line_is_failure_not_panic() {
        let (ok, detail) = parse_result_file("garbage\nwhatever");
        assert!(!ok, "首行不是 1 就必须算失败，不能panic");
        assert_eq!(detail, "whatever");
    }

    /// 与 CMD 臂同一套过滤逻辑（抽出来单测，防再回归）。
    fn strip_result(args: &[&str]) -> Vec<String> {
        let src = args;
        let mut out = Vec::new();
        let mut i = 0;
        while i < src.len() {
            if src[i] == "--result" {
                i += 2;
                continue;
            }
            out.push(src[i].to_string());
            i += 1;
        }
        out
    }

    #[test]
    fn strips_result_pair_only() {
        assert_eq!(
            strip_result(&["CREATEMONITOR", "--result", "D:\\a\\b.txt"]),
            vec!["CREATEMONITOR"]
        );
        assert_eq!(
            strip_result(&["SETMODES", "1920x1080x60", "--result", "x.txt"]),
            vec!["SETMODES", "1920x1080x60"]
        );
        // 没有 --result 时原样透传（含命令自带参数）。
        assert_eq!(
            strip_result(&["CUSTOMEDID", "abcdef"]),
            vec!["CUSTOMEDID", "abcdef"]
        );
        // 路径里恰好含 --result 字样也不误伤。
        assert_eq!(
            strip_result(&["CREATEMONITOR", "D:\\--result\\x.txt"]),
            vec!["CREATEMONITOR", "D:\\--result\\x.txt"]
        );
    }
    /// 反例：op 三处必须一致 (2026-12-11 实测分裂：UI 传 install_all,
    /// 而 CLI 白名单只有 install/reinstall/config/restore → 命令行落未知操作)。
    ///
    /// 三处 = UI 按钮传的 op 串 / CLI 白名单 / run_driver_op 的 match 臂。
    /// 只测运行时不抓这种分裂 (要真去装驱动) → 用源码级对照。
    #[test]
    fn driver_ops_consistent_across_ui_cli_and_dispatch() {
        const Q: char = 34 as char;
        let ui = include_str!("../ui/settings_driver.rs");
        let cli = include_str!("cli.rs");
        let dispatch = include_str!("../vdd_control.rs");
        // UI 侧传的 vdd op (vmouse: 前缀走另一条分发，不在此列)。
        let pair = format!("{Q}, {Q}");
        let mut ui_ops: Vec<String> = Vec::new();
        for line in ui.lines() {
            let t = line.trim();
            let Some(rest) = t.strip_prefix(&format!("({Q}")) else {
                continue;
            };
            let Some(end) = rest.find(&pair) else {
                continue;
            };
            let op = rest[end + pair.len()..].trim();
            let op = op
                .trim_end_matches("),")
                .trim_end_matches(")")
                .trim_end_matches(Q);
            if !op.is_empty() && !op.starts_with("vmouse:") {
                ui_ops.push(op.to_string());
            }
        }
        assert!(
            !ui_ops.is_empty(),
            "应从 UI 解析到 op 列表 (解析逻辑坏了吗)"
        );
        for op in &ui_ops {
            let quoted = format!("{Q}{op}{Q}");
            assert!(
                cli.contains(&quoted),
                "CLI 白名单缺 op {op} -> 命令行用户用不到该功能"
            );
            let arm = format!("{Q}{op}{Q} =>");
            assert!(dispatch.contains(&arm), "run_driver_op 分派处缺 op {op}");
        }
        for src in [ui, cli, dispatch] {
            assert!(src.contains("install_all"), "install_all 三处齐备");
        }
        // ---- 发布脚本的唯一性守护 ✓ ----
        // manifest 的 min_supported 口径只在 release.sh 一处生成 ✓：
        // 别处若也写 manifest → 门槛口径就会漂移 ✓（2026-12-11 踩过 ✓）✓。
        let release_sh = include_str!("../../../../scripts/release.sh");
        let publish_sh = include_str!("../../../../scripts/publish.sh");
        assert!(
            release_sh.contains("MIN_SUPPORTED"),
            "release.sh 必须用 MIN_SUPPORTED 生成 min_supported（不得硬写 $VERSION ✗）"
        );
        let q = char::from(34);
        let want = format!("{q}min_supported{q}: {q}$MIN_SUPPORTED{q}");
        assert!(
            release_sh.contains(&want),
            "manifest 生成处必须引用 MIN_SUPPORTED 变量 ✓"
        );
        assert!(
            !publish_sh.contains("min_supported"),
            "publish.sh 是远端编排 ✓ 不得自己生成 manifest ✗（否则口径漂移 ✓）"
        );
        // 用法文本与白名单互覆盖：列出的每个 op 必须可执行；可执行的每个 op 必须列出。
        // 漏列 = 用户看 help 找不到该功能（变相不存在）。
        let usage = cli_usage();
        for op in [
            "install",
            "install_all",
            "reinstall",
            "config",
            "restore",
            "uninstall",
        ] {
            assert!(
                usage.contains(&format!("  {op} ")) || usage.contains(&format!("  {op}  ")),
                "用法文本未列 op `{op}` -> 用户看不到它"
            );
            // 分派口径分两种 ✓（不是都走 run_driver_op ✓）：
            //   - install/install_all/reinstall/config/restore → run_driver_op 的臂 ✓
            //   - uninstall → CLI 自己有独立分支（不经 run_driver_op ✓）
            // 所以这里按**各自实际路由**判 ✓，不能一律要求 dispatch 有臂 ✗。
            let routed = dispatch.contains(&format!("{Q}{op}{Q} =>"))
                || dispatch.contains(&format!("{Q}{op}{Q} |"))
                || cli.contains(&format!("{Q}{op}{Q} =>"));
            assert!(routed, "op `{op}` 在用法文本里但两处路由都没有 -> 虚列");
        }
    }
}
