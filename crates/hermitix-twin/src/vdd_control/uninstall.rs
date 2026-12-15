//! 驱动卸载与零残留（规则 22 从 install.rs 拆出）。
//!
//! 含：unregister_all_copies（枚举卸全部 INF 副本）、remove_installed_dll +
//! installed_dll_path（删已装 UMDF DLL）、unregister_driver_package（单个发布名）。
//! 公开路径经 vdd_control 的 re-export 不变。

use super::*;
use crate::{tr, trf};

#[cfg(windows)]
pub fn unregister_all_copies(inf_basename: &str) -> InstallOutcome {
    let copies = crate::vdd_control::store_copies_in(
        std::path::Path::new(crate::vdd_control::DRIVER_STORE),
        inf_basename,
    );
    if copies.is_empty() {
        return InstallOutcome::ok(trf!("vu.no_copy", &[("n", inf_basename)]));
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
        InstallOutcome::ok(trf!(
            "vu.all_copies_removed",
            &[("n", &done.len().to_string()), ("d", &done.join("、"))]
        ))
    } else if done.is_empty() {
        InstallOutcome::fail(trf!("vu.all_fail", &[("f", &failed.join("；"))]), 1)
    } else {
        InstallOutcome::fail(
            trf!(
                "vu.partial_fail",
                &[("n", &done.len().to_string()), ("f", &failed.join("；"))]
            ),
            1,
        )
    }
}

#[cfg(not(windows))]
pub fn unregister_all_copies(inf_basename: &str) -> InstallOutcome {
    let _ = inf_basename;
    InstallOutcome::fail(tr!("vu.non_win"), 0)
}

#[cfg(windows)]
pub fn remove_installed_dll(dll_name: &str) -> InstallOutcome {
    let path = installed_dll_path(dll_name);
    let Some(p) = path else {
        return InstallOutcome::ok(trf!("vu.no_dll", &[("n", dll_name)]));
    };
    match std::fs::remove_file(&p) {
        Ok(()) => InstallOutcome::ok(trf!("vu.dll_deleted", &[("p", &(p.display()).to_string())])),
        Err(e) => InstallOutcome::fail(
            trf!(
                "vu.dll_del_fail",
                &[("p", &(p.display()).to_string()), ("e", &e.to_string())]
            ),
            1,
        ),
    }
}

#[cfg(not(windows))]
pub fn remove_installed_dll(dll_name: &str) -> InstallOutcome {
    let _ = dll_name;
    InstallOutcome::ok(tr!("vu.non_win_dll"))
}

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
/// 幂等：包已不在（Win32 码 2 = 文件不存在）按成功处理，对齐 remove_device 的
/// 「干净起点」口径——判定详见 classify_uninstall_result。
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
            return InstallOutcome::fail(tr!("vu.no_pkg"), 2);
        }
        let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let r = unsafe { SetupUninstallOEMInfW(PCWSTR(w.as_ptr()), 0x1, None) };
        let succeeded = r.as_bool();
        // 失败才取 GetLastError（成功时末次错误值不可信）。
        let code = if succeeded {
            0
        } else {
            unsafe { windows::Win32::Foundation::GetLastError().0 }
        };
        classify_uninstall_result(succeeded, code, &name)
    }
    #[cfg(not(windows))]
    {
        let _ = inf_name;
        InstallOutcome::fail(tr!("vu.non_win"), 0)
    }
}

/// SetupUninstallOEMInfW 结果分类（纯函数：真实 Win32 失败路径无法安全单测，
/// 判定外置供文件末尾 tests 模块覆盖）。
///
/// code=2（ERROR_FILE_NOT_FOUND）= 包已不在驱动存储 = 「已卸载」→ 幂等成功，
/// 对齐 remove_device 的「设备不在（无需移除）」口径：调用方要的是「干净起点」，
/// 不是「这次调用是否真做了事」——重复卸载/部分副本已失时不得报失败
/// （2026-12-16 缺陷修复）。其余错误码行为不变：fail + hint + 原码。
#[cfg(windows)]
fn classify_uninstall_result(succeeded: bool, code: u32, name: &str) -> InstallOutcome {
    if succeeded {
        return InstallOutcome::ok(trf!("vu.uninstalled", &[("n", name)]));
    }
    if code == 2 {
        return InstallOutcome::ok(trf!("vu.pkg_absent", &[("n", name)]));
    }
    InstallOutcome::fail(
        trf!(
            "vu.uninstall_fail",
            &[("h", &InstallOutcome::hint_for(code))]
        ),
        code,
    )
}

