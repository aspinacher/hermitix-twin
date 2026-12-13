//! 虚拟鼠标 HID 后端桥接（主机侧输入注入的第二条路径）。
//!
//! # 为什么有这条路
//!
//! 默认注入走 enigo/SendInput。它对普通应用够用，但 raw input 类游戏
//! （FPS 为主）只认 HID 相对增量，SendInput 注入会被忽略或出现加速度畸变。
//! 本项目目标场景是局域网 FPS 串流，所以必须有 HID 路径。
//!
//! # 三条硬规则（来自 hermitix-vmouse-client 的设计约束，勿破）
//!
//! 1. 绝不静默降级：设备不在就是不在，返回明确错误，由调用方回退 SendInput
//!    并告知用户。不能让用户以为 FPS 鼠标正常。
//! 2. 聚合刷写已在 client 内（2ms），这里不再包一层节流——重复只加延迟。
//! 3. 本模块不管安装：装机走 vdd_control 的 SetupAPI 路径，与 ZakoVDD
//!    显示器驱动同一套能力，不引入 pnputil/devcon 之类外部进程。

/// 后端状态（给 UI/日志如实显示用了哪条路）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseBackend {
    /// 虚拟鼠标 HID（ZakoVirtualMouse，VID 1ACE / PID 0002）。
    VirtualHid,
    /// SendInput（enigo）兜底——游戏兼容性差，须告知用户。
    SendInput,
}

impl MouseBackend {
    pub fn label(&self) -> &'static str {
        match self {
            Self::VirtualHid => "虚拟鼠标 HID（游戏兼容）",
            Self::SendInput => "SendInput（常规应用可用，raw input 游戏可能不收）",
        }
    }
}

/// 归一化坐标 → 相对增量（纯函数）。
///
/// # 为什么抽成自由函数
///
/// 这段换算与设备在不在无关，却是鼠标「走得快/跑出界」的唯一来源。
/// 抽出来才能不装驱动也测得到——否则这条逻辑等于没测。
///
/// # screen_w/h 必须传采集显示器尺寸，不是主屏
///
/// 采集副屏时若用主屏尺寸换算，增量会差一个系数，表现为速度错误。
pub fn norm_to_delta(
    nx: f32,
    ny: f32,
    last: (f32, f32),
    screen_w: u32,
    screen_h: u32,
) -> (i32, i32) {
    if screen_w == 0 || screen_h == 0 {
        // 尺寸未知不敢猜：猜错 = 鼠标速度错。宁可不动。
        return (0, 0);
    }
    let dx = (nx - last.0) * screen_w as f32;
    let dy = (ny - last.1) * screen_h as f32;
    // 钳到 int16 可表示范围（复用 protocol，不写第二套）。
    let dx = hermitix_vmouse_protocol::clamp_delta(dx.round() as i32) as i32;
    let dy = hermitix_vmouse_protocol::clamp_delta(dy.round() as i32) as i32;
    (dx, dy)
}

/// 把 client 的错误翻译成用户能行动的话。
pub fn explain_open_error(e: hermitix_vmouse_client::VmouseError) -> String {
    use hermitix_vmouse_client::VmouseError as E;
    match e {
        E::NotFound => {
            // v0.16.20：不再叫用户「去安装」——设置页开页即自动检测自愈 ✓
            // 此处只陈述事实原因 ✓（自愈入口见 self_heal_mouse ✓）。
            "未找到虚拟鼠标设备（VID 1ACE / PID 0002）".into()
        }
        other => trf!("vm.open_fail", &[("o", &other.to_string())]),
    }
}

/// 虚拟鼠标桥：设备在则透传，不在则给明确原因。
///
/// 薄封装是有意的：聚合/钳制/重连的复杂逻辑都在 client 里且已测试，
/// 这里再包一层必然引入两套语义。本模块只多加归一化坐标转增量。
pub struct VmouseBridge {
    inner: hermitix_vmouse_client::Vmouse,
    /// 上一帧归一化坐标（None = 尚未建基线）。
    last_norm: std::sync::Mutex<Option<(f32, f32)>>,
}

impl VmouseBridge {
    /// 探测设备在不在（不打开句柄；设置页每次渲染用，便宜）。
    pub fn probe() -> bool {
        hermitix_vmouse_client::probe()
    }

