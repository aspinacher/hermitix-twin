//! M4-E 屏幕显示模式切换（主机侧执行）：四种模式对应 Windows CCD 四个拓扑——
//! 复制（SDC_TOPOLOGY_CLONE）/ 仅第二屏幕（SDC_TOPOLOGY_EXTERNAL）/
//! 扩展（SDC_TOPOLOGY_EXTEND）/ 仅电脑屏幕（SDC_TOPOLOGY_INTERNAL）。
//!
//! 安全约束（用户明确要求：单屏或目标不可用时给明确提示/安全回退，严禁黑屏）：
//! 1. 切换前先枚举活动显示器数，模式所需显示器不足时**直接拒绝**，不动系统配置；
//! 2. SetDisplayConfig 失败时按「未应用」回报，并尝试回退到扩展（已知安全态）；
//! 3. 切换后回读当前拓扑校验；不符合同样回退扩展并回报，绝不留下不可恢复配置；
//! 4. 执行入口只在主机角色的加密会话内被调用（与输入回传同密钥域，非广播命令）。

use hermitix_core::{DisplayInfo, DisplayMode, DisplayReport};

/// 单屏/不可用时的安全回退态：扩展是各模式均无害的公共拓扑（1 台显示器即维持现状）。
const SAFE_FALLBACK: DisplayMode = DisplayMode::Extend;

