//! vdd_control 的install段（按规则 22 从 vdd_control.rs 拆出）。

use super::*;
use crate::{tr, trf};

/// 安装结果（人话说明 + Win32 原始错误码）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    pub ok: bool,
    pub detail: String,
    pub win32_error: u32,
}

impl InstallOutcome {
    pub(crate) fn ok(detail: String) -> Self {
        Self {
            ok: true,
            detail,
            win32_error: 0,
        }
    }
    pub(crate) fn fail(detail: String, err: u32) -> Self {
        Self {
            ok: false,
            detail,
            win32_error: err,
        }
    }
    /// 常见 Win32 错误码的人话补充（5=拒绝访问/未提权最常见）。
    /// 缺陷轮 3 ⑤：文案入 vi.hint.* 词条（detail 经结果文件直达用户可见横幅；
    /// en 直译跟随）。未知码仍返回空串——不编造提示（install_tests 守卫）。
    pub(crate) fn hint_for(code: u32) -> String {
        match code {
            5 => tr!("vi.hint.no_admin"),
            2 => tr!("vi.hint.file_not_found"),
            50 => tr!("vi.hint.unsupported"),
            87 => tr!("vi.hint.bad_param"),
            0xE000_0247 => tr!("vi.hint.pkg_store_fail"),
            0xE000_023D => tr!("vi.hint.pkg_busy"),
            0x800B_0109 => tr!("vi.hint.root_cert"),
            0xE000_0205 => tr!("vi.hint.load_priv"),
            _ => String::new(),
        }
    }
}