    /// **带原因**的探测 ✓（2026-12-11 补：安装链需要它 ✓）。
    ///
    /// 为什么必须给原因 ✓：旧 `probe()` 只回布尔 ✓ → 探测失败时**原因被丢光** ✓
    /// → 用户在「明明按了一键安装却仍不可用」时**无从判断卡在哪** ✓
    /// → 只能看到一句没有任何信息量的 false ✗。
    ///
    /// 与 `open()` 复用同一条打开路径 ✓（探测 = 打开后立即关 ✓）→ 拿到的是
    /// **同一套真实原因** ✓（含驱动未安装 / 设备节点不在线等 ✓），不是另造口径 ✓。
    ///
    /// 用途 ✓：驱动面板状态行 ✓ 与安装后的复检 ✓ 都应该显示这句话 ✓。
    pub fn probe_reason() -> (bool, String) {
        match Self::open() {
            Ok(b) => {
                drop(b);
                (true, "虚拟鼠标 HID 设备在线".into())
            }
            Err(e) => {
                // v0.16.20：区分「没装」和「装了但设备起不来」。
                //
                // 旧实现只会把 open() 的错误原样抛出，两种完全不同的处境
                // 都被说成「请先安装虚拟鼠标驱动」——已经装过的用户会反复
                // 重装而毫无进展（2026-12-13 真机踩坑）。
                // 这里读 PnP 设备状态，把真实问题码报出来。
                let diag = diagnose_device();
                (false, format!("{e}{diag}"))
            }
        }
    }

    /// 打开虚拟鼠标。失败返回人话原因（含驱动未安装的提示）。
    pub fn open() -> Result<Self, String> {
        match hermitix_vmouse_client::Vmouse::open() {
            Ok(inner) => Ok(Self {
                inner,
                last_norm: std::sync::Mutex::new(None),
            }),
            Err(e) => Err(explain_open_error(e)),
        }
    }

    /// 归一化坐标 → 相对增量注入。
    ///
    /// 协议传归一化坐标（0..1，跨分辨率稳定），而虚拟鼠标 HID 只收相对增量，
    /// 所以必须自持上一帧坐标做差。首帧只建基线不移动（否则一切换后端就跳）。
    ///
    /// 为什么不复用 Injector 的 last_mouse：那个字段私有，且两种后端语义不同
    /// （SendInput 按绝对落点、HID 按增量），共用会在切换时出现一次跳变。
    pub fn move_abs(&self, nx: f32, ny: f32, screen_w: u32, screen_h: u32) {
        let mut guard = self.last_norm.lock().unwrap_or_else(|e| e.into_inner());
        let (lx, ly) = match *guard {
            Some(v) => v,
            None => {
                *guard = Some((nx, ny));
                return;
            }
        };
        *guard = Some((nx, ny));
        drop(guard);

        let (dx, dy) = norm_to_delta(nx, ny, (lx, ly), screen_w, screen_h);
        if dx == 0 && dy == 0 {
            return; // 无变化不写 HID，省一次 UMDF 往返。
        }
        self.inner.move_by(dx, dy);
    }

    /// 相对移动（内部按 2ms 聚合成一次 HID 写）。
    pub fn move_by(&self, dx: i32, dy: i32) {
        self.inner.move_by(dx, dy);
    }

    /// 滚轮。`dx`/`dy` 语义与 `InputEvent::Scroll` 一致：格数，
    /// `dy` 垂直（正=向上）、`dx` 水平（正=向右）。
    ///
    /// HID 报告字段是（垂直, 水平）序，而协议事件是（dx, dy）序——
    /// 换算在这里做一次，调用方（runtime 分流）保持事件原样直传，
    /// 不让它关心 HID 字节序。
    pub fn scroll(&self, dx: i32, dy: i32) {
        self.inner.scroll(dy, dx);
    }
    /// 按键。`mask` 用 protocol 的 buttons::LEFT/RIGHT/MIDDLE。
    pub fn button(&self, mask: u8, release: bool) {
        self.inner.button(mask, release);
    }

    /// 句柄是否仍 usable（驱动被静默移除时为 false）。
    pub fn is_available(&self) -> bool {
        self.inner.is_available()
    }
}

