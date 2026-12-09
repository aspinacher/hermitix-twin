//! 屏幕活动模拟：±1px 抖动鼠标光标，强制合成器持续产出新帧
//! （DXGI DuplicateOutput 在桌面完全静止时不返回帧——正常语义）。
//! 抖动不产生点击，只改桌面像素；`Jiggle` 守卫在 Drop 时停止线程。
//!
//! 用途：bench 的 DXGI/GPU 场景需要在无人工干预的验证环境里持续取帧。

pub struct Jiggle {
    #[cfg(windows)]
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(windows)]
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Jiggle {
    /// 启动光标抖动线程（40ms 节拍，接近真实用户活动频率）；
    /// 返回的守卫 Drop 时停止并回收线程。
    pub fn start() -> Self {
        Self::with_interval(40)
    }

    /// 高频模式（4ms 节拍）：强制合成器持续产帧，用于 bench 隔离
    /// DXGI/GPU 管线本身耗时——40ms 节拍会把 P50 卡在节拍间隔上。
    pub fn start_fast() -> Self {
        Self::with_interval(4)
    }

    fn with_interval(interval_ms: u64) -> Self {
        #[cfg(windows)]
        {
            use std::sync::atomic::{AtomicBool, Ordering};
            let stop = std::sync::Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let handle = std::thread::spawn(move || {
                use windows::Win32::Foundation::POINT;
                use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};
                while !flag.load(Ordering::SeqCst) {
                    unsafe {
                        let mut p = POINT::default();
                        if GetCursorPos(&mut p).is_ok() {
                            let toggle = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis() / 100)
                                .unwrap_or(0);
                            let dx = if toggle.is_multiple_of(2) { 1 } else { -1 };
                            let _ = SetCursorPos(p.x + dx, p.y);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(interval_ms));
                }
            });
            Self {
                stop,
                handle: Some(handle),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = interval_ms;
            Self {}
        }
    }
}

#[cfg(windows)]
impl Drop for Jiggle {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