/// 把随包 INF 注册进驱动存储（SetupCopyOEMInf）。
///
/// 只登记驱动包，不创建设备节点——设备由 install_device 完成。
/// 需要管理员权限；未提权会返回错误码 5 与人话提示。
pub fn register_driver_package(inf_path: &str) -> InstallOutcome {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Devices::DeviceAndDriverInstallation::{
            SetupCopyOEMInfW, OEM_SOURCE_MEDIA_TYPE, SPOST_PATH, SP_COPY_STYLE,
        };

        let src: Vec<u16> = inf_path.encode_utf16().chain(std::iter::once(0)).collect();
        let media = PCWSTR::null();
        let register = || -> std::result::Result<String, u32> {
            let mut dest = [0u16; 260];
            let mut needed: u32 = 0;
            let r = unsafe {
                SetupCopyOEMInfW(
                    PCWSTR(src.as_ptr()),
                    media,
                    OEM_SOURCE_MEDIA_TYPE(SPOST_PATH.0),
                    // 0 = 普通复制。**绝不能用 1**：SP_COPY_DELETESOURCE 会在复制
                    // 消失，后续安装全报「找不到随包 INF」，包已在库里也补不回来）。
                    SP_COPY_STYLE(0),
                    Some(&mut dest),
                    Some(&mut needed),
                    None,
                )
            };
            match r {
                Ok(()) => {
                    let name = String::from_utf16_lossy(&dest)
                        .trim_end_matches('\0')
                        .to_string();
                    Ok(if name.is_empty() {
                        tr!("vi.unknown")
                    } else {
                        name
                    })
                }
                Err(e) => Err(e.code().0 as u32),
            }
        };

        let mut cert_note = String::new();
        let mut first = register();
        if let Err(code) = &first {
            // 0xE0000247 = 驱动包不兼容/签名验证失败——测试签名证书在新机器上
            // 不受信任时的典型码。导入随包证书（与 INF 同目录同名 .cer）后重试一次。
            if *code == 0xE000_0247 {
                let cer = std::path::Path::new(inf_path).with_extension("cer");
                match import_driver_cert(&cer.display().to_string()) {
                    Ok(fp) => {
                        cert_note = trf!("vi.cert_imported", &[("f", &fp.to_string())]);
                        first = register();
                    }
                    Err(e2) => {
                        return InstallOutcome::fail(
                            trf!(
                                "vi.reg_cert_fail",
                                &[("c", &format!("{:#010x}", code)), ("e", &e2.to_string())]
                            ),
                            *code,
                        );
                    }
                }
            }
        }
        match first {
            Ok(name) => InstallOutcome::ok(trf!(
                "vi.registered",
                &[("c", &cert_note), ("n", &name.to_string())]
            )),
            Err(code) => InstallOutcome::fail(
                trf!(
                    "vi.reg_fail",
                    &[
                        ("c", &cert_note),
                        ("code", &format!("{:#010x}", code)),
                        ("hint", &InstallOutcome::hint_for(code))
                    ]
                ),
                code,
            ),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = inf_path;
        InstallOutcome::fail(tr!("vi.non_win"), 0)
    }
}
/// 启用本进程的 SeLoadDriverPrivilege（安装设备必需）。
///
/// 管理员 token 里该特权默认存在但未启用。不启用时创建设备节点
/// 启动时自己启用了这个特权。这是「为什么 devcon 行我们不行」的答案。
#[cfg(windows)]
pub fn enable_load_driver_privilege() -> Result<(), String> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_LOAD_DRIVER_NAME,
        SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
        TOKEN_PRIVILEGES_ATTRIBUTES, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
        .map_err(|e| trf!("vi.token_fail", &[("e", &e.to_string())]))?;
        let result = (|| -> Result<(), String> {
            let mut luid = windows::Win32::Foundation::LUID::default();
            LookupPrivilegeValueW(None, SE_LOAD_DRIVER_NAME, &mut luid)
                .map_err(|e| trf!("vi.luid_fail", &[("e", &e.to_string())]))?;
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: TOKEN_PRIVILEGES_ATTRIBUTES(SE_PRIVILEGE_ENABLED.0),
                }],
            };
            let ok = AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None);
            if ok.is_err() {
                let why = ok.err().map(|e| e.to_string()).unwrap_or_default();
                return Err(trf!("vi.priv_fail", &[("w", &why.to_string())]));
            }
            let err = windows::Win32::Foundation::GetLastError().0;
            if err == 1300 {
                return Err(tr!("vi.no_priv"));
            }
            Ok(())
        })();
        let _ = windows::Win32::Foundation::CloseHandle(token);
        result
    }
}
/// 创建根枚举设备节点并触发驱动安装（devcon install 的纯 Win32 等价）。
///
///
/// `UpdateDriverForPlugAndPlayDevices` 只更新**已存在**的设备；而
/// `Root\*` 这类根枚举设备节点不会自己出现——devcon install 的本质动作
/// 就是「创建节点（DICD_GENERATE_ID）+ 硬件 ID + DIF_INSTALLDEVICE」。
/// 缺这一步的表现：驱动包注册成功，但系统里永远看不到设备。
///
/// # 前提
///
/// 驱动包已 SetupCopyOEMInf 注册（Windows 才能在 DIF_INSTALLDEVICE 时
/// 按硬件 ID 找到驱动），且进程已提权。
/// DeviceName 写法候选（纯函数，可测）。
///
/// setupapi 文档（SetupDiCreateDeviceInfoW / DICD_GENERATE_ID）：DeviceName 是
pub(crate) fn device_name_variants(hw_id: &str) -> Vec<&str> {
    match hw_id.strip_prefix("Root\\") {
        Some(stripped) => vec![hw_id, stripped],
        None => vec![hw_id],
    }
}

/// 创建设备节点：按候选写法逐个试，直到某个写法成功。
///
/// # 安全约束
///
/// 只有当失败发生在 `SetupDiCreateDeviceInfoW` **本身**（尚未创建任何东西）
/// 时才换下一种写法——若是在设属性/调类安装器阶段失败，设备元素可能已存在，
/// 重试会造出第二个节点（幻影设备）。此时原样返回错误。
#[cfg(windows)]
fn create_root_devnode(
    class_guid: windows::core::GUID,
    hw_id: &str,
    inf: &std::path::Path,
) -> Result<(), String> {
    let mut errors: Vec<String> = Vec::new();
    for name in device_name_variants(hw_id) {
        match try_create_root_devnode(class_guid, name, hw_id, inf) {
            Ok(()) => return Ok(()),
            Err((msg, safe_to_retry)) => {
                errors.push(format!("DeviceName=\"{name}\" → {msg}"));
                if !safe_to_retry {
                    break;
                }
            }
        }
    }
    Err(trf!("vi.devnode_fail", &[("e", &errors.join("；"))]))
}

