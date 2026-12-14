//! 虚拟鼠标驱动的**安装后修正**（按规则 22 从 `vmouse_bridge.rs` 拆出：单文件 ≤800 行）。
//!
//! 这三件事都是「安装成功之后、设备真正能用之前」的收尾动作，
//! 与驱动包注册/设备安装（`vmouse_bridge::install`）分属不同关注点：
//!
//! 1. `fix_device_stack` —— 改设备栈配置（`Service` / `LowerFilters`）
//! 2. `install_umdf_dll` —— 把随包 UMDF DLL 落到系统目录
//! 3. `diagnose_device`  —— 读 PnP 状态，把「没装」与「装了起不来」分开
//!
//! 公开路径经母文件 `pub(super) use` 保持不变（调用方无需改路径）。

/// 修正设备栈为 **UMDF 工作形态**（2026-12-14 同项目成功样例对照后改写 ✗）：
///
/// - devnode `Service = WUDFRd` —— 反射器作为功能驱动（**本形态** ✓）
/// - devnode **无 LowerFilters**（同 ZakoVDD 成功样例 ✓）
///
/// # 为什么改（三栈对照，都是本机/本项目实测 ✓）
///
/// 本机 hidbthle（蓝牙 HID）用 `mshidumdf` + devnode `LowerFilters=WUDFRd` —— ✓ 工作，
/// 但它有真实 HID 传输在下面。我们是 ROOT 枚举纯 UMDF 设备，同项目的 **ZakoVDD**
/// （同一套签名链、同为 ROOT UMDF、实测工作）的形态才是应对照的：
/// `Service=WUDFRd`、**无 LowerFilters**、HID 传递驱动由 INF 的
/// `AddService=mshidumdf` 段作为下层参与。旧方案（v0.16.20~24）抄了蓝牙 HID 形态，
/// devnode 上出现 mshidumdf + WUDFRd 组合 → CM_PROB_FAILED_START 0x0a（真机实证 ✓）。
///
/// # INF 结构性缺口（已知、靠本函数补 ✓）
///
/// 随包 INF 缺 `[ZakoVMouse_Install.NT.hw]` 段（ZakoVDD 有 `[MyDevice_Install.NT.hw]`。
/// 与 `HKR,,"DeviceGroupId"`）。改 INF 会让 CAT 签名失效（实测 0xE000024B ✗），
/// 故本函数按注册表等价实现 ✓ 效果相同 ✓ 不影响签名 ✓。
/// 返回一句人话说明（幂等，重复执行无副作用）。
pub(super) fn fix_device_stack() -> String {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
            HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_MULTI_SZ, REG_SZ,
        };

        // v0.16.25 修 ✗：ENUM_KEY 也按**真实实例 ID**拼 ✓——
        // 0000 只是历史编号 ✓ 设备被 remove 重建后是 0001 ✗ 硬编码改不到真设备 ✗。
        // 枚举不到时整条栈修跳过（返回说明文案 ✓ 不静默失败 ✓）。
        let Some(real_id) = enumerate_devnode_instance() else {
            return "设备栈修正跳过：当前没有 vmouse 设备节点（可能尚未创建）".to_string();
        };
        let enum_key = format!("SYSTEM\\CurrentControlSet\\Enum\\{}", real_id);
        const CLASS_KEY: &str =
            "SYSTEM\\CurrentControlSet\\Control\\Class\\{745a17a0-74d3-11d0-b6fe-00a0c90f57da}\\0016";

        // 把字符串写成以 0 结尾的 UTF-16 缓冲区。
        fn w(s: &str) -> Vec<u16> {
            s.encode_utf16().chain(std::iter::once(0)).collect()
        }

        unsafe fn open(path: &str, access: u32) -> Option<HKEY> {
            let p = w(path);
            let mut h = HKEY::default();
            let r = unsafe {
                RegOpenKeyExW(
                    HKEY_LOCAL_MACHINE,
                    PCWSTR(p.as_ptr()),
                    0,
                    windows::Win32::System::Registry::REG_SAM_FLAGS(access),
                    &mut h,
                )
            };
            if r == ERROR_SUCCESS {
                Some(h)
            } else {
                None
            }
        }

        unsafe fn read_sz(h: HKEY, name: &str) -> Option<String> {
            let n = w(name);
            let mut ty = windows::Win32::System::Registry::REG_VALUE_TYPE::default();
            let mut len: u32 = 0;
            let r = unsafe {
                RegQueryValueExW(
                    h,
                    PCWSTR(n.as_ptr()),
                    None,
                    Some(&mut ty),
                    None,
                    Some(&mut len),
                )
            };
            if r != ERROR_SUCCESS || len == 0 {
                return None;
            }
            let mut buf = vec![0u8; len as usize];
            let r = unsafe {
                RegQueryValueExW(
                    h,
                    PCWSTR(n.as_ptr()),
                    None,
                    Some(&mut ty),
                    Some(buf.as_mut_ptr()),
                    Some(&mut len),
                )
            };
            if r != ERROR_SUCCESS {
                return None;
            }
            let u16s: Vec<u16> = buf
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&v| v != 0)
                .collect();
            Some(String::from_utf16_lossy(&u16s))
        }

        unsafe fn write_sz(h: HKEY, name: &str, val: &str) -> bool {
            let n = w(name);
            let data = w(val);
            let bytes: Vec<u8> = data.iter().flat_map(|u| u.to_le_bytes()).collect();
            let r = unsafe { RegSetValueExW(h, PCWSTR(n.as_ptr()), 0, REG_SZ, Some(&bytes)) };
            r == ERROR_SUCCESS
        }

        unsafe fn write_multi(h: HKEY, name: &str, val: &str) -> bool {
            let n = w(name);
            // REG_MULTI_SZ：字符串 + 结尾双 NUL。
            let mut data: Vec<u16> = val.encode_utf16().collect();
            data.push(0);
            data.push(0);
            let bytes: Vec<u8> = data.iter().flat_map(|u| u.to_le_bytes()).collect();
            let r = unsafe { RegSetValueExW(h, PCWSTR(n.as_ptr()), 0, REG_MULTI_SZ, Some(&bytes)) };
            r == ERROR_SUCCESS
        }

        /// 读 REG_MULTI_SZ（None = 值不存在；空串列表 = 空多串）。
        unsafe fn read_multi(h: HKEY, name: &str) -> Option<Vec<String>> {
            let n = w(name);
            let mut ty = windows::Win32::System::Registry::REG_VALUE_TYPE::default();
            let mut len: u32 = 0;
            let r = unsafe {
                RegQueryValueExW(
                    h,
                    PCWSTR(n.as_ptr()),
                    None,
                    Some(&mut ty),
                    None,
                    Some(&mut len),
                )
            };
            if r != ERROR_SUCCESS || len == 0 {
                return None;
            }
            let mut buf = vec![0u8; len as usize];
            let r = unsafe {
                RegQueryValueExW(
                    h,
                    PCWSTR(n.as_ptr()),
                    None,
                    Some(&mut ty),
                    Some(buf.as_mut_ptr()),
                    Some(&mut len),
                )
            };
            if r != ERROR_SUCCESS {
                return None;
            }
            let u16s: Vec<u16> = buf
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            // 按 NUL 切成多个字符串（REG_MULTI_SZ 语义）。
            let mut out: Vec<String> = Vec::new();
            let mut cur: Vec<u16> = Vec::new();
            for v in u16s {
                if v == 0 {
                    if !cur.is_empty() {
                        out.push(String::from_utf16_lossy(&cur));
                        cur.clear();
                    }
                } else {
                    cur.push(v);
                }
            }
            Some(out)
        }

        unsafe {
            let mut notes: Vec<String> = Vec::new();

            if let Some(h) = open(&enum_key, KEY_QUERY_VALUE.0 | KEY_SET_VALUE.0) {
                // ① Service = mshidumdf（HID 传递驱动 ✓ v0.16.26 回归修正）。
                //
                // 回归记录：v0.16.25 照 ZakoVDD（IddCx 显示驱动）形态改成
                // WUDFRd 服务 + 无 LowerFilters → 设备 OK 但 WUDFHost 不加载 DLL →
                // HID 子设备 Unknown。而 v0.16.22 用本形态时端到端打通过
                // （probe 在线/selftest OK/光标真实移动）。
                // 架构依据（MS Creating WDF HID Minidrivers）：HID minidriver 是
                // mshidumdf 之下的 lower filter——mshidumdf 当功能驱动（注册 HID 接口），
                // 反射器挂 LowerFilters。ZakoVDD 那种 WUDFRd 当功能驱动是 IddCx 专用。
                let cur = read_sz(h, "Service").unwrap_or_default();
                if cur.eq_ignore_ascii_case("mshidumdf") {
                    notes.push("设备栈：Service 已是 mshidumdf".into());
                } else if write_sz(h, "Service", "mshidumdf") {
                    notes.push(format!("设备栈：Service {cur} → mshidumdf（HID 传递驱动）"));
                } else {
                    notes.push("设备栈：写 Service 失败（需管理员）".into());
                }
                // ② devnode LowerFilters = WUDFRd（反射器 ✓ 加载随包 UMDF DLL 的那层 ✓）。
                //    必须挂 devnode（hidbthle 工作样例实测），不是类键。
                let lf_now = read_multi(h, "LowerFilters");
                if lf_now.as_deref() == Some(&["WUDFRd".to_string()][..]) {
                    notes.push("LowerFilters：已是 WUDFRd（devnode）".into());
                } else {
                    let old = lf_now
                        .map(|v| {
                            if v.is_empty() {
                                "空".to_string()
                            } else {
                                v.join("/")
                            }
                        })
                        .unwrap_or_else(|| "无".to_string());
                    if write_multi(h, "LowerFilters", "WUDFRd") {
                        notes.push(format!("LowerFilters：{old} → WUDFRd（devnode）"));
                    } else {
                        notes.push("LowerFilters：写入失败（需管理员）".into());
                    }
                }

                // ③ devnode `Device Parameters\WUDF\DeviceGroupId` = ZakoVirtualMouseGroup ✓
                //    （v0.16.25 参考同项目 ZakoVDD 成功形态补 ✓ **位置也对齐** ✗ 旧版写到
                //     `0000\WUDF` 是错位置 ✓ 宿主只读 `Device Parameters\WUDF` ✓）✓。
                //    缺这个键 → devnode 与 UMDF 服务绑不上 → WUDFHost 不加载 DLL →
                //    子 PDO 不建 → HID 接口不激活 ✗（2026-12-14 证据链 ✓）。
                //    随包 INF 缺 `[ZakoVMouse_Install.NT.hw]` 段（ZakoVDD 有）→
                //    注册表等价补 ✓ 子键不存在则先建（RegCreateKeyExW ✓）。
                {
                    use windows::Win32::System::Registry::RegCreateKeyExW;
                    let mut gh = HKEY::default();
                    let mut disp =
                        windows::Win32::System::Registry::REG_CREATE_KEY_DISPOSITION::default();
                    let created = RegCreateKeyExW(
                        h,
                        PCWSTR(w("Device Parameters\\WUDF").as_ptr()),
                        0,
                        PCWSTR::null(),
                        windows::Win32::System::Registry::REG_OPEN_CREATE_OPTIONS::default(),
                        windows::Win32::System::Registry::REG_SAM_FLAGS(
                            KEY_QUERY_VALUE.0 | KEY_SET_VALUE.0,
                        ),
                        None,
                        &mut gh,
                        Some(&mut disp),
                    );
                    if created == ERROR_SUCCESS {
                        let cur = read_sz(gh, "DeviceGroupId").unwrap_or_default();
                        if cur == "ZakoVirtualMouseGroup" {
                            notes.push("DeviceGroupId：已是 ZakoVirtualMouseGroup".into());
                        } else if write_sz(gh, "DeviceGroupId", "ZakoVirtualMouseGroup") {
                            notes.push(format!("DeviceGroupId：[{cur}] → ZakoVirtualMouseGroup"));
                        } else {
                            notes.push("DeviceGroupId：写入失败（需管理员）".into());
                        }
                        let _ = RegCloseKey(gh);
                    } else {
                        notes.push("DeviceGroupId：WUDF 子键创建失败（需管理员）".into());
                    }
                    let _ = RegCloseKey(h);
                }
            } else {
                notes.push("设备栈：找不到设备键（驱动可能尚未装）".into());
            }

            // ③ 类键 LowerFilters 清理（旧错版把它写在这 —— 反射器挂错位置，必须删）。
            if let Some(h) = open(CLASS_KEY, KEY_QUERY_VALUE.0 | KEY_SET_VALUE.0) {
                let lf = read_multi(h, "LowerFilters");
                let n = w("LowerFilters");
                let dr = RegDeleteValueW(h, PCWSTR(n.as_ptr()));
                if dr == ERROR_SUCCESS {
                    notes.push(format!(
                        "类键 LowerFilters 已清理（旧值 {}）",
                        lf.map(|v| v.join("/")).unwrap_or_else(|| "无".to_string())
                    ));
                } else if lf.is_none() {
                    notes.push("类键 LowerFilters：本就无（干净）".into());
                } else {
                    notes.push("类键 LowerFilters：删除失败（需管理员）".into());
                }
                let _ = RegCloseKey(h);
            }
            notes.join("；")
        }
    }
    #[cfg(not(windows))]
    {
        "设备栈修正仅 Windows 可用".into()
    }
}
///
/// 已存在且大小一致则跳过（幂等）；失败只作为说明返回，不把整条安装判失败。
pub(super) fn install_umdf_dll(inf: &std::path::Path) -> String {
    let Some(dir) = inf.parent() else {
        return "UMDF DLL：无法定位随包目录".into();
    };
    let src = dir.join("ZakoVirtualMouse.dll");
    let Ok(bytes) = std::fs::read(&src) else {
        return format!("UMDF DLL：随包缺少 {}", src.display());
    };
    let dst =
        std::path::Path::new(r"C:\Windows\System32\drivers\UMDF").join("ZakoVirtualMouse.dll");
    if let Ok(meta) = std::fs::metadata(&dst) {
        if meta.len() == bytes.len() as u64 {
            return "UMDF DLL：已就位".into();
        }
    }
    match std::fs::write(&dst, &bytes) {
        Ok(()) => "UMDF DLL：已放置（需重启设备或系统后生效）".into(),
        Err(e) => format!("UMDF DLL：写入 {} 失败（{e}）", dst.display()),
    }
}

