/// 显示拓扑监听的运行期接线（设计 §六.2）。
///
/// 只在 VDD 帧通道建立时启动：监听的全部动作都围绕「VDD 通道别断、拓扑别漂移」，
/// 没有 VDD 的会话监听它没有意义。
///
/// ## 动作执行边界（诚实标注）
///
/// - `ReapplyConfig`：走已验证的 `apply_display_mode`（会话内切换，无需提权）；
/// - `RebindTextures`：只报状态——VDD 通道内部已按尺寸重建 staging 纹理
///   （`staging_for` 机制），此处不重复造；
/// - `EnterRetry`/`KeepWaiting`：用 `WatchState::in_retry()` 去重，只在**进入窗口时**
///   报一次，不每 tick 刷屏；
/// - `EscalateRecreate`：只提示用户手动跑一次「一键安装并配置」——CREATEMONITOR 是
///   驱动 IOCTL，未提权无效果，而会话中途弹 UAC 是更糟的体验，不擅自提权。
#[cfg(windows)]
static WATCH_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(windows)]
static WATCH_ALIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// R-176 ✓：停止 VDD 拓扑监听线程（会话结束/退出时调用 ✓ 停止位置位 ✓ 线程下一轮 tick 退出 ✓）。
#[cfg(windows)]
pub(crate) fn stop_vdd_watch() {
    WATCH_STOP.store(true, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(windows)]
pub(crate) fn spawn_vdd_topology_watch(
    tx_status: async_channel::Sender<crate::runtime::UiMessage>,
) {
    use crate::display_watch::{
        classify_watch_event, spawn_display_watch, WatchAction, WatchEvent, WatchState,
    };
    use hermitix_core::DisplayMode;

    // 事件通道：Win32 消息线程 → 本线程的分类循环。
    let (ev_tx, ev_rx) = std::sync::mpsc::channel::<WatchEvent>();
    let _listener = spawn_display_watch(ev_tx);

    // R-176 ✓：单例防叠加（VDD 重连重复 spawn 会叠线程 ✗）
    if WATCH_ALIVE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        // 设计 v0.43.0 指令：VDD 在线即「克隆 + VDD 主屏」，故目标态恒为 Duplicate。
        let mut st = WatchState {
            last_size: None,
            retry_started_at: None,
            configured: Some(DisplayMode::Duplicate),
        };
        let start = std::time::Instant::now();
        let mut channel_was_present = crate::vdd_channel::VddChannel::probe().is_some();

        loop {
            // R-176 ✓：停止位检查，下一轮退出 ✓
            if WATCH_STOP.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            // 500ms 心跳：既当 Tick 用，也顺便做本轮观测采集。
            let ev = ev_rx
                .recv_timeout(std::time::Duration::from_millis(500))
                .unwrap_or(WatchEvent::Tick);
            let now_ms = start.elapsed().as_millis() as u64;

            // 观测：VDD 通道在不在（probe 是廉价命名对象探测）+ 当前 CCD 拓扑。
            let channel_present = crate::vdd_channel::VddChannel::probe().is_some();
            let topo = crate::display::current_topology();

            // 由「在→不在 / 不在→在」的真实迁移合成 ChannelLost/ChannelRestored：
            // 这样重试窗口从真正丢失的那一刻起算，而不是从下一个 Tick 起算。
            let effective = match ev {
                WatchEvent::ChannelLost | WatchEvent::ChannelRestored => ev,
                WatchEvent::Tick | WatchEvent::TopologyChanged => {
                    match (channel_was_present, channel_present) {
                        (true, false) => WatchEvent::ChannelLost,
                        (false, true) => WatchEvent::ChannelRestored,
                        _ => ev,
                    }
                }
            };
            channel_was_present = channel_present;

            let was_in_retry = st.in_retry();
            let (action, next) = classify_watch_event(effective, &st, None, now_ms, topo);
            st = next;

            // 设计 §六.2「期间恢复 → 继续」：刚离开重试窗口且通道回来了，播报一次恢复。
            if was_in_retry && !st.in_retry() && channel_present {
                let _ = tx_status.send_blocking(crate::runtime::UiMessage::Status(
                    "VDD 帧通道已恢复".to_string(),
                ));
            }

            match action {
                WatchAction::ReapplyConfig => {
                    let rep = crate::display::apply_display_mode(DisplayMode::Duplicate);
                    let _ = tx_status.send_blocking(crate::runtime::UiMessage::Status(
                        if rep.applied {
                            "检测到显示拓扑被改变，已重新应用克隆拓扑".to_string()
                        } else {
                            format!("检测到拓扑改变，但重新应用克隆失败：{}", rep.detail)
                        },
                    ));
                }
                WatchAction::EnterRetry | WatchAction::KeepWaiting => {
                    // in_retry() 即为「在窗口内」的唯一真相；刚进窗口才播报一次。
                    if action == WatchAction::EnterRetry {
                        let _ = tx_status.send_blocking(crate::runtime::UiMessage::Status(
                            "VDD 帧通道暂时不可用，正在等待恢复（8 秒内）".to_string(),
                        ));
                    }
                }
                WatchAction::EscalateRecreate => {
                    let _ = tx_status.send_blocking(crate::runtime::UiMessage::Status(
                        "VDD 通道超过 8 秒未恢复：请在设置里对虚拟屏执行一次『一键安装并配置』"
                            .to_string(),
                    ));
                }
                WatchAction::RebindTextures | WatchAction::Ignore => {}
            }
        }
        WATCH_ALIVE.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}