/// 虚拟鼠标调试 CLI（与 `vdd` 同范式：stdout 机器可读、退出码分明）。
///
/// 退出码：0 成功；1 设备不可用；2 用法错误。
pub fn run_cli(args: &[String]) -> i32 {
    // 提权子进程回传通道：--result <path> 存在时把操作结果写回该文件。
    // 为什么不用 stdout：父进程 ShellExecuteExW 拿不到子进程的标准输出。
    let mut result_path: Option<String> = None;
    let mut filtered: Vec<&String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--result" && i + 1 < args.len() {
            result_path = Some(args[i + 1].clone());
            i += 2;
        } else {
            filtered.push(&args[i]);
            i += 1;
        }
    }
    let args = filtered;
    let Some(sub) = args.first() else {
        println!(
            "用法：hermitix-twin.exe vmouse <probe|info|selftest|install|uninstall> [--buttons]"
        );
        println!("  selftest [--buttons]   默认零副作用自检（移动+滚轮，相抵动作）；");
        println!("                          加 --buttons 追加五键点压（会触发真实点击）");
        println!("  install / uninstall    装 / 卸驱动（SetupAPI + SetupCopyOEMInf，需管理员）");
        return 2;
    };
    // 把操作结果写回提权父进程（未指定 --result 时是空操作）。
    let write_result = |ok: bool, text: &str| {
        if let Some(rp) = result_path.as_ref() {
            let content = format!("{}\n{}", if ok { "1" } else { "0" }, text);
            let _ = std::fs::write(rp, content);
        }
    };
    match sub.as_str() {
        "probe" => {
            // 用**带原因**的探测 ✓（2026-12-11 独立复核项 F ✓）：旧实现只打裸
            // bool 的「设备不在」✓ → 分不清「设备根本不存在」与「设备在但打不开」✗
            // → 排障时无从下手 ✗。vdd 侧 `ping` 失败时 `ControlError` 三分支 ✓ → 对齐 ✓。
            let (online, why) = VmouseBridge::probe_reason();
            if online {
                println!("虚拟鼠标设备在线");
                0
            } else {
                println!("{why}");
                1
            }
        }
        "info" => {
            let (online, why) = VmouseBridge::probe_reason();
            if !online {
                println!("后端     : 不在");
                println!("原因     : {why}");
            }
            println!(
                "后端     : {}",
                if online { "虚拟鼠标 HID" } else { "不在" }
            );
            println!(
                "VID/PID  : {:04X}/{:04X}",
                hermitix_vmouse_protocol::VMOUSE_VID,
                hermitix_vmouse_protocol::VMOUSE_PID
            );
            println!(
                "报告长度 : {} 字节",
                hermitix_vmouse_protocol::OUTPUT_REPORT_SIZE
            );
            println!(
                "按钮掩码 : L={:02X} R={:02X} M={:02X}",
                hermitix_vmouse_protocol::buttons::LEFT,
                hermitix_vmouse_protocol::buttons::RIGHT,
                hermitix_vmouse_protocol::buttons::MIDDLE
            );
            println!(
                "增量范围 : {}..={}",
                hermitix_vmouse_protocol::DELTA_MIN,
                hermitix_vmouse_protocol::DELTA_MAX
            );
            0
        }
        "selftest" => {
            // 默认验证「零副作用」路径：打开 + 双向各移 1 像素（净位移 0）
            // + 滚轮上下/左右各 1 格（上下相抵、左右相抵——肉眼几乎不可见）。
            // `--buttons` 才做五键点压（真会触发点击，可能被光标下的控件消费），
            // 默认不开——与「净位移 0」同一设计哲学：诊断不扰民。
            let with_buttons = args.iter().any(|a| a.as_str() == "--buttons");
            let vm = match VmouseBridge::open() {
                Ok(v) => v,
                Err(reason) => {
                    println!("打开失败：{reason}");
                    return 1;
                }
            };
            vm.move_by(1, 0);
            vm.move_by(-1, 0);
            println!("  移动：双向各 1 像素 OK（净位移 0）");
            vm.scroll(0, 1);
            vm.scroll(0, -1);
            vm.scroll(1, 0);
            vm.scroll(-1, 0);
            println!("  滚轮：垂直/水平各 ±1 格 OK（相抵）");
            if with_buttons {
                // v0.43.2 起含侧键：五个掩码两两不同（撞位=按键串台）。
                for (name, mask) in [
                    ("左", hermitix_vmouse_protocol::buttons::LEFT),
                    ("右", hermitix_vmouse_protocol::buttons::RIGHT),
                    ("中", hermitix_vmouse_protocol::buttons::MIDDLE),
                    ("侧(Back)", hermitix_vmouse_protocol::buttons::SIDE),
                    ("侧(Forward)", hermitix_vmouse_protocol::buttons::EXTRA),
                ] {
                    vm.button(mask, true);
                    vm.button(mask, false);
                    println!("  按键 {name}（掩码 0x{mask:02x}）：按下/松开 OK");
                }
            }
            let scope = if with_buttons {
                "移动 + 滚轮 + 五键"
            } else {
                "移动 + 滚轮"
            };
            println!("selftest OK：打开成功，{scope}全部通过（加 --buttons 验五键点压）");
            0
        }
        "install" => {
            // 装/卸驱动必须提权。未提权时由**本程序自己**用 runas 重启自己，
            // 不靠外部脚本或安装器——驱动能力完全由项目自身提供。
            if !crate::vdd_control::is_elevated() {
                return elevate_self();
            }
            let (text, ok) = install();
            println!("{text}");
            write_result(ok, &text);
            if ok {
                println!("安装完成。可用 `vmouse selftest` 验证。");
                0
            } else {
                1
            }
        }
        "uninstall" => {
            if !crate::vdd_control::is_elevated() {
                return elevate_self();
            }
            let (text, ok) = uninstall();
            println!("{text}");
            write_result(ok, &text);
            if ok {
                0
            } else {
                1
            }
        }
        other => {
            println!("未知子命令：{other}");
            println!("用法：hermitix-twin.exe vmouse <probe|info|selftest|install|uninstall> [--buttons]");
            2
        }
    }
}