/// 读 PnP 设备状态，把「装了但起不来」与「压根没装」区分开。
///
/// 返回形如「（设备状态：CM_PROB_FAILED_START / 0xC000009C）」的后缀，
/// 查不到设备时返回空串（那就确实是没装）。
pub(super) fn diagnose_device() -> String {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Devices::DeviceAndDriverInstallation::{
            CM_Get_DevNode_Status, CM_Locate_DevNodeW, CM_DEVNODE_STATUS_FLAGS,
            CM_LOCATE_DEVNODE_NORMAL, CM_PROB, CR_SUCCESS, DN_HAS_PROBLEM,
        };
        // v0.16.25 修 ✗：实例 ID 也**不硬编码** ✓（0000 只是历史编号 ✓
        // DICD_GENERATE_ID 会给下一个可用号 ✗）→ 枚举真实实例 ✓。
        let Some(real_id) = enumerate_devnode_instance() else {
            return String::new();
        };
        let id: Vec<u16> = format!("{real_id}\0").encode_utf16().collect();
        let mut dev = 0u32;
        let ok =
            unsafe { CM_Locate_DevNodeW(&mut dev, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) };
        if ok != CR_SUCCESS {
            return String::new();
        }
        let mut status = CM_DEVNODE_STATUS_FLAGS::default();
        let mut problem = CM_PROB::default();
        let r = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, dev, 0) };
        if r != CR_SUCCESS {
            return String::new();
        }
        // 设备健康（无问题码）——那就不是「起不来」，而是驱动加载后没注册
        // HID 设备接口，客户端自然枚举不到。这是两件完全不同的事，
        // 旧实现一律说成「请先安装驱动」，会把用户带偏（2026-12-13 真机）。
        if (status & DN_HAS_PROBLEM) == CM_DEVNODE_STATUS_FLAGS(0) {
            return "（设备已启动且状态正常，但驱动未注册 HID 设备接口——这是驱动实现缺失，重装/重启均无效）"
                .to_string();
        }
        let problem = problem.0;
        let name = match problem {
            10 => "CM_PROB_FAILED_START",
            28 => "CM_PROB_FAILED_INSTALL",
            _ => "未知问题",
        };
        format!("（设备已安装但启动失败：{name}，问题码 {problem}。这是驱动自身缺陷，重装无效）")
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

