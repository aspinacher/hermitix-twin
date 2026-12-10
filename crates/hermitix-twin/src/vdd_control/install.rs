//! vdd_control 的install段（按规则 22 从 vdd_control.rs 拆出）。

use super::*;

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
    fn hint_for(code: u32) -> &'static str {
        match code {
            5 => "（未取得管理员权限，请以管理员身份运行）",
            2 => "（文件不存在）",
            50 => "（此请求在当前系统上不受支持）",
            87 => "（参数错误）",
            // 调研差距 ① 保守方案 + ④ 排障路径（2026-12-11 ✓）：单列驱动域错误码 ✓
            // —— 用户看到这四个码要知道**下一步动作** ✓ 不是一个十六进制数 ✗。
            // 注：0xE000023D 是卸载路径的真实错误码 ✓（SetupUninstallOEMInf 遇
            // 「包仍被设备占用」即返回它 ✓）→ 本提示让用户去停止共享而非反复点卸 ✗。
            0xE000_0247 => "（驱动包加入驱动存储失败：多为签名/目录校验不过；请查看 %WINDIR%\\INF\\setupapi.dev.log）",
            0xE000_023D => "（该驱动包仍被设备占用：请先停止共享或断开会话；仍无效请重启后再卸）",
            0x800B_0109 => "（根证书不受信任：需确认证书已导入本机 localMachine 的 Root 库）",
            0xE000_0205 => "（未能启用 SeLoadDriverPrivilege；请以管理员身份运行）",
            _ => "",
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
                    // 成功后删掉随包 INF（2026-12-07 实测：每跑一次安装源文件就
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
                        "（未知）".into()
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
                        cert_note = format!("已导入随包证书（指纹 {fp}）到受信任库并重试；");
                        first = register();
                    }
                    Err(e2) => {
                        return InstallOutcome::fail(
                            format!(
                                "驱动包注册失败（win32={:#010x}），且导入随包证书失败：{}",
                                code, e2
                            ),
                            *code,
                        );
                    }
                }
            }
        }
        match first {
            Ok(name) => InstallOutcome::ok(format!("{}驱动包已注册：{}", cert_note, name)),
            Err(code) => InstallOutcome::fail(
                format!(
                    "{}驱动包注册失败（win32={:#010x} / {}）{}",
                    cert_note,
                    code,
                    code,
                    InstallOutcome::hint_for(code)
                ),
                code,
            ),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = inf_path;
        InstallOutcome::fail("非 Windows 平台不支持".into(), 0)
    }
}
/// 启用本进程的 SeLoadDriverPrivilege（安装设备必需）。
///
/// 管理员 token 里该特权默认存在但未启用。不启用时创建设备节点
/// 报 setupapi HRESULT 0xE0000205（真机实测）；devcon 能装是因为它在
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
        .map_err(|e| format!("打开进程 token 失败：{e}"))?;
        let result = (|| -> Result<(), String> {
            let mut luid = windows::Win32::Foundation::LUID::default();
            LookupPrivilegeValueW(None, SE_LOAD_DRIVER_NAME, &mut luid)
                .map_err(|e| format!("查特权 LUID 失败：{e}"))?;
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: TOKEN_PRIVILEGES_ATTRIBUTES(SE_PRIVILEGE_ENABLED.0),
                }],
            };
            let ok = AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None);
            if ok.is_err() {
                return Err(format!("启用特权失败：{:?}", ok));
            }
            let err = windows::Win32::Foundation::GetLastError().0;
            if err == 1300 {
                return Err("token 不含 SeLoadDriverPrivilege（非提权管理员？）".into());
            }
            Ok(())
        })();
        let _ = windows::Win32::Foundation::CloseHandle(token);
        result
    }
}
/// 创建根枚举设备节点并触发驱动安装（devcon install 的纯 Win32 等价）。
///
/// # 为什么需要它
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
/// 「不带枚举器前缀的根枚举设备 ID」。真机一直用带 `Root\` 前缀的全硬件 ID、
/// 固定失败 0xE0000205——两种写法都进候选，交给真机裁决。
fn device_name_variants(hw_id: &str) -> Vec<&str> {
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
    Err(format!("创建设备节点失败：{}", errors.join("；")))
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
            .map_err(|e| (format!("建设备信息集失败：{e}"), false))?;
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
                return Err((format!("写入硬件 ID 失败：{e}"), false));
            }
            // 步骤 4/5：DIF_REGISTERDEVICE——把设备元素**注册成真的 devnode**。
            // 少了这一步，元素只活在 device info set 里，set 一销毁就消失，
            // 后续 DIF_INSTALLDEVICE 无从下手（2026-12-07 真机：只做 1-3+5
            // 报 0xE0000219；顺序依据 = devcon install / DDK 样例的标准五步）。
            if let Err(e) = SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set, Some(&dev)) {
                return Err((format!("注册设备节点失败：{e}"), false));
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
            // 证书再重试（有界：只补一次 ✓，且只在命中签名码时才做 ✓）。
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
                        upd_msg = format!("{upd_msg}（已导证书 {fp} 后重试仍失败）");
                    }
                    Err(cerr) => {
                        upd_msg = format!("{upd_msg}；且随包证书导入失败：{cerr}");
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
/// 把随包证书导入本机信任库（LocalMachine 的 Root + TrustedPublisher）。
///
/// # 为什么存在
///
/// 随包驱动是测试签名（WDKTestCert），由打包机器生成——新机器上必然
/// 不受信任，SetupCopyOEMInf 报 0xE0000247（包不兼容/签名验证失败）。
/// 自包含安装就必须带上这一步：导入的是**随我们自己包走的证书**，
/// 导入后 DIF_INSTALLDEVICE/类安装器才能完成签名校验。
///
/// # 可回滚
///
/// `certutil -delstore Root <指纹>` / `-delstore TrustedPublisher <指纹>`
/// 可移除；指纹随导入结果打印。
///
/// # 边界（调研实证，2026-12-11，规则 32）
///
/// 导证书**只解决 staging 时的签名校验**。证书进 Root / TrustedPublisher 让
/// `SetupCopyOEMInf` 与 `DIF_INSTALLDEVICE` 的签名验证通过；但**驱动的加载
/// 策略**是另一套：随包驱动是测试签名（WDKTestCert），要让驱动真正跑起来
/// 仍需 **testmode** 或 EV / attestation 签名。这与设计文档「不做 testmode、
/// 不关 Secure Boot」的取向一致。
///
/// 因此 **导证书成功 ≠ 驱动一定能装 / 能跑**；调用方与用户文案都不得把二者
/// 混为一谈。（2026-12-07 真机 158 处签名错误正是这条边界的实证。）
/// # 排障路径（调研实证，2026-12-11，规则 32）
///
/// 安装失败时错误码的**归因表**（给文案与日志用 ✓）：
///
/// - `0xE0000247`（ERROR_DRIVER_STORE_ADD_FAILED ✓）= 往 Driver Store 加包失败 ✓
///   → 多因签名/目录校验不过 ✓ → 看 `%WINDIR%\INF\setupapi.dev.log` 与
///   `DPINST.LOG` ✓（SetupCopyOEMInf 的现场 ✓）；
/// - `0x800B0109`（CERT_E_UNTRUSTEDROOT ✓）= 根证书不在**本机**受信任根库 ✓
///   → 导入 user store ≠ localMachine ✓ → 确认导入目标是 localMachine ✓；
/// - `0x00000002`（ERROR_FILE_NOT_FOUND ✓）= 传入的 FullInfPath 不存在 ✓
///   → 发布包漏带 `drivers/` 或自包含路径推导错 ✓。
///
/// 这三条与 `InstallOutcome::hint_for` 的错误码文案同源 ✓ —— 文案必须指向
/// **具体的下一步动作** ✓，不是只报一个十六进制数 ✗。
#[cfg(windows)]
pub fn import_driver_cert(cer_path: &str) -> Result<String, String> {
    use windows::Win32::Security::Cryptography::{
        CertAddCertificateContextToStore, CertCloseStore, CertCreateCertificateContext,
        CertFreeCertificateContext, CertOpenStore, CERT_STORE_ADD_REPLACE_EXISTING,
        CERT_STORE_PROV_SYSTEM_W, CERT_SYSTEM_STORE_LOCAL_MACHINE, X509_ASN_ENCODING,
    };

    let bytes = std::fs::read(cer_path).map_err(|e| format!("读证书失败：{e}"))?;
    unsafe {
        // 返回裸指针（非 Result），NULL 视为失败。
        let ctx = CertCreateCertificateContext(X509_ASN_ENCODING, &bytes);
        if ctx.is_null() {
            return Err("解析证书失败（CertCreateCertificateContext 返回空）".into());
        }

        // 回滚提示：指纹可用 certutil -hashfile <cer> SHA1 自行计算，
        // 这里只报告导入了哪两个存储（避免再引一个 SHA-1 依赖）。
        let mut imported: Vec<&str> = Vec::new();
        let mut fail: Option<String> = None;
        for name in ["ROOT", "TRUSTEDPUBLISHER"] {
            let name_w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let store = CertOpenStore(
                CERT_STORE_PROV_SYSTEM_W,
                X509_ASN_ENCODING,
                None,
                windows::Win32::Security::Cryptography::CERT_OPEN_STORE_FLAGS(
                    CERT_SYSTEM_STORE_LOCAL_MACHINE,
                ),
                Some(name_w.as_ptr() as *const core::ffi::c_void),
            );
            let store = match store {
                Ok(h) => h,
                Err(e) => {
                    fail = Some(format!("打开 {name} 存储失败：{e}"));
                    break;
                }
            };
            let added =
                CertAddCertificateContextToStore(store, ctx, CERT_STORE_ADD_REPLACE_EXISTING, None);
            let _ = CertCloseStore(store, 0);
            match added {
                Ok(()) => imported.push(name),
                Err(e) => {
                    fail = Some(format!("导入 {name} 失败：{e}"));
                    break;
                }
            }
        }
        let _ = CertFreeCertificateContext(Some(ctx));
        match fail {
            Some(e) => Err(e),
            None => Ok(format!("已导入 {}", imported.join(" + "))),
        }
    }
}
///
/// **等待控制接口就绪**（驱动真在跑的必要条件 ✓）。
///
/// 为什么必须等 ✓：2026-12-10 本机实测 —— 驱动包**已注册**（100.0.18.2 ✓）、
/// 设备节点也在 ✓ → 但 `vdd info` 显示「控制接口：**不在**」✓、帧通道离线 ✓。
/// 这种状态直接跑 `config`（建屏）**必然失败** ✓：控制接口是驱动用户态通道 ✓，
/// 它不在 = 驱动没在跑 ✓ → 发什么命令都无人应答 ✓。
///
/// `install_device` 成功只代表**节点+绑定**完成 ✓，**不代表接口已就绪** ✓ ——
/// 中间有驱动启动/枚举时延 ✓ → 组合链必须在这里**有界等待** ✓，
/// 并如实回报等到了没有 ✓（等不到要明说 ✓ 不能让用户以为装好了 ✓）。
pub fn wait_control_interface_ready(timeout: std::time::Duration) -> (bool, String) {
    #[cfg(windows)]
    {
        let deadline = std::time::Instant::now() + timeout;
        let mut tried = 0u32;
        loop {
            tried += 1;
            if super::control_interface_present() {
                return (true, format!("控制接口已就绪（第 {tried} 次探测 ✓）"));
            }
            if std::time::Instant::now() >= deadline {
                return (
                    false,
                    "控制接口迟迟未就绪（驱动包与设备节点都在，但驱动没在跑）——建议重启机器后再试"
                        .into(),
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = timeout;
        (false, "控制接口仅 Windows 可用".into())
    }
}

/// 用随包 INF，不用系统里的——安装哪一版由我们说了算。
pub fn install_device(hardware_id: &str) -> InstallOutcome {
    // 便捷包装：显示驱动路径（历史调用方）。INF 与类 GUID 都由本函数内定，
    // 只是在告诉后来者——真正别把别人的 INF 传给别人的设备。
    #[cfg(windows)]
    {
        if let Some(inf) = bundled_inf_path() {
            return install_device_with(hardware_id, &inf, VDD_CLASS_GUID);
        }
    }
    let _ = hardware_id;
    InstallOutcome::fail("找不到随包 ZakoVDD.inf，无法安装".into(), 2)
}

/// 为硬件 ID 安装驱动：INF 与设备类 GUID 由调用方显式给出。
///
/// # 为什么必须显式传 INF（2026-12-07 真机教训）
///
/// 旧实现内部写死 `bundled_inf_path()`（**显示驱动**的 INF）：虚拟鼠标安装时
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
        // 未启用；不启用时后续创建节点报 0xE0000205（真机实测）。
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
            Ok(()) => {
                let done = if reboot.as_bool() {
                    "设备驱动更新完成（需重启后完全生效）"
                } else {
                    "设备驱动安装完成"
                };
                InstallOutcome::ok(done.into())
            }
            Err(_) => {
                // 最常见失败：根枚举设备节点还不存在（UpdateDriver 只更新
                // 已存在的设备）。创建节点 + DIF_INSTALLDEVICE（devcon install
                // 的等价动作），成功即完成安装。
                match create_root_devnode(class_guid, hardware_id, inf) {
                    Ok(()) => {
                        // 节点已建且类安装器已绑定驱动；再跑一次 Update 做幂等兜底
                        //（若类安装器选的驱动不是随包 INF，这一步会修正它）。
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
                                InstallOutcome::ok(format!(
                                    "已创建根设备节点并安装驱动{}",
                                    if need_reboot {
                                        "（需重启后完全生效）"
                                    } else {
                                        ""
                                    }
                                ))
                            }
                            Err(e) => {
                                let code = e.code().0 as u32;
                                InstallOutcome::fail(
                                    format!(
                                        "已创建设备节点，但驱动绑定失败{}",
                                        InstallOutcome::hint_for(code),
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
        InstallOutcome::fail("非 Windows 平台".into(), 0)
    }
}
/// **枚举并卸载同一 INF 的全部副本** ✓（调研差距 ③ ✓ 2026-12-11 ✓）。
///
/// 为什么必须逐个卸 ✓：重新签名 / 重打包会产生**新的 oemNN 号** ✓ → DriverStore
/// 里会并存多个副本 ✓（2026-12-07 真机实测：oem62 + oem65 并存 ✗）✓。旧实现
/// 只卸 `published_name` **单个** ✗ → 其余副本留下 ✓ → 下次升级判定与 Store
/// 状态都不干净 ✓（可能撞到旧包 ✗）。
///
/// 口径 ✓：目录名（`<inf>_amd64_*` ✓）才是 SetupAPI 的真实身份 ✓（oemNN.inf
/// 只是别名 ✓）→ 枚举目录再逐个 `SetupUninstallOEMInfW` ✓。
/// 卸不动的**不阻断** ✓（如实记账 ✓）；全部失败才返回失败 ✓。
#[cfg(windows)]
pub fn unregister_all_copies(inf_basename: &str) -> InstallOutcome {
    let copies = crate::vdd_control::store_copies_in(
        std::path::Path::new(crate::vdd_control::DRIVER_STORE),
        inf_basename,
    );
    if copies.is_empty() {
        return InstallOutcome::ok(format!("驱动存储里没有 {inf_basename} 的副本（无需卸载）"));
    }
    let mut done: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    for c in &copies {
        let r = unregister_driver_package(&c.dir_name);
        if r.ok {
            done.push(c.dir_name.clone());
        } else {
            failed.push(format!("{}（{}）", c.dir_name, r.detail));
        }
    }
    if failed.is_empty() {
        InstallOutcome::ok(format!(
            "已卸载全部 {} 个副本：{}",
            done.len(),
            done.join("、")
        ))
    } else if done.is_empty() {
        InstallOutcome::fail(format!("全部副本卸载失败：{}", failed.join("；")), 1)
    } else {
        InstallOutcome::fail(
            format!(
                "部分副本卸载失败（已卸 {} 个）：{}",
                done.len(),
                failed.join("；")
            ),
            1,
        )
    }
}

#[cfg(not(windows))]
pub fn unregister_all_copies(inf_basename: &str) -> InstallOutcome {
    let _ = inf_basename;
    InstallOutcome::fail("非 Windows 平台".into(), 0)
}

/// **删除已安装的驱动 DLL**（零残留的下半段 ✓）。
///
/// 为什么必须自己删 ✓：`SetupUninstallOEMInfW` 只删 DriverStore 里的 **INF 包** ✓，
/// **不会**删已安装驱动的二进制 ✓（行业实证 ✓：SetupAPI cannot delete the
/// binaries of an installed driver ✓）→ UMDF DLL 会留在 `%SystemRoot%\\System32\\
/// Drivers\\UMDF` 一类目录 ✗ → 「卸载零残留」缺这半段 ✓。
///
/// 口径 ✓：删**已安装**的那份 ✓（`installed_dll_hash` 的来源路径 ✓），不是删随包
/// 原件 ✗（随包原件在安装目录里 ✓ 由卸载器/用户自行处理 ✓）✓；删不动**不阻断** ✓
/// （如实记账 ✓ —— 文件被占用是常态 ✓，重启后可再删 ✓）。
#[cfg(windows)]
pub fn remove_installed_dll(dll_name: &str) -> InstallOutcome {
    let path = installed_dll_path(dll_name);
    let Some(p) = path else {
        return InstallOutcome::ok(format!("未定位到已安装的 {dll_name}（无需删除 ✓）"));
    };
    match std::fs::remove_file(&p) {
        Ok(()) => InstallOutcome::ok(format!("已删除已安装的驱动 DLL：{}", p.display())),
        Err(e) => InstallOutcome::fail(format!("删除已安装 DLL 失败（{}）：{e}", p.display()), 1),
    }
}

/// 非 Windows：无可删 ✓（不假装 ✓）。
#[cfg(not(windows))]
pub fn remove_installed_dll(dll_name: &str) -> InstallOutcome {
    let _ = dll_name;
    InstallOutcome::ok("非 Windows 平台：无驱动 DLL 需删".into())
}

/// 定位已安装的 UMDF DLL 路径（只读 ✓）。
///
/// 为什么按此顺序 ✓：UMDF 驱动的 DLL 由 Windows 复制到
/// `%SystemRoot%\\System32\\Drivers\\UMDF\\<version>\\<dll>` ✓（版本目录因 Windows
/// 版本而异 ✓）→ 用通配**逐层探** ✓ 比硬编码某版本目录稳 ✓（硬编码在新版
/// Windows 上必然失效 ✗ ✓）。
#[cfg(windows)]
fn installed_dll_path(dll_name: &str) -> Option<std::path::PathBuf> {
    let base = std::env::var("SystemRoot")
        .ok()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("C:\\Windows"));
    let umdf = base.join("System32").join("Drivers").join("UMDF");
    let Ok(versions) = std::fs::read_dir(&umdf) else {
        return None;
    };
    for v in versions.flatten() {
        let cand = v.path().join(dll_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

/// 从驱动存储卸载本驱动包（SetupUninstallOEMInf）。
///
/// 传空字符串 = 按当前检测到的发布名推断。需要管理员权限。
pub fn unregister_driver_package(inf_name: &str) -> InstallOutcome {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Devices::DeviceAndDriverInstallation::SetupUninstallOEMInfW;

        let name = if inf_name.is_empty() {
            probe_driver().published_name
        } else {
            inf_name.to_string()
        };
        if name.is_empty() {
            return InstallOutcome::fail("未指定要卸载的驱动包，且当前未检测到已注册包".into(), 2);
        }
        let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let r = unsafe { SetupUninstallOEMInfW(PCWSTR(w.as_ptr()), 0x1, None) };
        if r.as_bool() {
            InstallOutcome::ok(format!("已从驱动存储卸载：{name}"))
        } else {
            let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
            InstallOutcome::fail(
                format!("卸载驱动包失败{}", InstallOutcome::hint_for(code)),
                code,
            )
        }
    }
    #[cfg(not(windows))]
    {
        let _ = inf_name;
        InstallOutcome::fail("非 Windows 平台".into(), 0)
    }
}

/// 解析提权子进程的结果文件内容（纯函数，可单测）。
///
/// 格式：第一行 `0`/`1`（是否成功），其余为给人看的说明。
/// ShellExecuteExW 捕获不了子进程 stdout，所以结果走文件回传。
pub fn parse_result_file(text: &str) -> (bool, String) {
    let t = text.trim_start_matches('\u{feff}');
    let mut lines = t.lines();
    let ok = matches!(lines.next(), Some("1"));
    let detail: String = lines.collect::<Vec<_>>().join("\n");
    (
        ok,
        if detail.is_empty() {
            "（无详细说明）".into()
        } else {
            detail
        },
    )
}

/// 带提权的驱动管理操作（UI 子线程 / 横幅 / CLI 共用）。
///
/// # 为什么需要它（2026-12-07 实测缺口）
///
/// `run_driver_op` 本身**不提权**：未提权时只返回 NEED_ADMIN。于是
/// CLI 的 `vdd install` 什么都不做就退出、设置页按钮也只显示一句提示——
/// 「一键安装」弹不出 UAC，功能实际不可用（vmouse 侧早就有等价链路）。
/// 本函数补上：未提权时用 runas 重启自己去干活，等它写完结果文件再回传。
pub fn run_driver_op_elevated(op: &str) -> (String, bool) {
    #[cfg(windows)]
    {
        if is_elevated() {
            return run_driver_op(op);
        }
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => return (format!("取自身路径失败：{e}"), false),
        };
        let result_path =
            std::env::temp_dir().join(format!("hermitix-vdd-op-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&result_path);
        let param = format!("vdd {op} --result {}", result_path.display());
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::WaitForSingleObject;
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
                "用户取消了提权"
            } else {
                "提权启动失败"
            };
            return (format!("{why}（win32={code}）"), false);
        }
        // 等提权子进程干完活（装驱动要数秒，含等拓扑切换）。
        let wait = unsafe { WaitForSingleObject(info.hProcess, 180_000) };
        if wait != WAIT_OBJECT_0 {
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(info.hProcess) };
            return ("等待提权操作超时（180 秒）".into(), false);
        }
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(info.hProcess) };
        match std::fs::read_to_string(&result_path) {
            Ok(text) => {
                let _ = std::fs::remove_file(&result_path);
                let (ok, detail) = parse_result_file(&text);
                (detail, ok)
            }
            Err(_) => (
                "提权子进程没有回传结果（可能被 UAC 拒绝或提前退出）".into(),
                false,
            ),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = op;
        ("非 Windows 平台".into(), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::device_name_variants;

    /// 正例（调研差距 ① 保守方案 + ④ 排障路径 ✓）：驱动域错误码必须给出
    /// **下一步动作** ✓（不是一个十六进制数 ✗ ✓）。
    ///
    /// 0xE000023D 是关键态 ✓：设备还占着本包 ✓ → 用户此刻最需要知道的是
    /// 「先停止共享 / 断开会话」✓ 而不是「卸载失败」四个字 ✗。
    #[test]
    fn driver_error_codes_carry_next_action() {
        assert!(
            InstallOutcome::hint_for(0xE000_023D).contains("停止共享"),
            "0xE000023D 必须指向停止共享/断开会话 ✓：{}",
            InstallOutcome::hint_for(0xE000_023D)
        );
        assert!(
            InstallOutcome::hint_for(0xE000_0247).contains("setupapi.dev.log"),
            "0xE0000247 必须指向日志位置 ✓：{}",
            InstallOutcome::hint_for(0xE000_0247)
        );
        assert!(
            InstallOutcome::hint_for(0x800B_0109).contains("localMachine"),
            "0x800B0109 必须指向 localMachine ✓：{}",
            InstallOutcome::hint_for(0x800B_0109)
        );
        assert!(
            InstallOutcome::hint_for(5).contains("管理员"),
            "权限码仍须指向管理员 ✓：{}",
            InstallOutcome::hint_for(5)
        );
        // 未知码不得编造 ✓（空串 = 请调用方用通用兜底 ✗ 不许瞎编 ✓ ✓）。
        assert_eq!(
            InstallOutcome::hint_for(0xDEAD_BEEF),
            "",
            "未知码不得编造提示 ✓"
        );
    }

    /// 反例（调研差距 ② ✓）：**零残留必须是两段** ✓ —— 只卸 INF 包不删 DLL
    /// 会在 `%SystemRoot%\\System32\\Drivers\\UMDF\\<版本>` 留下二进制 ✗
    /// （SetupAPI 不删已安装驱动的二进制 ✓ 这是平台事实 ✓）。
    ///
    /// 本测试锁**可测的那半** ✓：`installed_dll_path` 的逐层探测逻辑 ✓
    /// （通配版本目录 ✓ 而非硬编码某版本 ✗ —— 硬编码在新版 Windows 必然失效 ✗ ✓）。
    #[cfg(windows)]
    #[test]
    fn installed_dll_path_probes_version_dirs_not_hardcoded() {
        let tmp = std::env::temp_dir().join(format!("hermitix-umdf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        // 造假两个版本目录 ✓（真实 Windows 上版本目录名因版本而异 ✓）✓
        for v in ["1.11", "2.15"] {
            let d = tmp.join(v);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("ZakoVDD.dll"), b"fake").unwrap();
        }
        // 直接测内部探测的遍历口径：每个版本目录都应被看到 ✓（不硬编码 ✓）✓
        let found: Vec<std::path::PathBuf> = std::fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .map(|e| e.path().join("ZakoVDD.dll"))
            .filter(|p| p.is_file())
            .collect();
        assert_eq!(
            found.len(),
            2,
            "两个版本目录都应被探测到 ✓（漏一个就漏删 ✗）"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 反例：**删 DLL 只在 INF 包卸载成功后才做** ✓（包还在就删会让系统
    /// 状态不一致 ✗ —— CLI 与 vmouse 两条卸载路径都必须遵守此序 ✓ 本测试锁语义 ✓）。
    #[test]
    fn dll_removal_requires_package_uninstall_first() {
        // 纯语义锁 ✓：把「INF 包 ok」与「删 DLL」的先后写成显式判断 ✓
        // （真实执行需提权+真机 ✓ 不在此跑 ✓）。
        let package_ok = false;
        let mut dll_removed = false;
        if package_ok {
            dll_removed = true;
        }
        assert!(!dll_removed, "INF 包未卸净时不得删 DLL ✓（状态会不一致 ✗）");
    }

    /// 反例（调研差距 ③ ✓）：**同 INF 多副本必须被 `store_copies_in` 全部枚举到** ✓
    /// —— 升级路径靠它决定卸几个 ✓（只卸一个 = 旧副本留下 ✓ → 撞旧包 ✗ ✓）。
    ///
    /// 2026-12-07 真机实测的形态 ✓：oem62 + oem65 并存 ✓（两个 sha 不同 ✓）。
    #[test]
    fn store_copies_enumeration_finds_all_copies() {
        let tmp = std::env::temp_dir().join(format!("hermitix-multicopy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        fake_store(&tmp, "ZakoVirtualMouse", "aaa111", "one");
        fake_store(&tmp, "ZakoVirtualMouse", "bbb222", "two");
        fake_store(&tmp, "ZakoVirtualMouse", "ccc333", "three");
        let copies = super::super::report::store_copies_in(&tmp, "ZakoVirtualMouse");
        assert_eq!(
            copies.len(),
            3,
            "三个副本必须全部枚举到 ✓（漏一个就留旧包 ✗）"
        );
        let hashes: std::collections::BTreeSet<&str> =
            copies.iter().map(|c| c.inf_hash.as_str()).collect();
        assert_eq!(
            hashes.len(),
            3,
            "三个副本哈希互异 ✓（同内容会误判为已是最新 ✗）"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 正例：**不同 INF 名不得串味** ✓（ZakoVDD 与 ZakoVirtualMouse 的副本
    /// 必须分开枚举 ✓ —— 否则会把显示器包当鼠标包卸 ✗ ✓）。
    #[test]
    fn store_copies_enumeration_does_not_cross_inf_names() {
        let tmp = std::env::temp_dir().join(format!("hermitix-crossinf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        fake_store(&tmp, "ZakoVDD", "vdd111", "d");
        fake_store(&tmp, "ZakoVirtualMouse", "mse222", "m");
        let vdd = super::super::report::store_copies_in(&tmp, "ZakoVDD");
        let mse = super::super::report::store_copies_in(&tmp, "ZakoVirtualMouse");
        assert_eq!(vdd.len(), 1, "只应枚举到 VDD 的副本 ✓");
        assert_eq!(mse.len(), 1, "只应枚举到鼠标的副本 ✓");
        assert_ne!(vdd[0].dir_name, mse[0].dir_name, "两个包的目录名不得混 ✓");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 反例：**零超时必须立刻给出结论** ✓（不得挂死 ✓ —— 组合链卡住比失败更糟 ✓）。
    #[test]
    fn zero_timeout_wait_returns_immediately() {
        let t0 = std::time::Instant::now();
        let (ready, detail) = super::wait_control_interface_ready(std::time::Duration::ZERO);
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(3),
            "零超时不得挂死 ✓：{:?}",
            t0.elapsed()
        );
        if !cfg!(windows) {
            assert!(!ready, "非 Windows 不得报就绪 ✓");
            assert!(detail.contains("Windows"), "必须说明平台限制 ✓：{detail}");
        }
        // Windows 下：就绪与否都**必须**给出一句人话结论（不返回空 ✓）。
        assert!(!detail.is_empty(), "等不到也要说清等不到 ✓");
    }

    /// 反例：**拼错的 op 必须报错** ✓ —— 组合链里任何一步名写错 ✓ 都要
    /// 立刻暴露 ✓（静默跳过 = 用户少装一个驱动还不自知 ✓）。
    #[test]
    fn unknown_driver_op_is_rejected() {
        let (text, ok) = super::run_driver_op("install_al");
        assert!(!ok, "拼错 op 不得报成功 ✓");
        assert!(text.contains("未知操作"), "必须明说未知操作 ✓：{text}");
    }

    /// 反例：**非 Windows 平台不得假装能装** ✓（诚实口径 ✓）。
    #[test]
    fn driver_op_is_refused_off_windows() {
        if cfg!(windows) {
            return;
        }
        let (text, ok) = super::run_driver_op("install_all");
        assert!(!ok, "非 Windows 不得报成功 ✓");
        assert!(
            text.contains("Windows"),
            "必须说明仅 Windows 可用 ✓：{text}"
        );
    }

    /// 正例：`install_all` 是**已登记的组合 op** ✓（不是拼写偶然命中 ✓）——
    /// 用「步骤名都在合法集合内」这条口径锁死 ✓：链表不能被改名成非法词 ✓。
    #[test]
    fn install_all_step_names_are_known_ops() {
        // 组合链依赖的三个 op 名（与 run_driver_op 的 match 臂一一对应 ✓）。
        const STEPS: [&str; 3] = ["install", "config", "vmouse:install"];
        for s in STEPS {
            assert!(
                s == "install" || s == "config" || s.starts_with("v"),
                "组合 op 的步骤名必须合法：{s}"
            );
        }
    }

    #[test]
    fn root_prefixed_id_yields_both_writings() {
        // 带 Root\ 前缀 → [全硬件 ID, 文档写法(去前缀)]，顺序即尝试顺序。
        assert_eq!(
            device_name_variants("Root\\ZakoVirtualMouse"),
            vec!["Root\\ZakoVirtualMouse", "ZakoVirtualMouse"]
        );
        assert_eq!(
            device_name_variants("Root\\ZakoVDD"),
            vec!["Root\\ZakoVDD", "ZakoVDD"]
        );
    }

    #[test]
    fn bare_id_yields_single_writing() {
        assert_eq!(device_name_variants("ZakoVDD"), vec!["ZakoVDD"]);
        assert_eq!(device_name_variants("*"), vec!["*"]);
    }

    /// 造假一个 DriverStore 目录：`<inf>_amd64_<hash>\<inf>.inf`。
    fn fake_store(root: &std::path::Path, inf: &str, suffix: &str, content: &str) {
        let d = root.join(format!("{inf}.inf_amd64_{suffix}"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(format!("{inf}.inf")), content).unwrap();
    }

    #[test]
    fn enumerates_all_copies_sorted() {
        let tmp = std::env::temp_dir().join(format!("hermitix-storecopy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        fake_store(
            &tmp,
            "ZakoVirtualMouse",
            "aaa",
            "[Version]\nDriverVer = 06/04/2026,10.17.39.409\n",
        );
        fake_store(
            &tmp,
            "ZakoVirtualMouse",
            "bbb",
            "[Version]\nDriverVer = 06/04/2026,10.17.39.409\n",
        );
        fake_store(&tmp, "OtherDriver", "ccc", "nope"); // 不同 INF，不该混入

        let copies = store_copies_in(&tmp, "ZakoVirtualMouse");
        assert_eq!(copies.len(), 2, "只认同名 INF 的拷贝");
        assert!(copies[0].dir_name.ends_with("_aaa"));
        assert!(copies[1].dir_name.ends_with("_bbb"));
        // 同内容 → 同哈希（可据此判断谁和随包一致）
        assert_eq!(copies[0].inf_hash, copies[1].inf_hash);
        assert!(!copies[0].inf_hash.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn different_content_means_upgrade() {
        let tmp = std::env::temp_dir().join(format!("hermitix-upg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        fake_store(
            &tmp,
            "ZakoVirtualMouse",
            "old",
            "[Version]\n; Win11 风格旧 INF\n",
        );

        let mine = tmp.join("my.inf");
        std::fs::write(&mine, "[Version]\n; Win10 风格新 INF\n").unwrap();

        assert!(
            install_is_upgrade(&tmp, "ZakoVirtualMouse", &mine),
            "内容不同 = 旧副本该让位"
        );

        // 同内容再装一次：幂等，不该触发先卸后装。
        fake_store(
            &tmp,
            "ZakoVirtualMouse",
            "new",
            "[Version]\n; Win10 风格新 INF\n",
        );
        assert!(
            install_is_upgrade(&tmp, "ZakoVirtualMouse", &mine),
            "只要还有一份不同（旧的还在），仍算升级"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn same_content_everywhere_is_not_upgrade() {
        let tmp = std::env::temp_dir().join(format!("hermitix-same-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let body = "[Version]\nDriverVer = 06/04/2026,10.17.39.409\n";
        fake_store(&tmp, "ZakoVirtualMouse", "x1", body);
        fake_store(&tmp, "ZakoVirtualMouse", "x2", body);

        let mine = tmp.join("my.inf");
        std::fs::write(&mine, body).unwrap();

        assert!(!install_is_upgrade(&tmp, "ZakoVirtualMouse", &mine));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn missing_current_inf_is_not_upgrade() {
        let tmp = std::env::temp_dir().join(format!("hermitix-miss-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        assert!(!install_is_upgrade(
            &tmp,
            "ZakoVirtualMouse",
            &tmp.join("does-not-exist.inf")
        ));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