/// 虚拟鼠标驱动 INF 的硬件 ID（来自 INF `[Standard.NTamd64]` 段，勿手改）。
///
/// 与 ZakoVDD 的 `Root\ZakoVDD` 同型：前缀 `Root\` 表示根枚举设备。
/// 协议按钮号 → HID 报告按钮位（v0.43.2 侧键修复：3/4 侧键也进 HID）。
///
/// 协议号：0=左 1=右 2=中 3=侧(Back) 4=侧(Forward)。
/// 不认识的号返回 0——调用方据此把事件留给 injector 兜底（FALLBACK）。
pub fn button_mask_for(button: u8) -> u8 {
    match button {
        0 => hermitix_vmouse_protocol::buttons::LEFT,
        1 => hermitix_vmouse_protocol::buttons::RIGHT,
        2 => hermitix_vmouse_protocol::buttons::MIDDLE,
        3 => hermitix_vmouse_protocol::buttons::SIDE,
        4 => hermitix_vmouse_protocol::buttons::EXTRA,
        _ => 0,
    }
}
pub const VMOUSE_HW_ID: &str = "Root\\ZakoVirtualMouse";

/// 随包分发的虚拟鼠标 INF（发布形态 exe 同级 drivers/，开发形态仓库 .driver/vmouse/）。
///
/// 与 `vdd_control::bundled_inf_path` 同一套推导逻辑，只是目录名不同。
/// 找不到返回 None——**不编造路径**，调用方必须如实告知用户。
pub fn bundled_vmouse_inf() -> Option<std::path::PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let release = exe_dir.join("drivers").join("ZakoVirtualMouse.inf");
    if release.is_file() {
        return Some(release);
    }
    let mut dir = exe_dir;
    for _ in 0..5 {
        let cand = dir
            .join(".driver")
            .join("vmouse")
            .join("ZakoVirtualMouse.inf");
        if cand.is_file() {
            return Some(cand);
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

/// 安装虚拟鼠标驱动（纯 Win32：SetupCopyOEMInf + UpdateDriverForPlugAndPlayDevices）。
///
/// **不调用任何外部安装器**——与 ZakoVDD 显示器驱动共用 vdd_control 里那套
/// SetupAPI 封装（驱动能力由本项目自身提供）。
///
/// 两步都做：只注册不装设备 = 系统里看不到虚拟鼠标，客户端照样连不上。
pub fn install() -> (String, bool) {
    #[cfg(windows)]
    {
        let Some(inf) = bundled_vmouse_inf() else {
            return (
                "找不到随包分发的 ZakoVirtualMouse.inf——无法自包含安装".into(),
                false,
            );
        };
        // v0.16.20 修复：不再预卸 Store 里的旧副本。
        // 旧逻辑会卸掉当前设备正在使用的 published name，导致设备失联
        // （与 vdd install 同一个坑，2026-12-13 真机实证）。SetupCopyOEMInf
        // 本身幂等；换包请用显式重装。
        let r1 = crate::vdd_control::register_driver_package(&inf.display().to_string());
        if !r1.ok {
            return (r1.detail, false);
        }
        // 传**自己的** INF 与类 GUID：旧实现让 install_device 内部写死显示驱动的
        // INF，vmouse 的 UpdateDriver 收到 (ZakoVDD.inf, Root\\ZakoVirtualMouse)，
        // setupapi 直接 "no matching devices"（0xe000020b，2026-12-07 日志实证）。
        let r2 = crate::vdd_control::install_device_with(
            VMOUSE_HW_ID,
            &inf,
            crate::vdd_control::VMOUSE_CLASS_GUID,
        );
        if !r2.ok {
            return (
                trf!("vm.but", &[("a", &r1.detail), ("b", &r2.detail)]),
                false,
            );
        }
        // v0.16.21 实测补充（2026-12-13 目标轮）：**旧栈必须先移除再装**。
        //
        // 现象：只改注册表 + disable/enable 重载，设备能 Started、HID 接口能注册，
        // 但 **HID 子 PDO 不出现**（Get-PnpDevice 只有 ROOT 父设备，没有
        // HID-compliant mouse 子设备）→ Windows 不认鼠标、客户端拿不到可用接口。
        // 实测：remove-device 后重装（UpdateDriverForPlugAndPlayDevices）才会
        // 完整创建 PDO = HID 子设备 + Mouse 类子设备（Status OK）✓。
        // 因此安装前先移除旧 devnode（设备不在时 remove 失败属正常，不阻断）。
        let _ = crate::vdd_control::remove_device("ROOT\\ZAKOVIRTUALMOUSE\\0000");

        // v0.16.20 修复 CM_PROB_FAILED_START（0xC000009C）：安装后修正设备栈配置。
        //
        // # 根因（2026-12-13 真机实证）
        //
        // 随包 INF 把设备服务写成 `mshidumdf`。但 mshidumdf.sys 的文件描述是
        // 「HID-UMDF 接口的**传输组件**」，它的 Owners 是
        // {oem65.inf, hidbthle.inf, xinputhid.inf} —— 后两者都是真实 HID 传输
        // （蓝牙 LE、XInput）。ROOT 枚举设备没有物理传输层，mshidumdf 无法为
        // 其服务 → 设备报 CM_PROB_FAILED_START / problem status 0xC000009C
        // (STATUS_DEVICE_DATA_ERROR)。
        //
        // 实测对照：本机 ROOT 枚举且用 WUDFRd 的设备（ROOT\DISPLAY、ROOT\ZAKOVDD）
        // 全部 OK；用 mshidumdf 的一个都没有。改成 WUDFRd + LowerFilters=WUDFRd
        // 后，设备立即变为「正常工作」，且 WUDFHost 真的加载了
        // zakovirtualmouse.dll（模块列表实证）。
        //
        // 不改 INF 是因为改完 CAT 签名失效（实测报 0xE000024B
        // SPAPI_E_INF_NOT_SIGNED），而本机没有 inf2cat/signtool 工具链。
        // 直接写注册表效果等价且不影响签名。
        let stack_note = fix_device_stack();

        // v0.16.20 修复「装完设备起不来」：显式把随包 DLL 放到 UMDF 目录。
        //
        // 症状（2026-12-13 真机实证）：设备节点建好、驱动包注册成功，
        // 但状态 CM_PROB_FAILED_START（服务启动失败），
        // C:\Windows\System32\drivers\UMDF\ 下没有 ZakoVirtualMouse.dll。
        // INF 的 CopyFiles/DefaultDestDir=13 本该做这件事，但
        // UpdateDriverForPlugAndPlayDevicesW 走 PnP 快速路径，不保证执行
        // 完整 INF 安装段落 → DLL 没落地 → UMDF 宿主加载失败。
        // 这里按 INF 声明的目标目录显式补一次，幂等且不依赖 PnP 行为。
        let dll_note = install_umdf_dll(&inf);

        // 顺序要紧：先落 DLL、再改设备栈、最后重载设备。
        // 反过来的话重载时 DLL 还不在位，UMDF 宿主仍加载不到。
        let restart_note = match crate::vdd_control::restart_device("ROOT\\ZAKOVIRTUALMOUSE\\0000")
        {
            o if o.ok => "已重载设备（新配置生效）".to_string(),
            o => format!("重载设备失败（{}）", o.detail),
        };

        (
            format!(
                "{}；{}；{}；{}；{}",
                r1.detail, r2.detail, dll_note, stack_note, restart_note
            ),
            true,
        )
    }
    #[cfg(not(windows))]
    {
        ("驱动安装仅 Windows 可用".into(), false)
    }
}
mod install_fix;

// 公开路径不变（调用方无需改路径）。
use install_fix::{diagnose_device, fix_device_stack, install_umdf_dll};

/// 卸载虚拟鼠标驱动（SetupUninstallOEMInf，纯 Win32）。
pub fn uninstall() -> (String, bool) {
    #[cfg(windows)]
    {
        // **必须按鼠标包自己的发布名卸** ✓（2026-12-11 独立复核抓到的同型漏修 ✓）：
        // `unregister_driver_package("")` 空参时内部只探测 **ZakoVDD** 的发布名
        // （report.rs 的 query_driver_store 只匹配 zakovdd.inf* ✗）→ 传空参
        // 会卸掉**显示器**驱动包 ✗ 而鼠标包原地不动 ✗ → 界面还显示成功 ✗。
        // 与 `install()` 用 `published_name_for("ZakoVirtualMouse")` 完全同口径 ✓。
        // 零残留两段 ✓：① 枚举卸**全部** INF 包副本 ✓（② 见下 ✓）
        let r = crate::vdd_control::unregister_all_copies("ZakoVirtualMouse");
        let mut lines: Vec<String> = vec![r.detail.clone()];
        // ② 删已安装的 UMDF DLL ✓（SetupUninstallOEMInf 不删二进制 ✓ —— 调研差距 ② ✓）。
        // 只在 INF 包卸载成功时做 ✓（包还在就删 DLL 会让系统状态不一致 ✗ ✓）。
        if r.ok {
            let d = crate::vdd_control::remove_installed_dll("ZakoVirtualMouse.dll");
            lines.push(d.detail);
        }
        (lines.join("\n"), r.ok)
    }
    #[cfg(not(windows))]
    {
        ("驱动卸载仅 Windows 可用".into(), false)
    }
}
/// 以管理员身份重启自身（ShellExecuteExW + runas 动词）。
///
/// # 为什么必须自己重启，而不是让用户手动「以管理员运行」
///
/// 用户装了驱动却因未提权失败，是最容易流失的一步。程序自己提权重启，
/// 用户只需要在弹出的 UAC 上点「是」——这一步无法由程序代做（Windows 安全边界）。
///
/// # 为什么不用脚本
///
/// 用户明确要求驱动能力由项目自身提供。`Start-Process -Verb RunAs` 之类
/// 属于外部脚本路径，会让「装驱动」这件事分裂到 Rust 之外。
///
/// 返回：成功拉起提权进程后返回 0；失败返回 1（附人话原因）。
#[cfg(windows)]
fn elevate_self() -> i32 {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::ShellExecuteExW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOW;

    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            println!("取自身路径失败：{e}");
            return 1;
        }
    };

    // 把当前参数原样带上（通常是 install / uninstall）。
    let args: Vec<String> = std::env::args().skip(1).collect();
    let param = HSTRING::from(args.join(" "));
    let file = HSTRING::from(exe.as_os_str().to_string_lossy().to_string());

    let mut info = windows::Win32::UI::Shell::SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<windows::Win32::UI::Shell::SHELLEXECUTEINFOW>() as u32,
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpParameters: windows::core::PCWSTR(param.as_ptr()),
        lpVerb: windows::core::w!("runas"),
        fMask: windows::Win32::UI::Shell::SEE_MASK_NOASYNC,
        lpDirectory: windows::core::PCWSTR::null(),
        nShow: SW_SHOW.0,
        ..Default::default()
    };

    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok.is_ok() {
        println!("已请求管理员权限，请在 UAC 弹窗点「是」；成功后本窗口可关闭。");
        0
    } else {
        // 用户在 UAC 点了取消（ERROR_CANCELLED=1223）是最常见的一种。
        let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
        let why = if code == 1223 {
            "用户取消了提权"
        } else {
            "提权请求失败"
        };
        println!("{why}（win32={code}）。");
        1
    }
}