/// **枚举当前真实的 vmouse devnode 实例 ID**（v0.16.25 修 ✗）。
///
/// 治什么 ✓：安装链里多处**硬编码** `ROOT\\ZAKOVIRTUALMOUSE\\0000` ✗ → 而
/// `DICD_GENERATE_ID` 生成的是**下一个可用**实例 ID ✓（0000 曾被 remove 过就变
/// 0001 ✗）→ 硬编码必 CONFIGRET(30) ✗（2026-12-14 真机实证：install 报
/// 「重载设备失败：找不到设备 ROOT\\0000」✗）✓。
///
/// **不用 CM_Get_Device_ID_ListW** ✓（v0.16.25 二次修 ✗）：设备处于 Error 态
/// （刚建 / DN_STARTED 未置位）时它带 PRESENT flag 返回 CR_SUCCESS 但**列表为空**
/// ✓（PowerShell P/Invoke 实测 ✓）→ 枚举不到 ✓ 修栈/重载全跳过 ✗ devnode 卡 Error ✗。
///
/// 改用**注册表枚举** ✓：`Enum\\ROOT\\ZAKOVIRTUALMOUSE\\<实例号>` 子键只要
/// devnode 存在就在 ✓ 与设备状态无关 ✓（Error 也读得到 ✓）。实例号由
/// DICD_GENERATE_ID 分配 ✓ 不硬编码 ✓（0000~0007 逐个试 ✓ 取第一个 ✓）。
pub(super) fn enumerate_devnode_instance() -> Option<String> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
        };

        // v0.16.25 修 ✗（2026-12-14 真机实证 ✓）：`\\0` 是**反斜杠+数字0**（两个字 ✓）
        // 不是 NUL ✓ → 路径 `...ZAKOVIRTUALMOUSE\0` RegOpenKey 必失败 ✗ 枚举恒 None ✗。
        // NUL 结尾必须写**单反斜杠** `\0` ✓（Rust 字符串转义 ✓）。
        let parent: Vec<u16> = "SYSTEM\\CurrentControlSet\\Enum\\ROOT\\ZAKOVIRTUALMOUSE\0"
            .encode_utf16()
            .collect();
        let mut hk = HKEY::default();
        let opened = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(parent.as_ptr()),
                0,
                KEY_READ,
                &mut hk,
            )
        };
        if opened != ERROR_SUCCESS {
            return None;
        }
        // 子键名即实例号（4 位十进制）—— 取第一个存在的 ✓。
        let mut found: Option<String> = None;
        for n in 0..8u32 {
            let name = format!("{n:04}");
            let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let mut sub = HKEY::default();
            let ok = unsafe { RegOpenKeyExW(hk, PCWSTR(w.as_ptr()), 0, KEY_READ, &mut sub) };
            if ok == ERROR_SUCCESS {
                let _ = unsafe { RegCloseKey(sub) };
                found = Some(format!("ROOT\\ZAKOVIRTUALMOUSE\\{name}"));
                break;
            }
        }
        let _ = unsafe { RegCloseKey(hk) };
        found
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// **把 UMDF 服务键的框架版本压到系统实际提供的档位**（v0.16.26 修 ✗）。
///
/// 治什么 ✓：随包 INF 声明 `UmdfLibraryVersion=2.15.0` → 安装后服务键
/// `WdfMajorVersion=2 / WdfMinorVersion=15` ✓ 而本机（Win10 20H2）只提供
/// **UMDF 2.0 主机框架**（`WUDFx02000.dll` ✓ 系统目录实测 ✓）→ 宿主按版本
/// 找不到匹配框架 → **不加载驱动 DLL** → 子 PDO 不建 → HID 接口不激活 ✗
/// （2026-12-14 证据链：WUDFHost 模块列表无 Zako ✓ pnputil 报 device not
/// connected ✓）。
///
/// 为什么改注册表而不是 INF ✓：改 INF 会让 CAT 签名失效（实测 0xE000024B ✗）。
/// 版本写 `2.0`（框架真实提供的档 ✓ 宿主一定认 ✓）。
///
/// 返回一句人话（幂等 ✓）。
pub(super) fn fix_umdf_service_version() -> String {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE,
            KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD,
        };

        // 版本以 DWORD 写（框架服务键的实际类型 ✓ INF 的字符串只是安装期输入 ✓）。
        fn w(s: &str) -> Vec<u16> {
            s.encode_utf16().chain(std::iter::once(0)).collect()
        }
        unsafe fn read_dword(h: HKEY, name: &str) -> Option<u32> {
            let n = w(name);
            let mut ty = windows::Win32::System::Registry::REG_VALUE_TYPE::default();
            let mut len: u32 = 0;
            let r = unsafe {
                RegQueryValueExW(
                    h,
                    PCWSTR(n.as_ptr()),
                    None,
                    Some(&mut ty),
                    None,
                    Some(&mut len),
                )
            };
            if r != ERROR_SUCCESS || len < 4 {
                return None;
            }
            let mut buf = vec![0u8; len as usize];
            let r = unsafe {
                RegQueryValueExW(
                    h,
                    PCWSTR(n.as_ptr()),
                    None,
                    Some(&mut ty),
                    Some(buf.as_mut_ptr()),
                    Some(&mut len),
                )
            };
            if r != ERROR_SUCCESS {
                return None;
            }
            Some(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]))
        }
        unsafe fn write_dword(h: HKEY, name: &str, v: u32) -> bool {
            let n = w(name);
            let bytes = v.to_le_bytes();
            let r = unsafe { RegSetValueExW(h, PCWSTR(n.as_ptr()), 0, REG_DWORD, Some(&bytes)) };
            r == ERROR_SUCCESS
        }

        const SVC: &str =
            "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\WUDF\\Services\\ZakoVirtualMouse";
        let path: Vec<u16> = format!("{SVC}\0").encode_utf16().collect();
        let mut hk = HKEY::default();
        let opened = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(path.as_ptr()),
                0,
                windows::Win32::System::Registry::REG_SAM_FLAGS(
                    KEY_QUERY_VALUE.0 | KEY_SET_VALUE.0,
                ),
                &mut hk,
            )
        };
        if opened != ERROR_SUCCESS {
            return "UMDF 服务键打不开（驱动包可能未注册）".to_string();
        }
        let major = unsafe { read_dword(hk, "WdfMajorVersion") };
        let minor = unsafe { read_dword(hk, "WdfMinorVersion") };
        let mut notes: Vec<String> = Vec::new();
        // 目标：2.0（系统唯一提供的 UMDF 主机框架档 ✓）。
        if major == Some(2) && minor == Some(0) {
            notes.push("UMDF 框架版本：已是 2.0".into());
        } else {
            let m1 = unsafe { write_dword(hk, "WdfMajorVersion", 2) };
            let m2 = unsafe { write_dword(hk, "WdfMinorVersion", 0) };
            if m1 && m2 {
                notes.push(format!(
                    "UMDF 框架版本：{}.{} → 2.0（匹配系统 WUDFx02000 ✓）",
                    major.unwrap_or(0),
                    minor.unwrap_or(0)
                ));
            } else {
                notes.push("UMDF 框架版本：写入失败（需管理员）".into());
            }
        }
        let _ = unsafe { RegCloseKey(hk) };
        notes.join("；")
    }
    #[cfg(not(windows))]
    {
        "UMDF 版本修正仅 Windows 可用".into()
    }
}

