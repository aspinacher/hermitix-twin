//! 运行中显示拓扑监听（设计 §六.2：锁屏捕获与显示模式方案的「自动化流程」）。
//!
//! ## 设计 §六.2 要求
//!
//! 收到事件：
//! - 元数据尺寸变了 → 重建 D3D 纹理绑定，继续读；
//! - 通道消失 → 进入 8 秒重试窗口，期间恢复则继续，超时则升级为重建+重切拓扑；
//! - 用户手动改了拓扑 → 重新应用配置的模式。
//!
//! ## 职责切分
//!
//! - `classify_watch_event`：**纯函数决策核心**（不碰系统，正反案例全单测）；
//! - `spawn_display_watch`：Win32 消息Only窗口线程，只把 WM_DISPLAYCHANGE /
//!   WM_SETTINGCHANGE 转成 `WatchEvent` 丢进 channel（GTK4 不转发这些消息）；
//! - 动作执行（RebindTextures/EscalateRecreate）由调用方（VDD 消费侧）接，
//!   那需要 D3D 设备与驱动 IOCTL 上下文，本模块不越界。

use hermitix_core::DisplayMode;

/// 重试窗口（与 vdd_channel 的 DISCOVERY_WINDOW 同为 8s，设计 §六.2）。
pub const RETRY_WINDOW_MS: u64 = 8_000;

/// 监听事件（由 Win32 消息线程或调用方产生）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchEvent {
    /// 系统显示配置变化（WM_DISPLAYCHANGE / WM_SETTINGCHANGE）。
    TopologyChanged,
    /// VDD 帧通道消失（打开/读取失败）。
    ChannelLost,
    /// VDD 帧通道恢复（重新打开成功）。
    ChannelRestored,
    /// 周期心跳（由调用方按自己的节律投递，用于重试窗口计时）。
    Tick,
}

/// 决策输出（设计 §六.2 的动作）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchAction {
    /// 无事发生。
    Ignore,
    /// 元数据尺寸变了：重建 D3D 纹理绑定后继续读。
    RebindTextures,
    /// 进入 8 秒重试窗口。
    EnterRetry,
    /// 窗口内继续等。
    KeepWaiting,
    /// 窗口超时：升级处置（CREATEMONITOR + 重切拓扑；需提权，由调用方走驱动操作）。
    EscalateRecreate,
    /// 用户手动改了拓扑：重新应用配置的模式。
    ReapplyConfig,
}

/// 监听状态（纯数据，调用方持有；时间由外部喂入以保证可测）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchState {
    /// 上次已知元数据尺寸（None = 未知/通道不在）。
    pub last_size: Option<(u32, u32)>,
    /// 重试窗口起点（单调毫秒）；None = 不在窗口内。
    pub retry_started_at: Option<u64>,
    /// 自动配置的目标模式（None = 用户没配过，不做「重应用」）。
    pub configured: Option<DisplayMode>,
}

impl WatchState {
    /// 是否处于重试窗口内（供 UI 显示「等待恢复」）。
    pub fn in_retry(&self) -> bool {
        self.retry_started_at.is_some()
    }
}