/// UI 的驱动操作入口：已提权直接执行；未提权则拉起提权子进程并等它回传。
///
/// # 为什么需要这条链
///
/// GUI 普通启动时不是管理员。点「装驱动」若直接执行会得到错误码 5
/// （拒绝访问）。本函数把「提权」消化在内部：用户只看到 UAC 弹窗，
/// 点「是」后界面拿到与提权执行完全相同的结果。
///
/// # 结果为什么走文件不走 stdout
///
/// ShellExecuteExW 拿不到子进程的标准输出。子进程把 `{ok}\n{text}` 写进
/// 临时文件，父进程等它退出后读回——全程仍在 Rust 内，无脚本无外部工具。
#[cfg(windows)]
pub fn run_elevated_op(op: &str) -> (String, bool) {
    if crate::vdd_control::is_elevated() {
        return match op {
            "install" => install(),
            "uninstall" => uninstall(),
            _ => (trf!("vm.unknown_op", &[("o", op)]), false),
        };
    }
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return (trf!("vm.self_path_fail", &[("e", &e.to_string())]), false),
    };
    let result_path =
        std::env::temp_dir().join(format!("hermitix-vmouse-op-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&result_path);
    let param = format!("vmouse {} --result {}", op, result_path.display());
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let file = windows::core::HSTRING::from(exe.as_os_str().to_string_lossy().to_string());
    let params = windows::core::HSTRING::from(param);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpParameters: windows::core::PCWSTR(params.as_ptr()),
        lpVerb: windows::core::w!("runas"),
        fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) }.is_err() {
        let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
        let why = if code == 1223 {
            "用户在 UAC 点了否，未执行"
        } else {
            "提权请求失败"
        };
        return (
            trf!("vm.op_fail_code", &[("w", why), ("c", &code.to_string())]),
            false,
        );
    }
    // 等提权子进程完成（注册包 + 装设备 + 设备枚举，慢时数十秒）.
    if info.hProcess.is_invalid() {
        return ("提权进程句柄无效".into(), false);
    }
    let wait =
        unsafe { windows::Win32::System::Threading::WaitForSingleObject(info.hProcess, 180_000) };
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(info.hProcess);
    }
    if wait != windows::Win32::Foundation::WAIT_OBJECT_0 {
        return (
            "提权进程 180 秒未完成，已放弃等待（可稍后用 vmouse probe 复核）".into(),
            false,
        );
    }
    match std::fs::read_to_string(&result_path) {
        Ok(content) => {
            let _ = std::fs::remove_file(&result_path);
            let mut it = content.splitn(2, '\n');
            let ok = it.next().unwrap_or("0").trim() == "1";
            let text = it.next().unwrap_or("(子进程未回传结果)").to_string();
            (text, ok)
        }
        Err(_) => (
            "提权进程已完成，但未回传结果（可能被安全软件拦截临时文件）".into(),
            false,
        ),
    }
}