/// 单次创建尝试。Err 第二元素 = 失败点是否安全到「尚未创建任何东西」。
#[cfg(windows)]
fn try_create_root_devnode(
    class_guid: windows::core::GUID,
    device_name: &str,
    hw_id: &str,
    inf: &std::path::Path,
) -> Result<(), (String, bool)> {
    use windows::core::PCWSTR;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        SetupDiCallClassInstaller, SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW,
        SetupDiDestroyDeviceInfoList, SetupDiSetDeviceRegistryPropertyW, DICD_GENERATE_ID,
        DIF_INSTALLDEVICE, DIF_REGISTERDEVICE, SPDRP_HARDWAREID, SP_DEVINFO_DATA,
    };
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        UpdateDriverForPlugAndPlayDevicesW, INSTALLFLAG_NONINTERACTIVE,
    };
    use windows::Win32::Foundation::{BOOL, HWND};

    unsafe {
        let set = SetupDiCreateDeviceInfoList(Some(&class_guid), HWND::default())
            .map_err(|e| (trf!("vi.devset_fail", &[("e", &e.to_string())]), false))?;
        let result = (|| -> Result<(), (String, bool)> {
            // DICD_GENERATE_ID：由 Windows 生成实例 ID（ROOT\X\0000）。
            let name_wide: Vec<u16> = device_name
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut dev = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if let Err(e) = SetupDiCreateDeviceInfoW(
                set,
                PCWSTR(name_wide.as_ptr()),
                &class_guid,
                PCWSTR::null(),
                HWND::default(),
                DICD_GENERATE_ID,
                Some(&mut dev),
            ) {
                // 失败在创建本身：什么都没建，可以换写法重试。
                return Err((format!("SetupDiCreateDeviceInfoW：{e}"), true));
            }
            // 硬件 ID 是 REG_MULTI_SZ（双 NUL 结尾），按小端字节传入。
            // 注意用**全硬件 ID**（Root\X）而不是 DeviceName variant——
            // 属性里的硬件 ID 是设备身份，与创建时用的 DeviceName 写法无关。
            let hw_wide: Vec<u16> = hw_id.encode_utf16().chain(std::iter::once(0)).collect();
            let mut multi = hw_wide.clone();
            multi.push(0);
            let bytes: Vec<u8> = multi.iter().flat_map(|w| w.to_le_bytes()).collect();
            if let Err(e) =
                SetupDiSetDeviceRegistryPropertyW(set, &mut dev, SPDRP_HARDWAREID, Some(&bytes))
            {
                return Err((trf!("vi.hwid_fail", &[("e", &e.to_string())]), false));
            }
            // 步骤 4/5：DIF_REGISTERDEVICE——把设备元素**注册成真的 devnode**。
            // 少了这一步，元素只活在 device info set 里，set 一销毁就消失，
            // 报 0xE0000219；顺序依据 = devcon install / DDK 样例的标准五步）。
            if let Err(e) = SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set, Some(&dev)) {
                return Err((trf!("vi.regnode_fail", &[("e", &e.to_string())]), false));
            }
            // 步骤 4/6：UpdateDriver——节点已在系统里，INF 已在驱动库，这正是
            // UpdateDriverForPlugAndPlayDevices 的设计场景（devcon install 同款
            // 次序：先注册节点，再让它去库里按硬件 ID 找包绑定）。
            let inf_w: Vec<u16> = inf
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let hw2: Vec<u16> = hw_id.encode_utf16().chain(std::iter::once(0)).collect();
            let mut reb = BOOL(0);
            let upd = UpdateDriverForPlugAndPlayDevicesW(
                HWND::default(),
                PCWSTR(hw2.as_ptr()),
                PCWSTR(inf_w.as_ptr()),
                INSTALLFLAG_NONINTERACTIVE,
                Some(&mut reb),
            );
            // 步骤 5/6：UpdateDriver 失败再退 DIF_INSTALLDEVICE（类安装器直接装），
            // 两条路都失败才算真失败——错误分别报，不猜哪条是关键路径。
            if upd.is_ok() {
                return Ok(());
            }
            let mut upd_msg = format!("UpdateDriver：{:?}", upd.as_ref().err());
            // 签名类失败（0xE0000247 包不兼容 / 0x800B0109 证书不受信任）在
            // **设备绑定阶段**也会出现——随包驱动是测试签名（WDKTestCert），
            // 新机器上只在 SetupCopyOEMInf（register）阶段导证书**不够**：
            // 类安装器与 UpdateDriver 同样要过签名校验。这里按错误码补导一次
            let upd_code = upd.as_ref().err().map(|e| e.code().0 as u32).unwrap_or(0);
            if matches!(upd_code, 0xE000_0247 | 0x800B_0109) {
                let cer = std::path::Path::new(inf).with_extension("cer");
                match super::import_driver_cert(&cer.display().to_string()) {
                    Ok(fp) => {
                        let mut rb3 = BOOL(0);
                        let retry = UpdateDriverForPlugAndPlayDevicesW(
                            HWND::default(),
                            PCWSTR(hw2.as_ptr()),
                            PCWSTR(inf_w.as_ptr()),
                            INSTALLFLAG_NONINTERACTIVE,
                            Some(&mut rb3),
                        );
                        if retry.is_ok() {
                            return Ok(());
                        }
                        upd_msg = trf!(
                            "vi.cert_retry_fail",
                            &[("m", &upd_msg), ("f", &fp.to_string())]
                        );
                    }
                    Err(cerr) => {
                        upd_msg = trf!(
                            "vi.cert_also_fail",
                            &[("m", &upd_msg), ("c", &cerr.to_string())]
                        );
                    }
                }
            }
            if let Err(e) = SetupDiCallClassInstaller(DIF_INSTALLDEVICE, set, Some(&dev)) {
                return Err((format!("{upd_msg}；DIF_INSTALLDEVICE：{e}"), false));
            }
            Ok(())
        })();
        let _ = SetupDiDestroyDeviceInfoList(set);
        result
    }
}
// cert.rs: 随包测试签名证书导入（+ 边界说明）。公开路径经 re-export 不变。