/// 纯决策：给定事件与观测，返回该做什么 + 新状态。
pub fn classify_watch_event(
    ev: WatchEvent,
    st: &WatchState,
    now_size: Option<(u32, u32)>,
    now_ms: u64,
    current_topology: Option<DisplayMode>,
) -> (WatchAction, WatchState) {
    let mut next = st.clone();

    // 通道已不在：任何事件都先确保进入/推进重试窗口（尺寸类判断让位）。
    if now_size.is_none() && ev != WatchEvent::ChannelRestored {
        if next.retry_started_at.is_none() {
            next.retry_started_at = Some(now_ms);
            return (WatchAction::EnterRetry, next);
        }
        if ev == WatchEvent::Tick {
            let started = next.retry_started_at.unwrap_or(now_ms);
            if now_ms.saturating_sub(started) >= RETRY_WINDOW_MS {
                next.retry_started_at = None;
                return (WatchAction::EscalateRecreate, next);
            }
            return (WatchAction::KeepWaiting, next);
        }
        return (WatchAction::Ignore, next);
    }

    match ev {
        WatchEvent::ChannelRestored => {
            next.retry_started_at = None;
            if now_size != st.last_size {
                next.last_size = now_size;
                (WatchAction::RebindTextures, next)
            } else {
                (WatchAction::Ignore, next)
            }
        }
        WatchEvent::ChannelLost => {
            next.retry_started_at = Some(now_ms);
            (WatchAction::EnterRetry, next)
        }
        WatchEvent::Tick => {
            if next.retry_started_at.is_some() {
                let started = next.retry_started_at.unwrap_or(now_ms);
                if now_ms.saturating_sub(started) >= RETRY_WINDOW_MS {
                    next.retry_started_at = None;
                    return (WatchAction::EscalateRecreate, next);
                }
                return (WatchAction::KeepWaiting, next);
            }
            if now_size != st.last_size {
                next.last_size = now_size;
                return (WatchAction::RebindTextures, next);
            }
            (WatchAction::Ignore, next)
        }
        WatchEvent::TopologyChanged => {
            next.retry_started_at = None;
            if now_size != st.last_size {
                next.last_size = now_size;
                return (WatchAction::RebindTextures, next);
            }
            let drifted = matches!(
                (next.configured, current_topology),
                (Some(want), Some(now)) if now != want
            );
            if drifted {
                (WatchAction::ReapplyConfig, next)
            } else {
                (WatchAction::Ignore, next)
            }
        }
    }
}

// ==================== Win32 监听器 ====================

/// 发送端的进程内存储（窗口过程是裸函数指针，捕不住环境）。
#[cfg(windows)]
static WATCH_TX: std::sync::Mutex<Option<std::sync::mpsc::Sender<WatchEvent>>> =
    std::sync::Mutex::new(None);

/// 启动显示变化监听线程（消息Only窗口 + 窗口过程）。
///
/// 只发 `WatchEvent::TopologyChanged`；通道丢失/恢复与心跳由调用方按自己的帧循环
/// 投递（那需要读元数据的上下文，不在这里做）。
///
/// GTK4 在 Windows 上不转发 WM_DISPLAYCHANGE；消息Only窗口（父为 HWND_MESSAGE）
/// 是最轻的可靠钩子：不可见、不占任务栏、随线程退出自动销毁。类名带 PID，
/// 多实例互不踩。
#[cfg(windows)]
pub fn spawn_display_watch(tx: std::sync::mpsc::Sender<WatchEvent>) -> std::thread::JoinHandle<()> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW,
        TranslateMessage, CS_CLASSDC, MSG, WM_DISPLAYCHANGE, WM_SETTINGCHANGE, WNDCLASSW,
    };

    std::thread::spawn(move || {
        if let Ok(mut guard) = WATCH_TX.lock() {
            *guard = Some(tx);
        }

        let class_name: Vec<u16> = format!("hermitix-display-watch-{}", std::process::id())
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            let _ = (wp, lp);
            if msg == WM_DISPLAYCHANGE || msg == WM_SETTINGCHANGE {
                if let Ok(guard) = WATCH_TX.lock() {
                    if let Some(tx) = guard.as_ref() {
                        let _ = tx.send(WatchEvent::TopologyChanged);
                    }
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }

        let wc = WNDCLASSW {
            style: CS_CLASSDC,
            lpfnWndProc: Some(wndproc),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        if unsafe { RegisterClassW(&wc) } == 0 {
            return; // 注册失败：监听退化为「无」，调用方仍有自己的心跳兜底
        }

        // HWND_MESSAGE 是消息Only窗口的父（值 -3），不可见、不占任务栏。
        // HWND 是 *mut c_void 包装，不能写字面量整数——显式转型。
        let hwnd_msg_parent = HWND(-3isize as *mut core::ffi::c_void);
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(std::ptr::null()),
                Default::default(),
                0,
                0,
                0,
                0,
                hwnd_msg_parent,
                None,
                None,
                None,
            )
        };
        // CreateWindowExW 返回 Result：Err 即创建失败（句柄无效）。
        let Ok(_hwnd) = hwnd else {
            return;
        };

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            unsafe {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }
    })
}

#[cfg(not(windows))]
pub fn spawn_display_watch(
    _tx: std::sync::mpsc::Sender<WatchEvent>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(|| {})
}

#[cfg(test)]
mod watch_tests {
    use super::*;