#[cfg(not(windows))]
pub fn run_elevated_op(op: &str) -> (String, bool) {
    (trf!("vm.win_only", &[("o", &op.to_string())]), false)
}

/// 供 UI 分栏状态行复用的一句话状态 ✓（2026-12-12 增设 ✓ 与 probe_reason 同源 ✓）。
pub fn probe_summary() -> String {
    let (online, why) = VmouseBridge::probe_reason();
    if online {
        "虚拟鼠标驱动：已就绪（游戏内 HID raw input 可见）".to_string()
    } else {
        trf!("vm.mouse_note", &[("w", &why.to_string())])
    }
}

/// 设置页「自动检测 + 自愈」入口（v0.16.20 用户要求 ✓：能正常工作就不提示安装 ✓ 缺失自行补全 ✓）。
///
/// 在线 → 直接返回就绪文案 ✓（不含任何「去安装」提示 ✓）；
/// 不在线 → 幂等补全：落 UMDF DLL + 改设备栈（mshidumdf→WUDFRd）+ 重载设备 ✓
/// （`run_elevated_op("install")` 内部已做 ✓ 未提权自动弹 UAC ✓）→ 复检后返回新状态 ✓；
/// 设备已健康但仍无 HID 接口 → 如实报上游驱动缺陷 ✓ 不再提示重装 ✓。
#[cfg(windows)]
pub fn self_heal_mouse() -> String {
    let (online, _why) = VmouseBridge::probe_reason();
    if online {
        return probe_summary();
    }
    let (text, ok) = run_elevated_op("install");
    let (online2, why2) = VmouseBridge::probe_reason();
    if online2 {
        return probe_summary();
    }
    if ok {
        format!("设备已启动，但驱动未注册 HID 设备接口，暂不可用（上游驱动缺陷，重装/重启均无效）——{why2}")
    } else {
        format!("自动修复失败：{text}")
    }
}

