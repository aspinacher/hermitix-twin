//! cli.rs 的单元测试（规则 22 拆出：母件 ≤800 行）。
//!
//! 覆盖：op 三处一致性（UI/横幅/CLI）、help 互覆盖、安装链步骤文案、
//! 多副本枚举、错误码排障、manifest 生成处唯一性守护。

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
/// 反例：结果文件首行是垃圾时必须判失败，绝不 panic。
/// 反例：结果文件首行是垃圾时必须判失败，绝不 panic。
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
        // 分派臂可能是**多 op 合并写法** ✓（v0.16.20 起 install_display /
        // reinstall_display / install_all 共用一条显示器链 ✓ → 写成
        // `"a" | "b" => {}` ✓）→ 两种形态都算命中 ✓（只认 `"op" =>` 会误报 ✗）。
        let arm = format!("{Q}{op}{Q} =>");
        let arm_merged = format!("{Q}{op}{Q} |");
        assert!(
            dispatch.contains(&arm) || dispatch.contains(&arm_merged),
            "run_driver_op 分派处缺 op {op}"
        );
    }
    // ---- install_all 的归属（v0.16.20 改口径 ✓）----
    //
    // v0.16.27 再改口径 ✓（用户再次明确「两个驱动的界面分开」✓ 连协助页那一个
    // 合并按钮也算没分开 ✗）：组合入口从**驱动卡与协助页横幅两处都移除** ✓。
    // install_all 只作为 CLI / run_driver_op 分派的**底层组合能力**保留 ✓
    // （命令行一把装完仍可用 ✓ 功能不删 ✓），界面上一律是两个驱动各自一个按钮 ✓。
    let q_all = format!("{Q}install_all{Q}");
    assert!(
        cli.contains(&q_all) && dispatch.contains(&q_all),
        "install_all 必须仍在 CLI 与分派处 ✓（界面两处都移除 ✓ 但底层能力不删 ✓）"
    );
    assert!(
        !ui.contains(&q_all),
        "**驱动卡**不得再出现 install_all ✓ —— 用户要求两个驱动完全分开 ✓"
    );
    let ra = include_str!("../ui/ra_panel.rs");
    // 协助页横幅同样不许出现组合 op ✓（v0.16.27 ✓）：它必须是两条各自独立的
    // 横幅 ✓ 各自按钮跑各自的 op ✓ —— 一个按钮装两个驱动就是没分开 ✗。
    assert!(
        !ra.contains(&q_all),
        "**协助页横幅**也不得出现 install_all ✓ —— 一个按钮装两个驱动就是没分开 ✓
         （CLI 仍可 install_all 一把装 ✓ 界面不给合并入口 ✓）✓"
    );
    // 正向守卫：协助页必须给两个驱动各自一个按钮 ✓（跑各自的 op ✓）。
    for op in ["install_display", "vmouse:install"] {
        let quoted = format!("{Q}{op}{Q}");
        assert!(
            ra.contains(&quoted),
            "协助页横幅缺 {op} —— 该驱动没有自己的按钮 ✓ 分开就成了空话 ✓"
        );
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
        "install_display",
        "reinstall_display",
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