pub fn wait_control_interface_ready(timeout: std::time::Duration) -> (bool, String) {
    #[cfg(windows)]
    {
        let wait_until = |deadline: std::time::Instant| -> (bool, u32) {
            let mut tried = 0u32;
            loop {
                tried += 1;
                if super::control_interface_present() {
                    return (true, tried);
                }
                if std::time::Instant::now() >= deadline {
                    return (false, tried);
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        };

        // 第一轮：正常等待（驱动启动/枚举时延）。
        let (ok, tried) = wait_until(std::time::Instant::now() + timeout);
        if ok {
            return (true, trf!("vi.ctrl_ready", &[("n", &tried.to_string())]));
        }

        // 第二轮：**自动恢复**。等不到接口的常见真因不是「装错了」，而是
        // 注册表接口项在，但 WUDFHost 里没有任何进程加载 ZakoVDD.dll）。
        // 禁用→启用一次就能让它重新加载（实测 ping 立刻恢复）。
        // 这样用户不必自己去设备管理器折腾或重启。
        let restarted = restart_device("Root\\ZakoVDD");
        let (ok2, tried2) = wait_until(std::time::Instant::now() + timeout);
        if ok2 {
            return (
                true,
                trf!("vi.ctrl_ready_recovered", &[("n", &tried2.to_string())]),
            );
        }

        (false, trf!("vi.ctrl_stuck", &[("d", &restarted.detail)]))
    }
    #[cfg(not(windows))]
    {
        let _ = timeout;
        (false, tr!("vi.ctrl_non_win"))
    }
}

/// 重载指定硬件 ID 的设备（禁用 → 启用），强制 UMDF 宿主重新加载驱动 DLL。
///
///
/// 症状：设备节点 Status=OK、控制接口注册表项也在，但 `vdd ping` 打不开、
/// 帧通道离线、监视器停在 Unknown —— UMDF 宿主（WUDFHost）里**没有任何进程
/// 加载 ZakoVDD.dll**。即 PnP 层「设备没问题」是假象，驱动用户态根本没跑起来。
///
/// 实测有效：`pnputil /disable-device` + `/enable-device` 之后 `vdd ping`
/// 立刻返回 pong，随后 CREATEMONITOR 能把 `DISPLAY\ZAK2333` 建成 Status=OK。
/// 同一手法对虚拟鼠标（CM_PROB_FAILED_START）无效——那是 mshidumdf 的问题，
/// 需要重启；本函数只负责显示适配器这一路。
///
/// 用 SetupDi 而非 pnputil 子进程：与 install_device 同一套 API，不依赖外部工具。
#[cfg(windows)]
pub fn restart_device(hardware_id: &str) -> InstallOutcome {
    // 用 CfgMgr 的 CM_* API 而不是 SetupDi 的 DIF_PROPERTYCHANGE。
    //
    //
    // 在本机稳定返回 0x800706F8（ERROR_INVALID_USER_BUFFER），无论
    // 手写 repr(C) 还是用 crate 自带 SP_PROPCHANGE_PARAMS 都一样 ——
    // 那条路要么参数布局苛刻，要么依赖 class installer 在场。
    //
    // `CM_Reenumerate_DevNode` 是 PnP 管理器自己的重枚举入口：
    // 它让系统丢弃该 devnode 的现有驱动实例并重新走一遍启动流程，
    // 效果等价于「设备管理里禁用→启用」，但只用一个调用、不碰安装参数。
    use windows::core::PCWSTR;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Locate_DevNodeW, CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS,
    };

    let id: Vec<u16> = hardware_id
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        // CM_Locate_DevNodeW 要的是**设备实例 ID**（ROOT\XXX\0000），
        // 不是硬件 ID（Root\XXX）。只给硬件 ID 会得到 CR_NO_SUCH_DEVNODE(30)。
        // 这里做个兜底：直接定位失败就补一个 \0000 再试。
        let mut dev = 0u32;
        let mut r = CM_Locate_DevNodeW(&mut dev, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL);
        if r != CR_SUCCESS {
            let inst = format!("{hardware_id}\\0000");
            let id2: Vec<u16> = inst.encode_utf16().chain(std::iter::once(0)).collect();
            r = CM_Locate_DevNodeW(&mut dev, PCWSTR(id2.as_ptr()), CM_LOCATE_DEVNODE_NORMAL);
        }
        if r != CR_SUCCESS {
            return InstallOutcome::fail(
                trf!(
                    "vi.restart_locate_fail",
                    &[("id", hardware_id), ("r", &format!("{r:?}"))]
                ),
                1,
            );
        }
        // 光重枚举不够（实测：CM_Reenumerate_DevNode 返回成功但设备仍
        // CM_PROB_FAILED_START）——必须真的走一遍禁用→启用，让 PnP 管理器
        // 把设备栈拆掉重建。这正是 pnputil /disable-device + /enable-device
        // 做的事，对应 CM_Disable_DevNode / CM_Enable_DevNode。
        use windows::Win32::Devices::DeviceAndDriverInstallation::{
            CM_Disable_DevNode, CM_Enable_DevNode,
        };
        let d = CM_Disable_DevNode(dev, 0);
        if d != CR_SUCCESS {
            return InstallOutcome::fail(
                trf!("vi.restart_disable_fail", &[("d", &format!("{d:?}"))]),
                1,
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let e = CM_Enable_DevNode(dev, 0);
        if e != CR_SUCCESS {
            return InstallOutcome::fail(
                trf!("vi.restart_enable_fail", &[("e", &format!("{e:?}"))]),
                1,
            );
        }
        InstallOutcome::ok(trf!("vi.restart_ok", &[("id", hardware_id)]))
    }
}

#[cfg(not(windows))]
pub fn restart_device(_hardware_id: &str) -> InstallOutcome {
    InstallOutcome::fail(tr!("vi.restart_non_win"), 2)
}

///
/// （setupapi.dev.log 里 Delete 之后无 Create/Update 记录，文案却报「设备驱动安装完成」
/// ——假成功）。故 Update 的 Ok 只在 devnode 真在时才算成功，否则必须走 create 兜底。
#[cfg(windows)]
fn devnode_exists(hardware_id: &str) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };

    let leaf = hardware_id
        .trim_start_matches("Root\\")
        .trim_start_matches("ROOT\\")
        .to_uppercase();
    let path = format!("SYSTEM\\CurrentControlSet\\Enum\\ROOT\\{leaf}\0");
    let wide: Vec<u16> = path.encode_utf16().collect();
    let mut hk = HKEY::default();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(wide.as_ptr()),
            0,
            KEY_READ,
            &mut hk,
        )
    };
    if opened != ERROR_SUCCESS {
        return false;
    }
    let mut any = false;
    for n in 0..8u32 {
        let name = format!("{n:04}");
        let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sub = HKEY::default();
        let ok = unsafe { RegOpenKeyExW(hk, PCWSTR(w.as_ptr()), 0, KEY_READ, &mut sub) };
        if ok == ERROR_SUCCESS {
            let _ = unsafe { RegCloseKey(sub) };
            any = true;
            break;
        }
    }
    let _ = unsafe { RegCloseKey(hk) };
    any
}