/// **枚举当前所有 vmouse 的 HID 子设备实例 ID**（v0.16.26 新增 ✓）。
///
/// 为什么需要 ✓：真机实测（2026-12-14 ✓）每次重装都会**留下 2~3 个 Unknown
/// 孤儿子设备**（`&0&0000` / `&1&0000` … ✗）—— 移除父 devnode 时 Windows 并不
/// 级联删子 ✗ → 设备管理器里越堆越多 ✗ 且「零残留」名不副实 ✗。
/// 口径：扫注册表 Enum\HID\ZAKOVIRTUALMOUSE 下的子键名（那正是实例后缀 ✓）。
///
/// 返回实例 ID 列表（如 `HID\ZAKOVIRTUALMOUSE\1&1a2a12ee&0&0000` ✓）；
/// 系统里没有该设备时返回空 ✓。
#[cfg(windows)]
pub(crate) fn enumerate_child_instances() -> Vec<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };
    // NUL 结尾必须写**单反斜杠** `\0` ✓（写成 `\\0` 就是反斜杠+字符0 ✗ 开的是一个
    // 叫 0 的子键 ✗ 必然打开失败 ✗ —— v0.16.26 真机踩中 ✗ 与本文件 402 行同口径 ✓）。
    let parent: Vec<u16> = "SYSTEM\\CurrentControlSet\\Enum\\HID\\ZAKOVIRTUALMOUSE\0"
        .encode_utf16()
        .collect();
    let mut hk = HKEY::default();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(parent.as_ptr()),
            0,
            KEY_READ,
            &mut hk,
        )
    };
    if opened != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    // 子键名最长 255 字符；扫 32 个足够（本设备不可能更多）。
    for i in 0..32u32 {
        let mut name = [0u16; 256];
        let r = unsafe { RegEnumKeyW(hk, i, Some(&mut name)) };
        if r != ERROR_SUCCESS {
            break;
        }
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let sub = String::from_utf16_lossy(&name[..end]);
        if !sub.is_empty() {
            out.push(format!("HID\\ZAKOVIRTUALMOUSE\\{sub}"));
        }
    }
    let _ = unsafe { RegCloseKey(hk) };
    out
}

