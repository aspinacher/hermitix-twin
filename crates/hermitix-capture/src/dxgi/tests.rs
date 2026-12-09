//! hermitix-capture/src/dxgi.rs 的测试（按规则 22 拆出）。

#[cfg(test)]
use super::*;

fn adapter(index: u32, has_output: bool, primary: bool) -> GpuAdapterInfo {
    adapter_with_name(index, &format!("GPU-{index}"), has_output, primary)
}

fn adapter_with_name(index: u32, name: &str, has_output: bool, primary: bool) -> GpuAdapterInfo {
    GpuAdapterInfo {
        index,
        name: name.to_string(),
        dedicated_video_memory: 4 << 30,
        has_desktop_output: has_output,
        owns_primary_output: primary,
        is_virtual_suspect: looks_like_virtual_display_driver(name),
    }
}

#[test]
fn requested_adapter_with_desktop_output_stays_first() {
    let list = vec![adapter(0, true, true), adapter(1, true, false)];
    let plan = gpu_adapter_plan(&list, 1);
    assert_eq!(plan.candidates[0], 1);
    assert_eq!(plan.switched_from, None);
    assert_eq!(plan.switch_reason, None);
    // 候选集覆盖其余适配器：首选项硬失败时按序改试。
    assert!(plan.candidates.contains(&0));
}

#[test]
fn requested_adapter_without_output_switches_to_primary() {
    let list = vec![adapter(0, true, true), adapter(1, false, false)];
    let plan = gpu_adapter_plan(&list, 1);
    assert_eq!(plan.candidates[0], 0);
    assert_eq!(plan.switched_from, Some(1));
    let reason = plan.switch_reason.unwrap_or_default();
    assert!(reason.contains("没有已附加桌面的输出"), "{reason}");
}

#[test]
fn missing_requested_index_switches_to_primary() {
    let list = vec![adapter(0, true, true), adapter(2, true, false)];
    let plan = gpu_adapter_plan(&list, 7);
    assert_eq!(plan.candidates[0], 0);
    assert_eq!(plan.switched_from, Some(7));
    assert!(plan
        .switch_reason
        .unwrap_or_default()
        .contains("不在当前枚举列表中"));
}

#[test]
fn no_primary_marker_picks_first_with_output() {
    let list = vec![adapter(0, false, false), adapter(1, true, false)];
    let plan = gpu_adapter_plan(&list, 0);
    assert_eq!(plan.candidates[0], 1);
    assert_eq!(plan.switched_from, Some(0));
}

#[test]
fn machine_without_any_desktop_output_keeps_requested() {
    // 全部无桌面输出（远程会话怪相）：保持用户所选让上层照常失败回退，
    // 不谎报修复。
    let list = vec![adapter(0, false, false), adapter(1, false, false)];
    let plan = gpu_adapter_plan(&list, 1);
    assert_eq!(plan.candidates[0], 1);
    assert_eq!(plan.switched_from, None);
}

#[test]
fn empty_adapter_list_falls_back_to_zero() {
    let plan = gpu_adapter_plan(&[], 3);
    assert_eq!(plan.candidates, vec![0]);
    assert_eq!(plan.switched_from, None);
}

#[test]
fn virtual_suspect_with_output_switches_to_real_adapter() {
    // 现场回归（v0.3.2 遗留漏洞）：向日葵 IDD 虚拟显示驱动也有桌面输出，
    // 输出级探测拦不住；被选中时仍会纯色。名称命中即让位给真实显卡。
    let list = vec![
        adapter_with_name(0, "IDD Multi-Monitor Driver Device 1", true, false),
        adapter(1, true, true),
    ];
    let plan = gpu_adapter_plan(&list, 0);
    assert_eq!(plan.candidates[0], 1);
    assert_eq!(plan.switched_from, Some(0));
    let reason = plan.switch_reason.unwrap_or_default();
    assert!(reason.contains("疑似虚拟显示驱动"), "{reason}");
    assert!(reason.contains("IDD Multi-Monitor Driver"), "{reason}");
}

#[test]
fn trusted_secondary_real_gpu_stays_first() {
    // 双真实显卡（笔记本集显 + 独显）：用户选独显（非主屏但有输出）应保留。
    let list = vec![adapter(0, true, true), adapter(1, true, false)];
    let plan = gpu_adapter_plan(&list, 1);
    assert_eq!(plan.candidates[0], 1);
    assert_eq!(plan.switched_from, None);
}

#[test]
fn only_virtual_suspect_kept_without_claiming_fix() {
    // 只有 IDD 虚拟适配器有输出：没有更优候选，保持用户所选让上层照常失败
    // 回退 CPU（不谎报修复），也不报"已自动切换"。
    let list = vec![adapter_with_name(
        0,
        "IDD Multi-Monitor Driver Device 1",
        true,
        false,
    )];
    let plan = gpu_adapter_plan(&list, 0);
    assert_eq!(plan.candidates[0], 0);
    assert_eq!(plan.switched_from, None);
    assert_eq!(plan.switch_reason, None);
}

#[test]
fn virtual_driver_name_heuristics() {
    assert!(looks_like_virtual_display_driver(
        "IDD Multi-Monitor Driver Device 1"
    ));
    assert!(looks_like_virtual_display_driver("iddbox driver device 1"));
    assert!(looks_like_virtual_display_driver(
        "Parsec Virtual Display Driver"
    ));
    assert!(looks_like_virtual_display_driver("ToDesk TDDisplay Driver"));
    assert!(looks_like_virtual_display_driver(
        "Spacedesk Virtual Display Adapter"
    ));
    assert!(looks_like_virtual_display_driver("Oray IDD Driver"));
    assert!(!looks_like_virtual_display_driver(
        "NVIDIA GeForce RTX 4060"
    ));
    assert!(!looks_like_virtual_display_driver("AMD Radeon Graphics"));
    assert!(!looks_like_virtual_display_driver("Intel UHD Graphics"));
}

#[test]
fn hdr_color_space_detection_matches_only_hdr10_desktop() {
    // HDR10 桌面：RGB_FULL_G2084_NONE_P2020（枚举值 12，PQ + BT.2020）。
    assert!(is_hdr10_color_space(12));
    // SDR 桌面：RGB_FULL_G22_NONE_P709（枚举值 0）。
    assert!(!is_hdr10_color_space(0));
    // 其它色域（如 22 = RGB_FULL_G22_NONE_P2020，非 PQ）与非法值不误报。
    assert!(!is_hdr10_color_space(22));
    assert!(!is_hdr10_color_space(-1));
    assert!(!is_hdr10_color_space(999));
}
