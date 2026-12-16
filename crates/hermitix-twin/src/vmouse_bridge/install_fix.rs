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

use crate::{tr, trf};

///
/// 但它有真实 HID 传输在下面。我们是 ROOT 枚举纯 UMDF 设备，同项目的 **ZakoVDD**
/// （同一套签名链、同为 ROOT UMDF、实测工作）的形态才是应对照的：
/// `Service=WUDFRd`、**无 LowerFilters**、HID 传递驱动由 INF 的
///
///
/// 随包 INF 缺 `[ZakoVMouse_Install.NT.hw]` 段（ZakoVDD 有 `[MyDevice_Install.NT.hw]`。
/// 返回 (一句人话说明, 是否因无设备节点而跳过)（幂等，重复执行无副作用）。
pub(super) fn fix_device_stack() -> (String, bool) {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
            HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_MULTI_SZ, REG_SZ,
        };

        let Some(real_id) = enumerate_devnode_instance() else {
            // 结构化跳过位：install_flow 的重试逻辑据此判定，不得再对 note 做
            // 中文子串匹配——note 键化后 en 文案不含「跳过」，子串匹配会让 en 环境漏重试。
            return (tr!("vm.stack_fix_skipped"), true);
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
                //
                // WUDFRd 服务 + 无 LowerFilters → 设备 OK 但 WUDFHost 不加载 DLL →
                // （probe 在线/selftest OK/光标真实移动）。
                // 架构依据（MS Creating WDF HID Minidrivers）：HID minidriver 是
                // mshidumdf 之下的 lower filter——mshidumdf 当功能驱动（注册 HID 接口），
                // 反射器挂 LowerFilters。ZakoVDD 那种 WUDFRd 当功能驱动是 IddCx 专用。
                let cur = read_sz(h, "Service").unwrap_or_default();
                if cur.eq_ignore_ascii_case("mshidumdf") {
                    notes.push(tr!("vm.stack_service_ok"));
                } else if write_sz(h, "Service", "mshidumdf") {
                    notes.push(trf!("vm.stack_service_set", &[("cur", &cur)]));
                } else {
                    notes.push(tr!("vm.stack_service_fail"));
                }
                //    必须挂 devnode（hidbthle 工作样例实测），不是类键。
                let lf_now = read_multi(h, "LowerFilters");
                if lf_now.as_deref() == Some(&["WUDFRd".to_string()][..]) {
                    notes.push(tr!("vm.stack_lf_ok"));
                } else {
                    let old = lf_now
                        .map(|v| {
                            if v.is_empty() {
                                tr!("vm.val_empty")
                            } else {
                                v.join("/")
                            }
                        })
                        .unwrap_or_else(|| tr!("vm.val_none"));
                    if write_multi(h, "LowerFilters", "WUDFRd") {
                        notes.push(trf!("vm.stack_lf_set", &[("old", &old)]));
                    } else {
                        notes.push(tr!("vm.stack_lf_fail"));
                    }
                }

                //    缺这个键 → devnode 与 UMDF 服务绑不上 → WUDFHost 不加载 DLL →
                //    随包 INF 缺 `[ZakoVMouse_Install.NT.hw]` 段（ZakoVDD 有）→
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
                            notes.push(tr!("vm.stack_dgid_ok"));
                        } else if write_sz(gh, "DeviceGroupId", "ZakoVirtualMouseGroup") {
                            notes.push(trf!("vm.stack_dgid_set", &[("cur", &cur)]));
                        } else {
                            notes.push(tr!("vm.stack_dgid_fail"));
                        }
                        let _ = RegCloseKey(gh);
                    } else {
                        notes.push(tr!("vm.stack_dgid_create_fail"));
                    }
                    let _ = RegCloseKey(h);
                }
            } else {
                notes.push(tr!("vm.stack_no_key"));
            }

            // ③ 类键 LowerFilters 清理（旧错版把它写在这 —— 反射器挂错位置，必须删）。
            if let Some(h) = open(CLASS_KEY, KEY_QUERY_VALUE.0 | KEY_SET_VALUE.0) {
                let lf = read_multi(h, "LowerFilters");
                let n = w("LowerFilters");
                let dr = RegDeleteValueW(h, PCWSTR(n.as_ptr()));
                if dr == ERROR_SUCCESS {
                    notes.push(trf!(
                        "vm.stack_class_cleaned",
                        &[(
                            "old",
                            &lf.map(|v| v.join("/"))
                                .unwrap_or_else(|| tr!("vm.val_none"))
                        )]
                    ));
                } else if lf.is_none() {
                    notes.push(tr!("vm.stack_class_clean"));
                } else {
                    notes.push(tr!("vm.stack_class_fail"));
                }
                let _ = RegCloseKey(h);
            }
            (notes.join("；"), false)
        }
    }
    #[cfg(not(windows))]
    {
        (tr!("vm.stack_non_win"), false)
    }
}
///
/// 已存在且大小一致则跳过（幂等）；失败只作为说明返回，不把整条安装判失败。
pub(super) fn install_umdf_dll(inf: &std::path::Path) -> String {
    let Some(dir) = inf.parent() else {
        return tr!("vm.dll_no_dir");
    };
    let src = dir.join("ZakoVirtualMouse.dll");
    let Ok(bytes) = std::fs::read(&src) else {
        return trf!("vm.dll_missing_src", &[("src", &src.display().to_string())]);
    };
    let dst =
        std::path::Path::new(r"C:\Windows\System32\drivers\UMDF").join("ZakoVirtualMouse.dll");
    if let Ok(meta) = std::fs::metadata(&dst) {
        if meta.len() == bytes.len() as u64 {
            return tr!("vm.dll_in_place");
        }
    }
    match std::fs::write(&dst, &bytes) {
        Ok(()) => tr!("vm.dll_placed"),
        Err(e) => trf!(
            "vm.dll_write_fail",
            &[("dst", &dst.display().to_string()), ("e", &e.to_string())]
        ),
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
        if (status & DN_HAS_PROBLEM) == CM_DEVNODE_STATUS_FLAGS(0) {
            return tr!("vm.diag_no_hid");
        }
        let problem = problem.0;
        let name = match problem {
            10 => "CM_PROB_FAILED_START".to_string(),
            28 => "CM_PROB_FAILED_INSTALL".to_string(),
            _ => tr!("vm.diag_unknown"),
        };
        trf!(
            "vm.diag_failed_start",
            &[("name", &name), ("code", &problem.to_string())]
        )
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

///
/// （刚建 / DN_STARTED 未置位）时它带 PRESENT flag 返回 CR_SUCCESS 但**列表为空**
///
pub(super) fn enumerate_devnode_instance() -> Option<String> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
        };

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

pub(super) fn fix_umdf_service_version() -> String {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE,
            KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD,
        };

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
            return tr!("vm.umdf_key_fail");
        }
        let major = unsafe { read_dword(hk, "WdfMajorVersion") };
        let minor = unsafe { read_dword(hk, "WdfMinorVersion") };
        let mut notes: Vec<String> = Vec::new();
        if major == Some(2) && minor == Some(0) {
            notes.push(tr!("vm.umdf_ver_ok"));
        } else {
            let m1 = unsafe { write_dword(hk, "WdfMajorVersion", 2) };
            let m2 = unsafe { write_dword(hk, "WdfMinorVersion", 0) };
            if m1 && m2 {
                notes.push(trf!(
                    "vm.umdf_ver_set",
                    &[
                        ("a", &major.unwrap_or(0).to_string()),
                        ("b", &minor.unwrap_or(0).to_string())
                    ]
                ));
            } else {
                notes.push(tr!("vm.umdf_ver_fail"));
            }
        }
        let _ = unsafe { RegCloseKey(hk) };
        notes.join("；")
    }
    #[cfg(not(windows))]
    {
        tr!("vm.umdf_non_win")
    }
}

#[cfg(windows)]
pub(crate) fn enumerate_child_instances() -> Vec<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };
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

pub(crate) fn remove_all_vmouse_devices() -> String {
    #[cfg(windows)]
    {
        let mut removed = 0usize;
        let mut notes: Vec<String> = Vec::new();
        for child in enumerate_child_instances() {
            let r = crate::vdd_control::remove_device(&child);
            if r.ok {
                removed += 1;
                notes.push(child);
            } else {
                notes.push(trf!(
                    "vm.clean_fail_item",
                    &[("child", &child), ("e", &r.detail)]
                ));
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
            tr!("vm.clean_none")
        } else {
            trf!(
                "vm.clean_removed",
                &[("n", &removed.to_string()), ("notes", &notes.join(", "))]
            )
        }
    }
    #[cfg(not(windows))]
    {
        tr!("vm.clean_non_win")
    }
}
