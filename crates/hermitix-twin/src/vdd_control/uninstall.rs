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
        InstallOutcome::ok(format!(
            "已卸载全部 {} 个副本：{}",
            done.len(),
            done.join("、")
        ))
    } else if done.is_empty() {
        InstallOutcome::fail(trf!("vu.all_fail", &[("f", &failed.join("；"))]), 1)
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
        if r.as_bool() {
            InstallOutcome::ok(format!("已从驱动存储卸载：{name}"))
        } else {
            let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
            InstallOutcome::fail(
                trf!(
                    "vu.uninstall_fail",
                    &[("h", InstallOutcome::hint_for(code))]
                ),
                code,
            )
        }
    }
    #[cfg(not(windows))]
    {
        let _ = inf_name;
        InstallOutcome::fail(tr!("vu.non_win"), 0)
    }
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
        return InstallOutcome::fail("创建 DeviceInfoList 失败".into(), 1);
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
        return InstallOutcome::ok(format!("设备不在（无需移除）：{instance_id}"));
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
        InstallOutcome::ok(format!("已移除旧设备节点：{instance_id}"))
    } else {
        InstallOutcome::fail(format!("移除设备节点失败：{instance_id}"), 1)
    }
}

#[cfg(not(windows))]
pub fn remove_device(instance_id: &str) -> InstallOutcome {
    let _ = instance_id;
    InstallOutcome::ok("非 Windows 平台：无设备可移除".into())
}