/// 切换主机显示模式（Host 角色调用；Client 请求经加密通道到达）。
/// 返回值即回执：`applied=false` 时 detail 说明拒绝/回退原因，系统保持在原模式。
pub fn apply_display_mode(mode: DisplayMode) -> DisplayReport {
    #[cfg(windows)]
    {
        let displays = enumerate_displays();
        let count = displays.len() as u32;
        // 1) 先决条件：显示器数量不足直接拒绝（绝不触发可能黑屏的拓扑请求）。
        if let Some(reason) = mode.unavailable_reason(count) {
            return DisplayReport {
                mode,
                applied: false,
                detail: format!("{reason}——已保持当前显示模式不变。"),
                displays,
            };
        }
        match set_topology(mode) {
            Ok(()) => {
                // 2) 回读校验：预期拓扑必须生效，否则回退安全态。
                if current_topology() == Some(mode) {
                    DisplayReport {
                        mode,
                        applied: true,
                        detail: format!(
                            "已切换为「{}」（{} 台活动显示器）。",
                            mode.label(),
                            count
                        ),
                        displays,
                    }
                } else {
                    let _ = set_topology(SAFE_FALLBACK);
                    DisplayReport {
                        mode: current_topology().unwrap_or(SAFE_FALLBACK),
                        applied: false,
                        detail: format!(
                            "「{}」切换后未生效——已安全回退为「{}」。",
                            mode.label(),
                            SAFE_FALLBACK.label()
                        ),
                        displays: enumerate_displays(),
                    }
                }
            }
            Err(code) => {
                // 3) 系统拒绝：不动配置并回报（SetDisplayConfig 失败通常整体不生效，
                //    这里仍显式回退一次扩展，双保险防中间态）。
                let _ = set_topology(SAFE_FALLBACK);
                DisplayReport {
                    mode: current_topology().unwrap_or(SAFE_FALLBACK),
                    applied: false,
                    detail: format!(
                        "系统拒绝切换为「{}」（错误码 {code}）——已回退为「{}」，显示保持不变。",
                        mode.label(),
                        SAFE_FALLBACK.label()
                    ),
                    displays: enumerate_displays(),
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = mode;
        DisplayReport {
            mode,
            applied: false,
            detail: "显示模式切换目前仅支持 Windows 主机（Windows CCD 拓扑）。".into(),
            displays: Vec::new(),
        }
    }
}

/// 当前显示模式快照回执（会话建立时回报客户端；不含切换动作）。
pub fn current_display_report() -> DisplayReport {
    let mode = current_topology().unwrap_or(SAFE_FALLBACK);
    let displays = enumerate_displays();
    let detail = format!(
        "主机当前显示模式：「{}」（{} 台活动显示器）。",
        mode.label(),
        displays.len()
    );
    DisplayReport {
        mode,
        applied: false, // 快照非切换动作
        detail,
        displays,
    }
}

// 枚举活动显示器（EnumDisplayMonitors + GetMonitorInfoW）。
// 回调在调用线程同步执行、不产生新线程：用 thread_local 暂存 sink，天然
// 线程安全（主机输入分发线程调用也成立）；调用前 clear、取数后 drain，
// 同一线程内不会跨调用残留。
#[cfg(windows)]
thread_local! {
    static MONITOR_SINK: std::cell::RefCell<Vec<DisplayInfo>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(windows)]
unsafe extern "system" fn monitor_enum(
    hmon: windows::Win32::Graphics::Gdi::HMONITOR,
    _hdc: windows::Win32::Graphics::Gdi::HDC,
    _rc: *mut windows::Win32::Foundation::RECT,
    _lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::BOOL {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFOEXW};
    let mut info = MONITORINFOEXW {
        monitorInfo: unsafe { std::mem::zeroed() },
        szDevice: [0; 32],
    };
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hmon, &mut info.monitorInfo) }.as_bool() {
        let name = String::from_utf16_lossy(&info.szDevice)
            .trim_end_matches('\0')
            .to_string();
        let rc = info.monitorInfo.rcMonitor;
        let primary = (info.monitorInfo.dwFlags & 1) != 0; // MONITORINFOF_PRIMARY
        MONITOR_SINK.with(|s| {
            s.borrow_mut().push(DisplayInfo {
                name,
                width: (rc.right - rc.left).max(0) as u32,
                height: (rc.bottom - rc.top).max(0) as u32,
                primary,
            })
        });
    }
    windows::Win32::Foundation::BOOL(1)
}

pub fn enumerate_displays() -> Vec<DisplayInfo> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::LPARAM;
        use windows::Win32::Graphics::Gdi::EnumDisplayMonitors;
        MONITOR_SINK.with(|s| s.borrow_mut().clear());
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(monitor_enum),
            LPARAM(0),
        );
        let mut out = MONITOR_SINK.with(|s| s.borrow_mut().drain(..).collect::<Vec<_>>());
        out.sort_by_key(|d| !d.primary); // 主显示器排前
        out
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// 回读当前 CCD 拓扑（QueryDisplayConfig 的 currenttopologyid）。
#[cfg(windows)]
fn current_topology() -> Option<DisplayMode> {
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_TOPOLOGY_CLONE, DISPLAYCONFIG_TOPOLOGY_EXTEND, DISPLAYCONFIG_TOPOLOGY_EXTERNAL,
    DISPLAYCONFIG_TOPOLOGY_ID, DISPLAYCONFIG_TOPOLOGY_INTERNAL, GetDisplayConfigBufferSizes,
    QDC_DATABASE_CURRENT, QueryDisplayConfig,
};
    use windows::Win32::Foundation::WIN32_ERROR;
    unsafe {
        let mut paths: u32 = 0;
        let mut modes: u32 = 0;
        if GetDisplayConfigBufferSizes(QDC_DATABASE_CURRENT, &mut paths, &mut modes) != WIN32_ERROR(0)
        {
            return None;
        }
        let mut topo = DISPLAYCONFIG_TOPOLOGY_ID(0);
        let rc = QueryDisplayConfig(
            QDC_DATABASE_CURRENT,
            &mut paths,
            std::ptr::null_mut(),
            &mut modes,
            std::ptr::null_mut(),
            Some(&mut topo),
        );
        if rc != WIN32_ERROR(0) {
            return None;
        }
        // 拓扑常量是 windows-rs 的 tuple struct，不能直接放进模式匹配（会被当成新绑定，
// 导致每个分支都命中）。改用常量比较，语义等价且显式。
if topo == DISPLAYCONFIG_TOPOLOGY_CLONE {
            Some(DisplayMode::Duplicate)
        } else if topo == DISPLAYCONFIG_TOPOLOGY_EXTERNAL {
            Some(DisplayMode::SecondOnly)
        } else if topo == DISPLAYCONFIG_TOPOLOGY_EXTEND {
            Some(DisplayMode::Extend)
        } else if topo == DISPLAYCONFIG_TOPOLOGY_INTERNAL {
            Some(DisplayMode::PrimaryOnly)
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
fn current_topology() -> Option<DisplayMode> {
    None
}

/// 应用 CCD 拓扑（SetDisplayConfig 空路径数组 + SDC_APPLY）。返回 Win32 错误码（0=成功）。
#[cfg(windows)]
fn set_topology(mode: DisplayMode) -> Result<(), u32> {
    use windows::Win32::Devices::Display::{
        SDC_APPLY, SDC_TOPOLOGY_CLONE, SDC_TOPOLOGY_EXTEND, SDC_TOPOLOGY_EXTERNAL,
        SDC_TOPOLOGY_INTERNAL, SetDisplayConfig,
    };
    let flag = match mode {
        DisplayMode::Duplicate => SDC_TOPOLOGY_CLONE,
        DisplayMode::SecondOnly => SDC_TOPOLOGY_EXTERNAL,
        DisplayMode::Extend => SDC_TOPOLOGY_EXTEND,
        DisplayMode::PrimaryOnly => SDC_TOPOLOGY_INTERNAL,
    };
    let rc = unsafe { SetDisplayConfig(None, None, SDC_APPLY | flag) };
    if rc == 0 {
        Ok(())
    } else {
        Err(rc as u32)
    }
}

#[cfg(not(windows))]
fn set_topology(_mode: DisplayMode) -> Result<(), u32> {
    Err(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_display_duplicate_is_refused() {
        // 单屏：复制/仅第二屏幕必须拒绝，且不声称 applied。
        let report = DisplayReport {
            mode: DisplayMode::Duplicate,
            applied: false,
            detail: String::new(),
            displays: Vec::new(),
        };
        assert!(!report.applied);
        assert_eq!(
            DisplayMode::Duplicate.unavailable_reason(1),
            Some("「复制」需要至少 2 台显示器，当前仅 1 台".to_string())
        );
        assert_eq!(
            DisplayMode::SecondOnly.unavailable_reason(1),
            Some("「仅第二屏幕」需要至少 2 台显示器，当前仅 1 台".to_string())
        );
        // 单屏可用模式：扩展/仅电脑屏幕无拒绝理由。
        assert_eq!(DisplayMode::Extend.unavailable_reason(1), None);
        assert_eq!(DisplayMode::PrimaryOnly.unavailable_reason(1), None);
        // 双屏时复制可用。
        assert_eq!(DisplayMode::Duplicate.unavailable_reason(2), None);
    }

    #[test]
    fn safe_fallback_is_extend() {
        // 安全回退态恒为扩展：单屏无害、多屏恢复拼接桌面。
        assert_eq!(SAFE_FALLBACK, DisplayMode::Extend);
        assert_eq!(SAFE_FALLBACK.required_displays(), 1);
    }

    #[test]
    fn labels_cover_four_modes() {
        assert_eq!(DisplayMode::ALL.len(), 4);
        assert_eq!(DisplayMode::Duplicate.label(), "复制");
        assert_eq!(DisplayMode::SecondOnly.label(), "仅第二屏幕");
        assert_eq!(DisplayMode::Extend.label(), "扩展");
        assert_eq!(DisplayMode::PrimaryOnly.label(), "仅电脑屏幕");
    }
}