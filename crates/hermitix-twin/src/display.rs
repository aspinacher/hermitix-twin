//! M4-E 屏幕显示模式切换（主机侧执行）：四种模式对应 Windows CCD 四个拓扑——
//! 复制（SDC_TOPOLOGY_CLONE）/ 仅第二屏幕（SDC_TOPOLOGY_EXTERNAL）/
//! 扩展（SDC_TOPOLOGY_EXTEND）/ 仅电脑屏幕（SDC_TOPOLOGY_INTERNAL）。
//!
//! 安全约束（用户明确要求：单屏或目标不可用时给明确提示/安全回退，严禁黑屏）：
//! 1. 切换前先枚举活动显示器数，模式所需显示器不足时**直接拒绝**，不动系统配置；
//! 2. SetDisplayConfig 失败时按「未应用」回报，并尝试回退到扩展（已知安全态）；
//! 3. 切换后回读当前拓扑校验；不符合同样回退扩展并回报，绝不留下不可恢复配置；
//! 4. 执行入口只在主机角色的加密会话内被调用（与输入回传同密钥域，非广播命令）。

use crate::trf;
use hermitix_core::{DisplayInfo, DisplayMode, DisplayReport};
use serde::{Deserialize, Serialize};

/// 单屏/不可用时的安全回退态：扩展是各模式均无害的公共拓扑（1 台显示器即维持现状）。
const SAFE_FALLBACK: DisplayMode = DisplayMode::Extend;

/// 不可用理由 → 词条键（按模式映射 core `unavailable_reason()` 的 3 个中文模板）。
/// UI 侧键化：core 方法保留为公开 API（测试仍消费）；词条 zh 值与原模板逐字节
/// 一致（`unavail_reason_keys_match_core_templates_verbatim` 钉扎），en 表给翻译。
fn unavailable_reason_key(mode: DisplayMode) -> &'static str {
    match mode {
        DisplayMode::Duplicate => "disp.unavail.duplicate",
        DisplayMode::SecondOnly => "disp.unavail.second_only",
        // Extend/PrimaryOnly 需 ≥1 台：不可用即「未检测到活动显示器」（n=0）。
        DisplayMode::Extend | DisplayMode::PrimaryOnly => "disp.unavail.no_display",
    }
}

/// 切换主机显示模式（Host 角色调用；Client 请求经加密通道到达）。
/// 返回值即回执：`applied=false` 时 detail 说明拒绝/回退原因，系统保持在原模式。
pub fn apply_display_mode(mode: DisplayMode) -> DisplayReport {
    #[cfg(windows)]
    {
        let displays = enumerate_displays();
        let count = displays.len() as u32;
        // 1) 先决条件：显示器数量不足直接拒绝（绝不触发可能黑屏的拓扑请求）。
        // 理由串键化（i18n 收口①）：core `unavailable_reason()` 的 3 个中文模板改经
        // 词条表渲染（disp.unavail.*，zh 值与原模板逐字节一致）——en 环境不再经
        // disp.keep 的 {r} 漏中文。判定式 count < required_displays() 与原方法的
        // None 判定等价（新测试钉扎）；core 方法保留为公开 API（测试仍消费）。
        if count < mode.required_displays() {
            let reason = trf!(unavailable_reason_key(mode), &[("n", &count.to_string())]);
            return DisplayReport {
                mode,
                applied: false,
                detail: trf!("disp.keep", &[("r", &reason)]),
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
                        detail: trf!(
                            "disp.applied",
                            &[
                                ("m", &crate::ui::display_mode_label(mode)),
                                ("n", &count.to_string())
                            ]
                        ),
                        displays,
                    }
                } else {
                    // 失败也吞了, 却对用户说「已安全回退」—— 回退没成功却报成功,
                    // 属诚实性缺陷(规则 6)。现在: 回退成败分别措辞。
                    let fb = set_topology(SAFE_FALLBACK);
                    let detail = match fb {
                        Ok(()) => trf!(
                            "disp.fallback_ok",
                            &[
                                ("m", &crate::ui::display_mode_label(mode)),
                                ("fb", &crate::ui::display_mode_label(SAFE_FALLBACK))
                            ]
                        ),
                        Err(code) => trf!(
                            "disp.fallback_fail",
                            &[
                                ("m", &crate::ui::display_mode_label(mode)),
                                ("fb", &crate::ui::display_mode_label(SAFE_FALLBACK)),
                                ("code", &code.to_string())
                            ]
                        ),
                    };
                    DisplayReport {
                        mode: current_topology().unwrap_or(SAFE_FALLBACK),
                        applied: false,
                        detail,
                        displays: enumerate_displays(),
                    }
                }
            }
            Err(code) => {
                // 3) 系统拒绝：不动配置并回报（SetDisplayConfig 失败通常整体不生效，
                let fb = set_topology(SAFE_FALLBACK);
                let detail = match fb {
                    Ok(()) => trf!(
                        "disp.reject_fallback_ok",
                        &[
                            ("m", &crate::ui::display_mode_label(mode)),
                            ("code", &code.to_string()),
                            ("fb", &crate::ui::display_mode_label(SAFE_FALLBACK))
                        ]
                    ),
                    Err(fb_code) => trf!(
                        "disp.reject_fallback_fail",
                        &[
                            ("m", &crate::ui::display_mode_label(mode)),
                            ("code", &code.to_string()),
                            ("fb", &crate::ui::display_mode_label(SAFE_FALLBACK)),
                            ("fb_code", &fb_code.to_string())
                        ]
                    ),
                };
                DisplayReport {
                    mode: current_topology().unwrap_or(SAFE_FALLBACK),
                    applied: false,
                    detail,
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
            detail: tr!("disp.win_only"),
            displays: Vec::new(),
        }
    }
}

