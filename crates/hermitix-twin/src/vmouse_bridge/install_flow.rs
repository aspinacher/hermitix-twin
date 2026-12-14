//! vmouse 安装链（按规则 22 从 `vmouse_bridge.rs` 拆出：单文件 ≤800 行）。
//!
//! 含 `install()`（注册驱动包 → 移除旧 devnode → 创建设备 → 修设备栈 →
//! 落 UMDF DLL → 枚举真实实例 ID 重载）与它直接依赖的辅助件。
//! 公开路径经 `vmouse_bridge` 的 re-export 不变。

use super::*;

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
        // v0.16.25 顺序修正 ✗（2026-12-14 真机实证 ✓）：
        //
        // 旧顺序：remove → install → fix_stack（无节点可修 → **跳过**）→
        // dll → restart（枚举不到 → **跳过**）→ 设备以 INF 原样栈启动 →
        // **CM_PROB_FAILED_START (0x0a)** ✓（setupapi.dev.log 实证 ✓ Add Service:
        // WUDFRd ✓ 栈没改成 mshidumdf ✗）。
        //
        // 新顺序（每步为下一步铺路 ✓）：
        //   ① 先落 UMDF DLL ✓（UMDF 宿主启动时 DLL 必须在位 ✓）
        //   ② remove 旧 devnode ✓（枚举真实实例 ✓ 保证 remove+install 重建完整 PDO ✓）
        //   ③ install（create devnode + 绑驱动 ✓）
        //   ④ **重试式**修设备栈 ✓（刚建键有竞态 ✓ 重试到为止 ✓）
        //   ⑤ **重试式**restart ✓（同上 ✓）
        let dll_note = install_umdf_dll(&inf);

        // ② 清干净旧节点 ✓（v0.16.26 补 ✗）：父 devnode + **所有 HID 子设备**一起清 ✓。
        //    旧实现只 remove 父 ✗ → 子设备变 Unknown 孤儿留在系统里 ✗ 每次重装多几个 ✗
        //    （2026-12-14 真机：一轮安装后 &0/&1/&2 三个孤儿 ✗）✓ 先子后父 ✓ 幂等 ✓。
        let clean_note = remove_all_vmouse_devices();

        // ③ 安装（register 已在上面做过 ✓ 这里 create devnode + 绑驱动 ✓）。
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

        // ③b UMDF 服务键框架版本压到系统档位 ✓（v0.16.26 ✗）：**必须在 install 之后** ✓
        //    —— install_device_with 会用 INF 重写服务键（实测：先跑会被覆盖回 2.15 ✗）✓。
        //    INF 声明 2.15.0 而本机只有 UMDF 2.0 主机框架（WUDFx02000.dll ✓）→
        //    宿主拒载 DLL → 子 PDO 不建 → HID 接口不激活 ✗（2026-12-14 证据链 ✓）。
        let umdf_ver_note = fix_umdf_service_version();
        //    mshidumdf + LowerFilters=WUDFRd 是本机唯一验证过的工作栈 ✓
        //    （2026-12-13 真机：ROOT\DISPLAY / ROOT\ZAKOVDD 全是这个形态 ✓）。
        let mut stack_note = fix_device_stack();
        if stack_note.contains("跳过") {
            for _ in 0..3 {
                std::thread::sleep(std::time::Duration::from_millis(800));
                stack_note = fix_device_stack();
                if !stack_note.contains("跳过") {
                    break;
                }
            }
        }

        // ⑤ 重载设备（带竞态重试 ✓）：让新栈生效 ✓。
        let mut restart_note = "重载设备跳过（找不到 vmouse devnode）".to_string();
        for _ in 0..3 {
            let Some(real_id) = enumerate_devnode_instance() else {
                std::thread::sleep(std::time::Duration::from_millis(800));
                continue;
            };
            match crate::vdd_control::restart_device(&real_id) {
                o if o.ok => {
                    restart_note = format!("已重载设备 {}（新配置生效）", real_id);
                    break;
                }
                o => {
                    restart_note = format!("重载设备 {} 失败（{}）", real_id, o.detail);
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
        ("驱动安装仅 Windows 可用".into(), false)
    }
}