/// 移除一个已存在的 devnode（DIF_REMOVE，需管理员；幂等：设备不在时按成功处理）。
///
/// HID 子 PDO（Windows 不认鼠标、客户端拿不到可用接口）；必须 remove 后由
/// 安装器重建 devnode 才会完整生成 HID 子设备 + Mouse 类子设备。
/// vmouse install 前先调它，保证「干净起点」。
///
/// 传实例 ID，如 "ROOT\\ZAKOVIRTUALMOUSE\\0000"。
#[cfg(windows)]
pub fn remove_device(instance_id: &str) -> InstallOutcome {
    use windows::core::PCWSTR;
    use windows::Win32::Devices::DeviceAndDriverInstallation::*;

    let wide: Vec<u16> = instance_id
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let Ok(set) = (unsafe { SetupDiCreateDeviceInfoList(None, None) }) else {
        return InstallOutcome::fail(tr!("vu.devinfo_list_fail"), 1);
    };
    let mut info = SP_DEVINFO_DATA {
        cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    };
    let open_ok =
        unsafe { SetupDiOpenDeviceInfoW(set, PCWSTR(wide.as_ptr()), None, 0, Some(&mut info)) };
    if open_ok.is_err() {
        let _ = unsafe { SetupDiDestroyDeviceInfoList(set) };
        // 设备不在：调用方要的就是「干净起点」，按幂等成功处理。
        return InstallOutcome::ok(trf!("vu.dev_absent", &[("id", instance_id)]));
    }
    let params = SP_REMOVEDEVICE_PARAMS {
        ClassInstallHeader: SP_CLASSINSTALL_HEADER {
            cbSize: std::mem::size_of::<SP_CLASSINSTALL_HEADER>() as u32,
            InstallFunction: DIF_REMOVE,
        },
        Scope: DI_REMOVEDEVICE_GLOBAL,
        ..Default::default()
    };
    let params_ok = unsafe {
        SetupDiSetClassInstallParamsW(
            set,
            Some(&mut info as *mut SP_DEVINFO_DATA),
            Some(&params.ClassInstallHeader as *const SP_CLASSINSTALL_HEADER),
            std::mem::size_of::<SP_REMOVEDEVICE_PARAMS>() as u32,
        )
    };
    let removed = if params_ok.is_ok() {
        unsafe { SetupDiCallClassInstaller(DIF_REMOVE, set, Some(&info)) }.is_ok()
    } else {
        false
    };
    let _ = unsafe { SetupDiDestroyDeviceInfoList(set) };
    if removed {
        InstallOutcome::ok(trf!("vu.dev_removed", &[("id", instance_id)]))
    } else {
        InstallOutcome::fail(trf!("vu.dev_remove_fail", &[("id", instance_id)]), 1)
    }
}

#[cfg(not(windows))]
pub fn remove_device(instance_id: &str) -> InstallOutcome {
    let _ = instance_id;
    InstallOutcome::ok(tr!("vu.remove_non_win"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn uninstall_success_must_report_ok() {
        let out = classify_uninstall_result(true, 0, "zakovdd");
        assert!(out.ok, "卸载成功必须报 ok ✓：{out:?}");
        assert!(
            out.detail.contains("zakovdd"),
            "成功消息必须带发布名 ✓：{out:?}"
        );
        assert_eq!(out.win32_error, 0, "成功不得带错误码 ✓");
    }

    /// 回归点（2026-12-16 缺陷）：SetupUninstallOEMInfW 返回 code=2
    ///（ERROR_FILE_NOT_FOUND）= 包已不在 = 已卸载 → 幂等成功，不得报
    ///「卸载驱动包失败（文件不存在）」（本机 4 个副本，重复卸载必现）。
    #[cfg(windows)]
    #[test]
    fn uninstall_code_2_must_be_idempotent_ok() {
        let out = classify_uninstall_result(false, 2, "zakovirtualmouse");
        assert!(out.ok, "code=2（包已不在）必须按幂等成功 ✓：{out:?}");
        assert!(
            out.detail.contains("无需卸载"),
            "幂等消息必须点明「无需卸载」✓：{out:?}"
        );
        assert!(
            !out.detail.contains("失败"),
            "不得再出现失败文案 ✓：{out:?}"
        );
        assert_eq!(out.win32_error, 0, "幂等成功不得带错误码 ✓");
    }

    #[cfg(windows)]
    #[test]
    fn uninstall_other_errors_must_fail_with_code() {
        let out = classify_uninstall_result(false, 5, "zakovdd");
        assert!(!out.ok, "2 以外的错误码不得吞成成功 ✓：{out:?}");
        assert_eq!(out.win32_error, 5, "错误码必须原样保留 ✓");
        assert!(out.detail.contains("管理员"), "5 必须带提权提示 ✓：{out:?}");
    }
}