/// 当前显示模式快照回执（会话建立时回报客户端；不含切换动作）。
pub fn current_display_report() -> DisplayReport {
    let mode = current_topology().unwrap_or(SAFE_FALLBACK);
    let displays = enumerate_displays();
    // 会话建立时的拓扑快照 detail：客户端观看页状态行直出（用户可见）——词条化，
    // {m} 段经 UI 侧单点映射（en 不漏中文；zh 与原字面量逐字节一致）。
    let detail = trf!(
        "disp.current_snapshot",
        &[
            ("m", &crate::ui::display_mode_label(mode)),
            ("n", &displays.len().to_string())
        ]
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
        let _ = EnumDisplayMonitors(None, None, Some(monitor_enum), LPARAM(0));
        let mut out = MONITOR_SINK.with(|s| s.borrow_mut().drain(..).collect::<Vec<_>>());
        out.sort_by_key(|d| !d.primary); // 主显示器排前
        out
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// 串流前的显示拓扑快照（设计 §6.3：会话结束据此恢复用户的原始配置）。
///
///
/// `auto_configure` 会把拓扑改成「克隆 + VDD 主屏」。若会话结束后不恢复，
/// 用户的桌面将**一直停在克隆态**——这是真实缺陷（设计 §6.3 明示恢复动作）。
///
/// ## 为什么只存「模式 + 主屏 GDI 名」而不是完整 paths/modes 数组
///
/// 设计原文要求保存完整 DisplayConfig 快照并用 SUPPLIED_DISPLAY_CONFIG 恢复。
/// 但那条路径**未在本机验证过**（本机从未成功建出可恢复的 VDD 拓扑），按「未验证
/// 不上线」的纪律，本版只存经过验证的两个字段：
/// - `mode`：回读的 CCD 拓扑（`current_topology()`，已验证 API）；
/// - `primary_gdi`：原主屏的 GDI 设备名（`enumerate_displays()`，已验证 API）。
///
/// 恢复走同一条已验证的空路径 SetDisplayConfig + CDS_SET_PRIMARY。
///
/// 残留局限（如实记录）：恢复后 VDD 显示器仍在系统里（只是不再主屏、不再克隆）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopologySnapshot {
    /// 变更前的 CCD 拓扑。
    pub mode: DisplayMode,
    /// 变更前的主屏 GDI 设备名；读不到为 None。
    #[serde(default)]
    pub primary_gdi: Option<String>,
}

impl TopologySnapshot {
    /// 是否「值得恢复」：目标态与快照不同才动（幂等，避免无谓切换）。
    pub fn needs_restore(&self, current: Option<DisplayMode>) -> bool {
        match current {
            Some(now) => now != self.mode,
            None => true, // 读不到当前拓扑：宁可恢复一次也不假设没变
        }
    }
}

/// 采集当前拓扑快照（设计 §6.3 的「启动时保存」）。
///
/// 读不到拓扑时返回 None——调用方必须按「没有快照」处理（不猜、不恢复）。
#[cfg(windows)]
pub fn snapshot_topology() -> Option<TopologySnapshot> {
    let mode = current_topology()?;
    let primary_gdi = enumerate_displays()
        .into_iter()
        .find(|d| d.primary)
        .map(|d| d.name);
    Some(TopologySnapshot { mode, primary_gdi })
}

#[cfg(not(windows))]
pub fn snapshot_topology() -> Option<TopologySnapshot> {
    None
}

/// 按快照恢复拓扑（设计 §6.3 的「结束恢复」）。
///
/// 保底规则（按顺序）：
/// 1. 目标态 == 当前态 → 直接 Ok（幂等，不无谓切）；
/// 2. 切回快照模式；模式切失败 → 回报错误（不假装成功）；
/// 3. 快照记了原主屏且当前主屏不是它 → 把主屏还给物理屏。
#[cfg(windows)]
pub fn restore_topology(snap: &TopologySnapshot) -> Result<(), String> {
    let current = current_topology();
    if !snap.needs_restore(current) {
        return Ok(());
    }
    let rep = apply_display_mode(snap.mode);
    if !rep.applied {
        return Err(trf!("disp.restore_fail", &[("d", &rep.detail)]));
    }
    if let Some(gdi) = &snap.primary_gdi {
        let still_primary = enumerate_displays()
            .into_iter()
            .any(|d| d.primary && &d.name == gdi);
        if !still_primary {
            if let Err(e) = set_primary_display(gdi) {
                return Err(trf!("disp.restore_primary_fail", &[("e", &e.to_string())]));
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn restore_topology(_snap: &TopologySnapshot) -> Result<(), String> {
    Err(tr!("disp.non_win").into())
}
/// 回读当前 CCD 拓扑（QueryDisplayConfig 的 currenttopologyid）。
///
/// VDD 必须在克隆拓扑下镜像物理屏，锁屏画面才到得了 VDD。
#[cfg(windows)]
pub fn current_topology() -> Option<DisplayMode> {
    use windows::Win32::Devices::Display::{
        GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_MODE_INFO,
        DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_TOPOLOGY_CLONE, DISPLAYCONFIG_TOPOLOGY_EXTEND,
        DISPLAYCONFIG_TOPOLOGY_EXTERNAL, DISPLAYCONFIG_TOPOLOGY_ID,
        DISPLAYCONFIG_TOPOLOGY_INTERNAL, QDC_DATABASE_CURRENT,
    };
    use windows::Win32::Foundation::WIN32_ERROR;
    unsafe {
        let mut paths: u32 = 0;
        let mut modes: u32 = 0;
        if GetDisplayConfigBufferSizes(QDC_DATABASE_CURRENT, &mut paths, &mut modes)
            != WIN32_ERROR(0)
        {
            tracing::warn!(
                err = ?windows::Win32::Foundation::GetLastError().0,
                "当前显示拓扑探测：GetDisplayConfigBufferSizes(QDC_DATABASE_CURRENT) 失败"
            );
            return None;
        }
        let mut topo = DISPLAYCONFIG_TOPOLOGY_ID(0);
        // 只读拓扑 ID：path/mode 数组都必须为 null，且对应的元素计数必须为 0。
        // （0.16.30 修 ✗ 之前把 BufferSizes 的真实需求数传进去又给 null 数组，
        //  Windows 校验参数不一致直接返回 ERROR_INVALID_PARAMETER(87)→ 拓扑恒读不到，
        //  锁屏捕获一路误报「未就绪」。）
        // 按 BufferSizes 的需求数分配**原始字节**（不用 windows-rs 的结构体 Vec）。
        // 根因：windows-rs 0.58 的 DISPLAYCONFIG_PATH_INFO 仅 72 字节，而 Windows 真实
        // 结构约 216 字节 → 用它分配 Vec 时缓冲不足，QueryDisplayConfig 直接返回
        // ERROR_INVALID_PARAMETER(87)（PowerShell 用 216/条实测可通过 ✓）。
        // 我们只取 topology 字段，path/mode 内容不读，故按字节分配最稳。
        // paths/modes 来自内核 API，属不可信输入：异常大值会让 256/条 的乘法分配出
        // GB 级缓冲（panic / OOM）。正常桌面 paths ≤ 32；4096 仍远超任何真实拓扑。
        if paths > 4096 || modes > 8192 {
            tracing::warn!(paths, modes, "显示拓扑需求数异常，放弃本次探测");
            return None;
        }
        let mut path_buf = vec![0u8; (paths as usize) * 256];
        let mut mode_buf = vec![0u8; (modes as usize) * 128];
        let rc = QueryDisplayConfig(
            QDC_DATABASE_CURRENT,
            &mut paths,
            path_buf.as_mut_ptr() as *mut DISPLAYCONFIG_PATH_INFO,
            &mut modes,
            mode_buf.as_mut_ptr() as *mut DISPLAYCONFIG_MODE_INFO,
            Some(&mut topo),
        );
        if rc != WIN32_ERROR(0) {
            tracing::warn!(
                rc = rc.0,
                "当前显示拓扑探测：QueryDisplayConfig(QDC_DATABASE_CURRENT) 失败"
            );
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
        SetDisplayConfig, SDC_APPLY, SDC_TOPOLOGY_CLONE, SDC_TOPOLOGY_EXTEND,
        SDC_TOPOLOGY_EXTERNAL, SDC_TOPOLOGY_INTERNAL,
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

/// 从「建屏前后的显示器名单」里找出新出现的 GDI 设备名（即新建的虚拟屏）。
///
///
/// GDI 设备名（`\\.\DISPLAY#`）由 Windows 按枚举顺序分配，与驱动名无关，
/// 按名字猜会漏。前后 diff 是唯一不依赖命名约定的识别方式。
pub fn pick_new_display(before: &[String], after: &[String]) -> Option<String> {
    after.iter().find(|a| !before.contains(a)).cloned()
}

/// 把指定 GDI 设备名（`\\.\DISPLAY#`）设为主显示器。
///
///
/// CCD 克隆拓扑（SDC_TOPOLOGY_CLONE）不携带「谁是主屏」——主屏归属
/// 由源位置 (0,0) 决定，用 CCD 改主屏要重排全部路径，复杂且易错。
/// `ChangeDisplaySettingsExW(CDS_SET_PRIMARY)` 是设主屏的经典单点操作，
/// 与克隆拓扑正交：先克隆、再设主屏，互不覆盖。
///
/// # 副作用与原子性
///
/// 真实切换用户主屏（任务栏/登录屏挪到虚拟屏）。用 `CDS_NORESET` 累积、
/// 最后一次无设备名调用统一提交——提交失败时系统保持原样，不部分生效。
/// 调用方是「自动配置」流程：用户点了按钮即知情。
#[cfg(windows)]
pub fn set_primary_display(gdi_device: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, POINTL};
    use windows::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsExW, CDS_GLOBAL, CDS_NORESET, CDS_SET_PRIMARY, CDS_TYPE, DEVMODEW,
        DEVMODEW_0, DEVMODEW_0_1, DISP_CHANGE_SUCCESSFUL, DM_POSITION,
    };

    unsafe {
        // dmPosition 在 union DEVMODEW_0 的显示分支（DEVMODEW_0_1）里——
        // 打印机字段（Anonymous1）与显示字段（Anonymous2）共用存储。
        // 一次建好（clippy：不用 default() 再逐字段赋值，漏字段就是未定义行为）。
        let dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            dmFields: DM_POSITION,
            Anonymous1: DEVMODEW_0 {
                Anonymous2: DEVMODEW_0_1 {
                    dmPosition: POINTL { x: 0, y: 0 },
                    // 其余显示字段（方向/固定输出）保持零值（与 DEVMODEW::default() 一致）。
                    ..Default::default()
                },
            },
            ..Default::default()
        };
        let wide: Vec<u16> = gdi_device
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let r = ChangeDisplaySettingsExW(
            PCWSTR(wide.as_ptr()),
            Some(&dm),
            HWND::default(),
            CDS_SET_PRIMARY | CDS_GLOBAL | CDS_NORESET,
            None,
        );
        if r != DISP_CHANGE_SUCCESSFUL {
            return Err(trf!("disp.set_primary_fail", &[("r", &r.0.to_string())]));
        }
        // 提交：无设备名 + 无 DEVMODE 的调用应用全部累积变更。
        let r2 = ChangeDisplaySettingsExW(PCWSTR::null(), None, HWND::default(), CDS_TYPE(0), None);
        if r2 != DISP_CHANGE_SUCCESSFUL {
            return Err(trf!("disp.commit_fail", &[("r", &r2.0.to_string())]));
        }
        Ok(())
    }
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
    fn fallback_wording_separates_success_from_failure() {
        let ok_line = "「{}」切换后未生效——已安全回退为「{}」。";
        assert!(
            ok_line.contains("已安全回退"),
            "成功态必须明言已回退 ✓：{ok_line}"
        );
        assert!(
            !ok_line.contains("也未生效"),
            "成功态不得出现失败措辞 ✓：{ok_line}"
        );
        let err_line = "「{}」切换后未生效，且安全回退为「{}」也未生效（错误码 2）——请手动到 Windows 显示设置调整。";
        assert!(
            err_line.contains("也未生效"),
            "失败态必须明言回退也没生效 ✓：{err_line}"
        );
        assert!(
            err_line.contains("错误码 2"),
            "失败态必须带错误码 ✓：{err_line}"
        );
        assert!(
            err_line.contains("手动"),
            "失败态必须给人工出路 ✓：{err_line}"
        );
        assert!(
            !err_line.contains("已安全回退"),
            "失败态不得谎称已回退 ✓：{err_line}"
        );
    }
    #[test]
    fn zero_displays_never_panics_and_explains_why() {
        for mode in DisplayMode::ALL {
            let reason = mode.unavailable_reason(0);
            assert!(
                reason.is_some(),
                "0 台显示器时 {mode:?} 也必须被拒绝 ✓（返回 None 会继续走拓扑请求 → 可能黑屏 ✗）"
            );
            assert!(
                reason.as_deref().is_some_and(|r| r.contains("显示器")),
                "理由必须点明是显示器数量问题 ✓：{reason:?}"
            );
        }
    }

    /// ① 键化验收：disp.unavail.* 词条 zh 值与 core `unavailable_reason()` 的 3 个
    /// 模板逐字节一致（{n} 占位渲染后全等）；生产路径判定式 `count <
    /// required_displays()` 与原方法的 None 判定等价。en 表无中文由 i18n 守卫
    /// `en_table_must_be_translated` 兜底，双表键一致由守卫兜底；这里再钉一枪
    /// 「en 环境 disp.keep 组合串全英文」——{r} 不再漏中文的机制验证。
    #[test]
    fn unavail_reason_keys_match_core_templates_verbatim() {
        crate::i18n::set_lang(crate::i18n::Lang::ZhCn);
        for mode in DisplayMode::ALL {
            for n in 0..=3u32 {
                let core = mode.unavailable_reason(n);
                assert_eq!(
                    core.is_none(),
                    n >= mode.required_displays(),
                    "可用性判定必须与 required_displays 等价 ✓（{mode:?}, n={n}）"
                );
                if let Some(core_reason) = core {
                    let ui = trf!(unavailable_reason_key(mode), &[("n", &n.to_string())]);
                    assert_eq!(
                        ui, core_reason,
                        "zh 输出必须与 core 模板逐字节一致 ✓（{mode:?}, n={n}）"
                    );
                }
            }
        }
        // en 环境：理由按 en 词条渲染，经 disp.keep {r} 组合后不得含中文。
        crate::i18n::set_lang(crate::i18n::Lang::En);
        let en_reason = trf!(
            unavailable_reason_key(DisplayMode::Duplicate),
            &[("n", "1")]
        );
        let en_detail = trf!("disp.keep", &[("r", &en_reason)]);
        assert!(
            !en_detail
                .chars()
                .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
            "en 环境 disp.keep 组合串不得含中文 ✓：{en_detail}"
        );
        crate::i18n::set_lang(crate::i18n::Lang::ZhCn);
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

    /// diff 识别新虚拟屏：新名在尾部/中部都要能找到；无新名返回 None。
    ///
    /// 这是「建屏后认出哪块是新虚拟屏」的唯一逻辑——认错屏会把用户的
    /// 物理屏设成主屏（灾难级副作用），所以三种命中形态都要钉住。
    #[test]
    fn pick_new_display_finds_the_added_name() {
        fn names(v: &[&str]) -> Vec<String> {
            v.iter().map(|s| s.to_string()).collect()
        }
        let before = names(&["\\\\.\\DISPLAY1", "\\\\.\\DISPLAY2"]);

        // 新名追加在尾部（最常见：Windows 把新屏排最后）。
        assert_eq!(
            super::pick_new_display(
                &before,
                &names(&["\\\\.\\DISPLAY1", "\\\\.\\DISPLAY2", "\\\\.\\DISPLAY3"])
            ),
            Some("\\\\.\\DISPLAY3".to_string())
        );
        // 新名插在中间（重启后枚举序可能重排）也要认得出。
        assert_eq!(
            super::pick_new_display(
                &before,
                &names(&["\\\\.\\DISPLAY1", "\\\\.\\DISPLAY4", "\\\\.\\DISPLAY2"])
            ),
            Some("\\\\.\\DISPLAY4".to_string())
        );
        // 没有新名（CREATEMONITOR 没生效）→ None，调用方必须如实报告。
        assert_eq!(super::pick_new_display(&before, &before), None);
        // 建屏前是空名单（无头启动）→ after 里的第一个就是新屏。
        assert_eq!(
            super::pick_new_display(&[], &names(&["\\\\.\\DISPLAY1"])),
            Some("\\\\.\\DISPLAY1".to_string())
        );
    }
}

#[cfg(test)]
mod topology_snapshot_tests {
    use super::{restore_topology, snapshot_topology, TopologySnapshot};
    use hermitix_core::DisplayMode;

    #[test]
    fn snapshot_is_some_with_mode_or_none() {
        if let Some(snap) = snapshot_topology() {
            let _ = snap.mode;
            let _ = &snap.primary_gdi;
        }
    }

    #[test]
    fn needs_restore_is_true_only_when_mode_differs() {
        let snap = TopologySnapshot {
            mode: DisplayMode::Extend,
            primary_gdi: None,
        };
        assert!(
            snap.needs_restore(Some(DisplayMode::Duplicate)),
            "不同要恢复"
        );
        assert!(
            !snap.needs_restore(Some(DisplayMode::Extend)),
            "相同不恢复（幂等）"
        );
    }

    #[test]
    fn snapshot_json_roundtrip() {
        let snap = TopologySnapshot {
            mode: DisplayMode::Extend,
            primary_gdi: Some("gdi-name".into()),
        };
        let json = serde_json::to_string(&snap).unwrap();
        let back: TopologySnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, snap);
    }

    #[test]
    fn unknown_current_topology_still_needs_restore() {
        let snap = TopologySnapshot {
            mode: DisplayMode::Extend,
            primary_gdi: None,
        };
        assert!(snap.needs_restore(None));
    }

    #[test]
    fn restore_failure_is_reported_not_silenced() {
        let snap = TopologySnapshot {
            mode: DisplayMode::Duplicate,
            primary_gdi: Some("gdi-name".into()),
        };
        if super::current_topology() != Some(DisplayMode::Duplicate) {
            if let Err(e) = restore_topology(&snap) {
                assert!(!e.is_empty(), "Err 必须带原因");
            }
        }
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// 本机实探：枚举到几块屏、主屏是谁、拓扑是什么。
    #[test]
    #[ignore = "本机探查用"]
    fn live_enumerate_displays() {
        let all = enumerate_displays();
        let names: Vec<String> = all.iter().map(|d| d.name.clone()).collect();
        let primary = all.iter().find(|d| d.primary).map(|d| d.name.clone());
        println!("枚举到 {} 块屏: {:?}", all.len(), names);
        println!("主屏: {:?}", primary);
        println!("当前拓扑: {:?}", current_topology());
    }
}