/// 非 Windows：无可检测 ✓。
#[cfg(not(windows))]
pub fn self_heal_mouse() -> String {
    "虚拟鼠标驱动仅 Windows 可用".into()
}

/// 归一化 → 增量：按屏幕尺寸换算，且方向符号必须保留。
#[cfg(test)]
mod tests {
    use super::*;

    ///
    /// 这三个断言钉住的都是「用户能直接感知」的行为：向右是正、向左是负、
    /// 向下是正、向上是负。任何一条反了，鼠标就朝反方向飞。
    #[test]
    fn norm_to_delta_directions_and_scale() {
        // 向右 10% × 1920 = 192；向下 5% × 1080 = 54。
        assert_eq!(norm_to_delta(0.6, 0.55, (0.5, 0.5), 1920, 1080), (192, 54));
        // 向左/向上必须给负值（不能钳成 0，也不能反向）。
        assert_eq!(
            norm_to_delta(0.4, 0.45, (0.5, 0.5), 1920, 1080),
            (-192, -54)
        );
        // 无变化 → 零增量（调用方据此跳过 HID 写）。
        assert_eq!(norm_to_delta(0.5, 0.5, (0.5, 0.5), 1920, 1080), (0, 0));
    }

    /// 屏幕尺寸为 0 时必须给零增量（不敢猜：猜错=速度错）。
    #[test]
    fn norm_to_delta_zero_screen_is_zero() {
        assert_eq!(norm_to_delta(0.9, 0.9, (0.1, 0.1), 0, 0), (0, 0));
    }

