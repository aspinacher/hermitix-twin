//! vmouse 安装链（按规则 22 从 `vmouse_bridge.rs` 拆出：单文件 ≤800 行）。
//!
//! 含 `install()`（注册驱动包 → 移除旧 devnode → 创建设备 → 修设备栈 →
//! 落 UMDF DLL → 枚举真实实例 ID 重载）与它直接依赖的辅助件。
//! 公开路径经 `vmouse_bridge` 的 re-export 不变。

use super::*;
use crate::tr;

use super::install_fix::remove_all_vmouse_devices;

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
            // 缺陷轮 3 ⑥：该串经 install() 返回值 → 结果文件 → 父进程横幅，用户可见。
            return (tr!("vm.no_bundled_inf"), false);
        };
        // 旧逻辑会卸掉当前设备正在使用的 published name，导致设备失联
        // 本身幂等；换包请用显式重装。
        let r1 = crate::vdd_control::register_driver_package(&inf.display().to_string());
        if !r1.ok {
            return (r1.detail, false);
        }
        // INF，vmouse 的 UpdateDriver 收到 (ZakoVDD.inf, Root\\ZakoVirtualMouse)，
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
        //
        // 旧顺序：remove → install → fix_stack（无节点可修 → **跳过**）→
        // dll → restart（枚举不到 → **跳过**）→ 设备以 INF 原样栈启动 →
        //
        let dll_note = install_umdf_dll(&inf);

        let clean_note = remove_all_vmouse_devices();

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

        let umdf_ver_note = fix_umdf_service_version();
        // 重试判定走结构化 skipped 位，不再对 note 做「跳过」子串匹配：
        // note 键化后 en 文案不含该子串，子串匹配会让 en 环境漏重试。
        let mut stack = fix_device_stack();
        if stack.1 {
            for _ in 0..3 {
                std::thread::sleep(std::time::Duration::from_millis(800));
                stack = fix_device_stack();
                if !stack.1 {
                    break;
                }
            }
        }
        let stack_note = stack.0;

        let mut restart_note = tr!("vm.restart_skipped");
        for _ in 0..3 {
            let Some(real_id) = enumerate_devnode_instance() else {
                std::thread::sleep(std::time::Duration::from_millis(800));
                continue;
            };
            match crate::vdd_control::restart_device(&real_id) {
                o if o.ok => {
                    restart_note = trf!("vm.restarted", &[("id", &real_id)]);
                    break;
                }
                o => {
                    restart_note = trf!("vm.restart_fail", &[("id", &real_id), ("d", &o.detail)]);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(800));
        }

        (
            format!(
                "{}；{}；{}；{}；{}；{}；{}",
                r1.detail, r2.detail, dll_note, umdf_ver_note, clean_note, stack_note, restart_note
            ),
            true,
        )
    }
    #[cfg(not(windows))]
    {
        (tr!("vm.install_non_win"), false)
    }
}