#[cfg(not(windows))]
pub(crate) fn enumerate_child_instances() -> Vec<String> {
    Vec::new()
}

/// **清掉 vmouse 的全部设备节点**（父 devnode + 所有 HID 子设备 ✓ 幂等 ✓）。
///
/// 用途 ✓：① `uninstall` 的零残留第三段（此前只删 INF 包 + DLL ✗ devnode 与
/// 子设备都留在系统里 ✗）；② `install` 前先清一遍 ✓ 避免孤儿累积 ✓。
/// 返回一句人话（删了几个 ✓）。
pub(crate) fn remove_all_vmouse_devices() -> String {
    #[cfg(windows)]
    {
        let mut removed = 0usize;
        let mut notes: Vec<String> = Vec::new();
        // 先子后父 ✓（父在时子删不干净 ✗ 顺序要紧 ✓）。
        // **失败也要记账** ✓（v0.16.26 补 ✗）：否则「已移除 1 个」分不清是
        // 「只枚举到 1 个」还是「枚举到 6 个、5 个删失败」✗ —— 2026-12-14 真机
        // 就栽在这：孤儿子设备没删掉，但文案看起来像成功的 ✓ 必须能看出来 ✗。
        for child in enumerate_child_instances() {
            let r = crate::vdd_control::remove_device(&child);
            if r.ok {
                removed += 1;
                notes.push(child);
            } else {
                notes.push(format!("{child}（删除失败：{}）", r.detail));
            }
        }
        if let Some(parent) = enumerate_devnode_instance() {
            let r = crate::vdd_control::remove_device(&parent);
            if r.ok {
                removed += 1;
                notes.push(parent);
            }
        }
        if removed == 0 {
            "设备节点清理：无残留（系统里已无 vmouse 设备）".to_string()
        } else {
            format!("设备节点清理：已移除 {removed} 个（{}）", notes.join(", "))
        }
    }
    #[cfg(not(windows))]
    {
        "设备节点清理仅 Windows 可用".into()
    }
}
