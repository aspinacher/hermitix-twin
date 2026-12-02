//! 显示电源策略（R5 被控端保持屏幕开启）：主机推流会话期间保持系统与
//! 显示器不休眠，会话结束恢复原电源策略；会话外不干预本机电源策略（Q5）。
//!
//! Win32 `SetThreadExecutionState` 的执行态**按线程绑定**：ES_CONTINUOUS
//! 由调用线程持有，线程退出即失效。因此守卫持有一个**专用常驻续期线程**——
//! 启动即申请，30s 周期重申（部分 OEM 电源驱动会重置外部申请，方案 3.5），
//! 停止时由同一线程调 `ES_CONTINUOUS` 清除后再退出。API 失败仅记日志、
//! 不阻断会话（虚拟机/RDP 会话内行为差异见方案风险 Q5）。
//!
//! 守卫模式与 [`crate::screen_activity::Jiggle`] 一致：start 返回守卫，
//! Drop 兜底停止并回收线程。

/// 屏幕常亮守卫：创建即申请，Drop/`stop` 恢复原电源策略。
/// 非 Windows 平台为空实现（Linux/macOS 电源接口暂不干预）。
pub struct DisplayAwake {
    #[cfg(windows)]
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(windows)]
    handle: Option<std::thread::JoinHandle<()>>,
}

/// 续期周期（秒）：低于常见「30 分钟无操作熄屏」策略两个数量级即可，
/// OEM 驱动重置外部申请的典型间隔在分钟级，30s 重申足够密。
const RENEW_INTERVAL_SECS: u64 = 30;

impl DisplayAwake {
    /// 会话开始：启动续期线程并立即申请常亮。
    pub fn start() -> Self {
        #[cfg(windows)]
        {
            use std::sync::atomic::{AtomicBool, Ordering};
            let stop = std::sync::Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let handle = std::thread::Builder::new()
                .name("display-awake".into())
                .spawn(move || {
                    use windows::Win32::System::Power::{
                        SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED,
                        ES_SYSTEM_REQUIRED,
                    };
                    // 启动即申请（会话开始 = 立刻保屏，不等第一个续期周期）。
                    // 失败仅记日志：RDP 会话/虚拟机下可能被拒，不阻断推流（Q5）。
                    unsafe {
                        let prev = SetThreadExecutionState(
                            ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
                        );
                        // 失败返回 0（NULL）。
                        if prev.0 == 0 {
                            tracing::warn!("屏幕常亮申请失败（SetThreadExecutionState 返回空）");
                        }
                    }
                    let mut since_renew = 0u64;
                    while !flag.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_secs(1));
                        since_renew += 1;
                        if since_renew >= RENEW_INTERVAL_SECS {
                            since_renew = 0;
                            // 续期 = 以同一组标志重申（ES_CONTINUOUS 语义）。
                            unsafe {
                                SetThreadExecutionState(
                                    ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
                                );
                            }
                        }
                    }
                    // 恢复：清除本线程持有的执行态，电源策略交还系统。
                    unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
                });
            match handle {
                Ok(h) => Self { stop, handle: Some(h) },
                Err(e) => {
                    tracing::warn!("屏幕常亮线程启动失败（本会话不保屏）: {e}");
                    Self {
                        stop,
                        handle: None,
                    }
                }
            }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    /// 会话结束：通知续期线程清除执行态并回收（幂等；Drop 兜底调用）。
    pub fn stop(&mut self) {
        #[cfg(windows)]
        {
            use std::sync::atomic::Ordering;
            self.stop.store(true, Ordering::SeqCst);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
        #[cfg(not(windows))]
        {
            // 空：非 Windows 无资源。
        }
    }
}

#[cfg(windows)]
impl Drop for DisplayAwake {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// start→stop 往返：线程正常回收，重复 stop 幂等（不 panic、不悬挂）。
    #[test]
    fn start_stop_roundtrip_is_idempotent() {
        let mut guard = DisplayAwake::start();
        guard.stop();
        guard.stop(); // 第二次 stop：handle 已 take，no-op
        // 再次 start + 直接 Drop（走 drop 兜底路径）。
        let _guard = DisplayAwake::start();
    }
}