    fn base() -> WatchState {
        WatchState {
            last_size: Some((1920, 1080)),
            retry_started_at: None,
            configured: Some(DisplayMode::Duplicate),
        }
    }

    // ---------- 正例 ----------

    #[test]
    fn size_change_rebinds() {
        let (a, s2) = classify_watch_event(
            WatchEvent::TopologyChanged,
            &base(),
            Some((2560, 1440)),
            1_000,
            Some(DisplayMode::Duplicate),
        );
        assert_eq!(a, WatchAction::RebindTextures);
        assert_eq!(s2.last_size, Some((2560, 1440)));
    }

    #[test]
    fn channel_lost_enters_retry_and_tick_keeps_waiting() {
        let (a1, s1) =
            classify_watch_event(WatchEvent::TopologyChanged, &base(), None, 1_000, None);
        assert_eq!(a1, WatchAction::EnterRetry);
        let (a2, _) = classify_watch_event(
            WatchEvent::Tick,
            &s1,
            None,
            1_000 + RETRY_WINDOW_MS - 1,
            None,
        );
        assert_eq!(a2, WatchAction::KeepWaiting);
    }

    #[test]
    fn retry_timeout_escalates_and_closes_window() {
        let (_, s1) = classify_watch_event(WatchEvent::ChannelLost, &base(), None, 1_000, None);
        let (a, s2) =
            classify_watch_event(WatchEvent::Tick, &s1, None, 1_000 + RETRY_WINDOW_MS, None);
        assert_eq!(a, WatchAction::EscalateRecreate);
        assert!(!s2.in_retry(), "窗口必须关闭，让上层重来");
    }

    #[test]
    fn recovery_with_same_size_is_ignore() {
        let st = WatchState {
            last_size: Some((1920, 1080)),
            retry_started_at: Some(500),
            configured: None,
        };
        let (a, s2) = classify_watch_event(
            WatchEvent::ChannelRestored,
            &st,
            Some((1920, 1080)),
            9_000,
            None,
        );
        assert_eq!(a, WatchAction::Ignore, "同尺寸恢复不需要重建");
        assert!(!s2.in_retry());
    }

    #[test]
    fn user_changed_topology_reapplies_config() {
        let (a, _) = classify_watch_event(
            WatchEvent::TopologyChanged,
            &base(),
            Some((1920, 1080)),
            2_000,
            Some(DisplayMode::Extend),
        );
        assert_eq!(a, WatchAction::ReapplyConfig);
    }

    // ---------- 反例 ----------

    /// 没配过（configured=None）时绝不「重应用」——否则会把用户的手动选择改回去。
    #[test]
    fn no_config_never_reapplies() {
        let st = WatchState {
            last_size: Some((1920, 1080)),
            retry_started_at: None,
            configured: None,
        };
        let (a, _) = classify_watch_event(
            WatchEvent::TopologyChanged,
            &st,
            Some((1920, 1080)),
            2_000,
            Some(DisplayMode::Extend),
        );
        assert_eq!(a, WatchAction::Ignore);
    }

    /// 反例：无事可做时不得产生动作（无谓切拓扑会闪屏）。
    #[test]
    fn nothing_changed_is_ignore() {
        let st = base();
        let (a, s2) = classify_watch_event(
            WatchEvent::TopologyChanged,
            &st,
            Some((1920, 1080)),
            2_000,
            Some(DisplayMode::Duplicate),
        );
        assert_eq!(a, WatchAction::Ignore);
        assert_eq!(s2, st, "状态不得被无谓修改");
    }

    /// 反例：升级动作后窗口关闭，不会每 tick 都升级（防刷屏/防重入）。
    #[test]
    fn escalate_does_not_repeat() {
        let (_, s1) = classify_watch_event(WatchEvent::ChannelLost, &base(), None, 0, None);
        let (a2, s2) = classify_watch_event(WatchEvent::Tick, &s1, None, RETRY_WINDOW_MS, None);
        assert_eq!(a2, WatchAction::EscalateRecreate);
        let (a3, _) = classify_watch_event(WatchEvent::Tick, &s2, None, RETRY_WINDOW_MS + 1, None);
        assert_eq!(
            a3,
            WatchAction::EnterRetry,
            "窗口已关：重新进入，而不是重复升级"
        );
    }
}