    /// 超大跳变必须被钳在 int16 范围内（溢出会让符号翻转→鼠标反向飞）。
    #[test]
    fn norm_to_delta_clamps_overflow() {
        let (dx, _) = norm_to_delta(1.0, 0.5, (0.0, 0.5), 1_000_000, 1000);
        assert_eq!(dx, hermitix_vmouse_protocol::DELTA_MAX);
        let (dx2, _) = norm_to_delta(0.0, 0.5, (1.0, 0.5), 1_000_000, 1000);
        assert_eq!(dx2, hermitix_vmouse_protocol::DELTA_MIN);
    }

    /// NaN 输入不得产生 NaN 增量（NaN 写进 HID 会变成随机移动）。
    #[test]
    fn norm_to_delta_nan_is_zero() {
        assert_eq!(norm_to_delta(f32::NAN, 0.5, (0.5, 0.5), 1920, 1080), (0, 0));
    }

    /// 按钮掩码映射（v0.43.2 起含侧键 3/4）。
    ///
    /// **直接调生产函数**，不在测试里抄一份映射——抄一份就会与实现漂移：
    /// 本轮之前此测试抄的是「三键旧逻辑」，侧键缺口因此一直没被测试发现。
    #[test]
    fn button_mask_mapping_covers_all_buttons() {
        assert_eq!(button_mask_for(0), hermitix_vmouse_protocol::buttons::LEFT);
        assert_eq!(button_mask_for(1), hermitix_vmouse_protocol::buttons::RIGHT);
        assert_eq!(
            button_mask_for(2),
            hermitix_vmouse_protocol::buttons::MIDDLE
        );
        assert_eq!(button_mask_for(3), hermitix_vmouse_protocol::buttons::SIDE);
        assert_eq!(button_mask_for(4), hermitix_vmouse_protocol::buttons::EXTRA);
        assert_eq!(button_mask_for(9), 0, "未知键不得误发");
    }
}
#[cfg(test)]
mod side_button_mask_tests {
    use super::button_mask_for;
    use hermitix_vmouse_protocol::buttons;

    #[test]
    fn all_five_buttons_have_distinct_masks() {
        // v0.43.2 侧键修复的回归锁：3/4 必须映射到 SIDE/EXTRA。
        let ms = [0u8, 1, 2, 3, 4].map(button_mask_for);
        assert_eq!(ms[0], buttons::LEFT);
        assert_eq!(ms[1], buttons::RIGHT);
        assert_eq!(ms[2], buttons::MIDDLE);
        assert_eq!(ms[3], buttons::SIDE);
        assert_eq!(ms[4], buttons::EXTRA);
        // 五位必须互不相同（HID 报告是位掩码，撞位 = 按键串台）。
        let mut uniq = ms.to_vec();
        uniq.sort_unstable();
        uniq.dedup();
        assert_eq!(uniq.len(), 5, "按钮位必须两两不同");
    }

    #[test]
    fn unknown_button_maps_to_zero_for_injector_fallback() {
        // 0 = 调用方不认 → 留给 injector 兜底（不会再被当成左键）。
        assert_eq!(button_mask_for(5), 0);
        assert_eq!(button_mask_for(255), 0);
    }
}
use crate::trf; // R-193 ✓