#[cfg(not(windows))]
fn devnode_exists(_hardware_id: &str) -> bool {
    false
}

/// 用随包 INF，不用系统里的——安装哪一版由我们说了算。
pub fn install_device(hardware_id: &str) -> InstallOutcome {
    // 只是在告诉后来者——真正别把别人的 INF 传给别人的设备。
    #[cfg(windows)]
    {
        if let Some(inf) = bundled_inf_path() {
            return install_device_with(hardware_id, &inf, VDD_CLASS_GUID);
        }
    }
    let _ = hardware_id;
    InstallOutcome::fail(tr!("vi.no_inf"), 2)
}

/// 为硬件 ID 安装驱动：INF 与设备类 GUID 由调用方显式给出。
///
///
/// UpdateDriverForPlugAndPlayDevicesW 收到 (ZakoVDD.inf, Root\\ZakoVirtualMouse)，
/// setupapi.dev.log 记 "Unable to find any matching devices"（0xe000020b）——
/// 语义错配。类 GUID 同理：旧代码按硬件 ID 字符串猜（`Root\\ZakoVDD` → Display，
/// 其余 → HID），既脆又错。现在两个参数都明写，误配在编译期就暴露。
pub fn install_device_with(
    hardware_id: &str,
    inf: &std::path::Path,
    class_guid: windows::core::GUID,
) -> InstallOutcome {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Devices::DeviceAndDriverInstallation::{
            UpdateDriverForPlugAndPlayDevicesW, INSTALLFLAG_NONINTERACTIVE,
        };
        use windows::Win32::Foundation::{BOOL, HWND};

        // 装/更新设备驱动需要 SeLoadDriverPrivilege——管理员 token 默认存在但
        if let Err(e) = enable_load_driver_privilege() {
            return InstallOutcome::fail(e, 1);
        }
        let inf_w: Vec<u16> = inf
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let hw: Vec<u16> = hardware_id
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut reboot = BOOL(0);
        let r = unsafe {
            UpdateDriverForPlugAndPlayDevicesW(
                HWND::default(),
                PCWSTR(hw.as_ptr()),
                PCWSTR(inf_w.as_ptr()),
                INSTALLFLAG_NONINTERACTIVE,
                Some(&mut reboot),
            )
        };
        match r {
            Ok(()) if devnode_exists(hardware_id) => {
                let done = if reboot.as_bool() {
                    tr!("vi.update_done_reboot")
                } else {
                    tr!("vi.install_done")
                };
                InstallOutcome::ok(done)
            }
            _ => {
                // 最常见失败：根枚举设备节点还不存在（UpdateDriver 只更新
                // 已存在的设备）。创建节点 + DIF_INSTALLDEVICE（devcon install
                // 的等价动作），成功即完成安装。
                match create_root_devnode(class_guid, hardware_id, inf) {
                    Ok(()) => {
                        let mut rb2 = BOOL(0);
                        let r2 = unsafe {
                            UpdateDriverForPlugAndPlayDevicesW(
                                HWND::default(),
                                PCWSTR(hw.as_ptr()),
                                PCWSTR(inf_w.as_ptr()),
                                INSTALLFLAG_NONINTERACTIVE,
                                Some(&mut rb2),
                            )
                        };
                        match r2 {
                            Ok(()) => {
                                let need_reboot = rb2.as_bool();
                                InstallOutcome::ok(if need_reboot {
                                    tr!("vi.created_installed_reboot")
                                } else {
                                    tr!("vi.created_installed")
                                })
                            }
                            Err(e) => {
                                let code = e.code().0 as u32;
                                InstallOutcome::fail(
                                    trf!(
                                        "vi.bind_fail",
                                        &[("hint", &InstallOutcome::hint_for(code))]
                                    ),
                                    code,
                                )
                            }
                        }
                    }
                    Err(e) => InstallOutcome::fail(e, 1),
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hardware_id;
        InstallOutcome::fail(tr!("vi.non_win2"), 0)
    }
}
// uninstall.rs: 枚举卸全部 INF 副本 + 删已装 UMDF DLL + 单个发布名卸载。公开路径经 re-export 不变。

// elevated.rs: 提权执行与 --result 文件回传。公开路径经 re-export 不变。
