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

/// 修正设备栈为 **Microsoft 官方 UMDF HID 栈**（对齐系统自带 hidbthle.inf 的实机样例）：
/// - devnode `Service = mshidumdf` —— HID 传递驱动，**它负责注册 HID 设备接口**（关键！）
/// - devnode `LowerFilters = WUDFRd` —— UMDF 反射器，负责把随包 DLL 加载进来
///
/// # 2026-12-13 根因修正（上一轮改错了，真实失败原因在这）
///
/// 旧实现把 Service 从 `mshidumdf` 改成 `WUDFRd`、并把 LowerFilters 写到**类键**。
/// 结果：反射器加载了 DLL（设备能 Started），但 HID 传递驱动被移出设备栈 ——
/// **HID 设备接口从未注册** → 客户端（按 HID 接口枚举 + VID 1ACE/PID 0002）永远找不到。
///
/// 本机工作样例实测栈（BTHLE HID 设备，同为 HIDClass {745a17a0-...}）：
/// - `Enum\BTHLEDevice\…` 的 Service=`mshidumdf`、devnode `LowerFilters`=`WUDFRd`、类键无过滤器
/// - 其 INF（`C:\Windows\INF\hidbthle.inf`）同时声明
///   `AddService=mshidumdf,…` 与 `HKR,,"LowerFilters",0x00010008,"WUDFRd"`。
///
/// 原始 INF 为何失败：两条 AddService 都在，但**缺 `HKR LowerFilters`** →
/// mshidumdf 起来了、反射器没挂上 → 设备 CM_PROB_FAILED_START（无 DLL 可加载）。
///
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

        const ENUM_KEY: &str = "SYSTEM\\CurrentControlSet\\Enum\\ROOT\\ZAKOVIRTUALMOUSE\\0000";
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

        unsafe fn write_sz(h: HKEY, name: &str, val: &str) -> bool {
            let n = w(name);
            let data = w(val);
            let bytes: Vec<u8> = data.iter().flat_map(|u| u.to_le_bytes()).collect();
            let r = unsafe { RegSetValueExW(h, PCWSTR(n.as_ptr()), 0, REG_SZ, Some(&bytes)) };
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

            if let Some(h) = open(ENUM_KEY, KEY_QUERY_VALUE.0 | KEY_SET_VALUE.0) {
                let cur = read_sz(h, "Service").unwrap_or_default();
                if cur.eq_ignore_ascii_case("mshidumdf") {
                    notes.push("设备栈：Service 已是 mshidumdf".into());
                } else if write_sz(h, "Service", "mshidumdf") {
                    notes.push(format!("设备栈：Service {cur} → mshidumdf"));
                } else {
                    notes.push("设备栈：写 Service 失败（需管理员）".into());
                }
                // ② devnode LowerFilters = WUDFRd（反射器 —— 加载随包 UMDF DLL 的那层）。
                //    必须挂在 **devnode** 上（hidbthle 工作样例实测），不是类键。
                let lf_now = read_multi(h, "LowerFilters");
                if lf_now.as_deref() == Some(&["WUDFRd".to_string()][..]) {
                    notes.push("LowerFilters：已是 WUDFRd（devnode）".into());
                } else if write_multi(h, "LowerFilters", "WUDFRd") {
                    notes.push(format!(
                        "LowerFilters：{} → WUDFRd（devnode）",
                        lf_now
                            .map(|v| if v.is_empty() {
                                "空".to_string()
                            } else {
                                v.join("/")
                            })
                            .unwrap_or_else(|| "无".to_string())
                    ));
                } else {
                    notes.push("LowerFilters：写入失败（需管理员）".into());
                }
                let _ = RegCloseKey(h);
            } else {
                notes.push("设备栈：找不到设备键（驱动可能尚未装）".into());
            }

            // ③ 类键 LowerFilters 清理（旧错版把它写在这 —— 反射器会挂错位置，必须删）。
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

/// 把随包 UMDF DLL 复制到系统 UMDF 目录（INF 里 `DefaultDestDir=13` 即此路径）。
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
        // 与 INF 的 [Standard.NTamd64] 段一致。
        let id: Vec<u16> = "ROOT\\ZAKOVIRTUALMOUSE\\0000\0".encode_utf16().collect();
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
            31 => "CM_PROB_FAILED_ADD",
            43 => "CM_PROB_FAILED_POST_START",
            _ => "未知问题",
        };
        format!("（设备已安装但启动失败：{name}，问题码 {problem}。这是驱动自身缺陷，重装无效）")
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}
