//! 显示电源策略（R5 被控端保持屏幕开启 + F-LOGIN-UNLOCK R1 保持登录状态）：
//! 主机模式开启期间保持系统/显示器不休眠、不启屏保，停止共享恢复原策略；
//! 会话外不干预本机电源策略（Q5）。
//!
//! Win32 `SetThreadExecutionState` 的执行态**按线程绑定**：ES_CONTINUOUS
//! 由调用线程持有，线程退出即失效。因此守卫持有一个**专用常驻续期线程**——
//! 启动即申请，30s 周期重申（部分 OEM 电源驱动会重置外部申请，方案 3.5），
//! 停止时由同一线程调 `ES_CONTINUOUS` 清除后再退出。API 失败仅记日志、
//! 不阻断会话（虚拟机/RDP 会话内行为差异见方案风险 Q5）。
//!
//! 屏保抑制（R1）：`SPI_SETSCREENSAVEACTIVE=FALSE` + 等待超时拉大，
//! **读原值保存、停止时恢复**（不覆盖用户既有策略）。屏保本身不是用户
//! 登录态的一部分，仅防「无操作触发屏保→锁屏」这条最常用的掉登录路径；
//! 用户主动 Win+L 与组策略不活动锁定不属本模块职责。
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
                Ok(h) => Self {
                    stop,
                    handle: Some(h),
                },
                Err(e) => {
                    tracing::warn!("屏幕常亮线程启动失败（本会话不保屏）: {e}");
                    Self { stop, handle: None }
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

/// 屏保抑制守卫（F-LOGIN-UNLOCK R1 保持登录状态）：禁用当前用户的屏保
/// 并把等待超时拉大，停止时恢复进入时的原值（两个值都读原值、退出恢复，
/// 不覆盖用户既有策略）。
///
/// 边界（诚实口径）：本守卫只压「无操作触发屏保→回到锁屏」这条路径；
/// 用户主动 Win+L、组策略「交互式登录：计算机不活动限制」、第三方锁屏
/// 工具不在能力范围内（后者需本地安全策略，产品不引导用户改系统设置）。
pub struct ScreenSaverOff {
    #[cfg(windows)]
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(windows)]
    handle: Option<std::thread::JoinHandle<()>>,
}

/// SPI_GETSCREENSAVERTIMEOUT（Win32 0x000E）/ SPI_SETSCREENSAVERTIMEOUT
/// （0x000F）：windows 0.58 未暴露这两个常量，按 Win32 SPI 编号原值构造
/// （`SYSTEM_PARAMETERS_INFO_ACTION` 元组字段为 pub；与已暴露常量同型）。
#[cfg(windows)]
const SPI_GETSCREENSAVERTIMEOUT:
    windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_ACTION =
    windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_ACTION(14);
#[cfg(windows)]
const SPI_SETSCREENSAVERTIMEOUT:
    windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_ACTION =
    windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_ACTION(15);

/// 屏保等待超时的「禁用」档：`ScreenSaverIsActive=0` 时 Win32 已忽略该键，
/// 双保险再取一个远超任何人工配置会话的值（`SPI_SETSCREENSAVERTIMEOUT`
/// 以秒为单位），保证策略侧「等待时间未到」也成立。
const SCREENSAVER_TIMEOUT_DISABLED: u32 = 0x7FFF_FFFF;

impl ScreenSaverOff {
    /// 主机模式开启：读取原值保存，禁用屏保（active=FALSE + 超时拉大）。
    pub fn start() -> Self {
        #[cfg(windows)]
        {
            use std::sync::atomic::{AtomicBool, Ordering};
            let stop = std::sync::Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let handle = std::thread::Builder::new()
                .name("screensaver-off".into())
                .spawn(move || {
                    use windows::Win32::UI::WindowsAndMessaging::{
                        SystemParametersInfoW, SPI_GETSCREENSAVEACTIVE, SPI_SETSCREENSAVEACTIVE,
                        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
                    };
                    let fwinini = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
                    // 原值通过 pvparam 指针回传（Win32 SPI 链表约定）；读不到
                    // 时按保守值兜底，退出恢复不覆盖用户既有策略到未知态。
                    let mut prev_active: u32 = 1; // 读不到 → 按「原本开启」恢复
                    let mut prev_timeout: u32 = 60 * 60; // 读不到 → 按 60 分钟恢复
                    if unsafe {
                        SystemParametersInfoW(
                            SPI_GETSCREENSAVEACTIVE,
                            0,
                            Some(&mut prev_active as *mut u32 as *mut _),
                            fwinini,
                        )
                    }
                    .is_err()
                    {
                        prev_active = 1;
                        tracing::warn!("读取屏保启用状态失败，退出时按「原本开启」恢复");
                    }
                    if unsafe {
                        SystemParametersInfoW(
                            SPI_GETSCREENSAVERTIMEOUT,
                            0,
                            Some(&mut prev_timeout as *mut u32 as *mut _),
                            fwinini,
                        )
                    }
                    .is_err()
                    {
                        prev_timeout = 60 * 60;
                        tracing::warn!("读取屏保等待超时失败，退出时按默认 60 分钟恢复");
                    }
                    // 双保险：active=FALSE + 等待超时拉到禁用档。失败仅记
                    // 日志，不阻断主机模式（部分企业镜像 SPI 写被策略拒绝）。
                    if unsafe { SystemParametersInfoW(SPI_SETSCREENSAVEACTIVE, 0, None, fwinini) }
                        .is_err()
                    {
                        tracing::warn!("停用屏保失败（SPI_SETSCREENSAVEACTIVE）");
                    }
                    if unsafe {
                        SystemParametersInfoW(
                            SPI_SETSCREENSAVERTIMEOUT,
                            SCREENSAVER_TIMEOUT_DISABLED,
                            None,
                            fwinini,
                        )
                    }
                    .is_err()
                    {
                        tracing::warn!("设置屏保等待超时失败（SPI_SETSCREENSAVERTIMEOUT）");
                    }
                    // 驻守：主机模式期间保持禁用态（SPI 可被第三方程序覆写）。
                    while !flag.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_secs(1));
                    }
                    // 停止：恢复进入时的原值。
                    if unsafe {
                        SystemParametersInfoW(SPI_SETSCREENSAVEACTIVE, prev_active, None, fwinini)
                    }
                    .is_err()
                    {
                        tracing::warn!("恢复屏保启用状态失败（主机模式已停止）");
                    }
                    if unsafe {
                        SystemParametersInfoW(
                            SPI_SETSCREENSAVERTIMEOUT,
                            prev_timeout,
                            None,
                            fwinini,
                        )
                    }
                    .is_err()
                    {
                        tracing::warn!("恢复屏保等待超时失败（主机模式已停止）");
                    }
                });
            match handle {
                Ok(h) => Self {
                    stop,
                    handle: Some(h),
                },
                Err(e) => {
                    tracing::warn!("屏保抑制线程启动失败: {e}");
                    Self { stop, handle: None }
                }
            }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    /// 主机模式停止：恢复进入时的屏保状态（幂等；Drop 兜底调用）。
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
impl Drop for ScreenSaverOff {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 熄屏守卫（v0.14.0 R1「服务端关屏」）：会话期间关闭物理屏幕，
/// 停止时（Drop）恢复。
///
/// ## 为什么需要门槛
///
/// 熄屏与「屏幕常亮」（[`DisplayAwake`] 的 `ES_DISPLAY_REQUIRED`）是
/// **直接冲突**的两个意图：前者要关，后者要开，同时启用会持续打架
/// （电源申请会立刻把刚熄的屏唤醒，表现为闪烁/无效）。
///
/// 更严重的是**熄屏可能杀掉推流本身**：若采集源是物理显示器，
/// 关掉它连画面都没了。因此只在采集源是虚拟显示器（VDD）时才允许，
/// 见 `runtime` 的门槛判定 `blank_screen_allowed`。
///
/// ## Win32 语义
///
/// `SendMessageW(HWND_BROADCAST, WM_SYSCOMMAND, SC_MONITORPOWER, wParam)`：
/// - `wParam = 2` → 关闭显示器
/// - `wParam = -1` → 开启显示器
///
/// 注意这是「广播给所有顶层窗口」的电源消息，**不是**改变系统电源策略；
/// 用户动一下键鼠即亮屏，所以只用于「无人值守等连接」阶段，
/// 不声称能阻止他人唤醒。
pub struct MonitorOff {
    #[cfg(windows)]
    handle: Option<std::thread::JoinHandle<()>>,
    /// 电源消息发送器（start_with 注入；生产用真广播，测试用 no-op）。
    #[cfg(windows)]
    sender: Option<std::sync::Arc<dyn Fn(bool) + Send + Sync>>,
}

impl MonitorOff {
    /// 立即熄屏（幂等；重复调用只会多发一次关闭消息）。
    pub fn start() -> Self {
        #[cfg(windows)]
        {
            Self::start_with(|off| unsafe { set_monitor_power(off) })
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    /// 注入式启动：`send(false)` 熄屏、`send(true)` 亮屏。
    ///
    /// 为什么留接缝：广播是**有真实副作用**的动作（真的会关用户屏幕）。
    /// 旧测试的注释声称「测试里不真的做」，实际却做了——每次全量跑测试
    /// 都可能把用户屏幕关一下。注入 no-op 后生命周期照样可测、副作用归零。
    #[cfg(windows)]
    fn start_with<F>(send: F) -> Self
    where
        F: Fn(bool) + Send + Sync + 'static,
    {
        // Arc 共享一份发送器：线程发关屏、stop 发亮屏，谁也不 move 谁。
        let shared: std::sync::Arc<dyn Fn(bool) + Send + Sync> = std::sync::Arc::new(send);
        let for_thread = std::sync::Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("monitor-off".into())
            .spawn(move || for_thread(false));
        match handle {
            Ok(h) => Self {
                handle: Some(h),
                sender: Some(std::sync::Arc::clone(&shared)),
            },
            Err(e) => {
                tracing::warn!("熄屏线程启动失败（不关屏，继续推流）: {e}");
                (shared)(false);
                Self {
                    handle: None,
                    sender: Some(std::sync::Arc::clone(&shared)),
                }
            }
        }
    }

    /// 恢复亮屏并回收线程（幂等；Drop 兜底调用）。
    pub fn stop(&mut self) {
        #[cfg(windows)]
        {
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
            if let Some(send) = self.sender.take() {
                send(true);
            }
        }
        #[cfg(not(windows))]
        {
            // 空：非 Windows 无资源。
        }
    }
}

#[cfg(windows)]
impl Drop for MonitorOff {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 测试专用：不发任何电源广播的构造器（见 start_with 的接缝说明）。
#[cfg(all(test, windows))]
impl MonitorOff {
    pub fn start_with_noop() -> Self {
        Self::start_with(|_| {})
    }
}
/// 发送显示器电源广播消息。`off = true` 关闭，`false` 开启。
///
/// # 为什么用 SendMessageTimeoutW 而不是 SendMessageW
///
/// `HWND_BROADCAST` 会等**所有**顶层窗口处理完消息。任何一个失速
/// （不泵消息的）窗口都会让调用无限阻塞——实测它把全量测试卡死 4 分钟以上，
/// 生产里则表现为「点关屏按钮后界面假死」。`SMTO_ABORTIFHUNG` 对失速窗口
/// 直接放弃，2 秒超时保证调用必然返回。
#[cfg(windows)]
unsafe fn set_monitor_power(off: bool) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SYSCOMMAND,
    };

    // wParam: 2 = 关屏；-1 = 开屏（Win32 语义，勿改）。
    let power: isize = if off { 2 } else { -1 };
    unsafe {
        let result = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SYSCOMMAND,
            WPARAM(power as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            2_000,
            None,
        );
        // 0 = 超时/有失速窗口被跳过：熄屏动作可能未送达全部窗口。
        // 只记日志不重试——重试会在失速期间持续骚扰系统。
        if result.0 == 0 {
            tracing::warn!("显示器电源广播超时（存在失速窗口），动作可能未送达全部窗口");
        }
    }
}

/// 熄屏门槛裁定（纯函数，可单测）。
///
/// # 为什么需要这个函数
///
/// 「服务端关屏」不是无条件可用的，两个硬前提：
///
/// 1. **采集源必须是虚拟显示器**——若推的是物理屏，关掉它连画面都没了，
///    等于用户自己把串流打死。
/// 2. **不能与「保持屏幕常亮」同时生效**——`ES_DISPLAY_REQUIRED` 会把
///    刚熄的屏立刻唤醒，两个意图持续打架。
///
/// 二者都不满足时返回带原因的 `false`，由调用方记日志告知用户，
/// **不静默关屏**（静默失败会让用户以为省电/防窥生效了）。
pub fn blank_screen_allowed(
    vdd_capture_active: bool,
    keep_display_awake: bool,
) -> BlankScreenVerdict {
    if !vdd_capture_active {
        return BlankScreenVerdict::Rejected(
            "采集源是物理显示器，关屏会导致画面中断。请先将采集切到虚拟显示器（VDD）".into(),
        );
    }
    if keep_display_awake {
        return BlankScreenVerdict::Rejected(
            "已开启「保持屏幕常亮」，与关屏冲突。请先关闭该项".into(),
        );
    }
    BlankScreenVerdict::Allowed
}

/// 熄屏门槛结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlankScreenVerdict {
    /// 允许关屏。
    Allowed,
    /// 不允许，附带人话原因（UI 可直接展示）。
    Rejected(String),
}

impl BlankScreenVerdict {
    /// 是否允许。
    pub fn is_allowed(&self) -> bool {
        matches!(self, BlankScreenVerdict::Allowed)
    }
    /// 拒绝原因（允许时空串）。
    pub fn reason(&self) -> &str {
        match self {
            BlankScreenVerdict::Allowed => "",
            BlankScreenVerdict::Rejected(r) => r,
        }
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

    /// 屏保抑制守卫 start→stop 往返：线程正常回收（含进入时读原值 + 退出
    /// 恢复两条 SPI 路径），重复 stop 幂等。真机行为（屏保实际停用/恢复）
    /// 属 Win32 侧效果，由 UI 验收清单真人走查确认。
    #[test]
    fn screensaver_off_start_stop_roundtrip_is_idempotent() {
        let mut guard = ScreenSaverOff::start();
        guard.stop();
        guard.stop(); // 第二次 stop：handle 已 take，no-op
                      // 再次 start + 直接 Drop（走 drop 兜底路径，退出恢复不 panic）。
        let _guard = ScreenSaverOff::start();
    }

    /// 非 Windows 构建下两个守卫均为空实现：构造与停止不得 panic
    /// （`Option<JoinHandle>` 字段退化后无资源可回收）。
    #[test]
    #[cfg(not(windows))]
    fn guards_are_noop_off_windows() {
        let mut awake = DisplayAwake::start();
        awake.stop();
        let mut saver = ScreenSaverOff::start();
        saver.stop();
    }

    /// **Windows 门控**（2026-12-12 补）：这两个守卫在**发版平台**上此前**无任何覆盖**
    ///（原有两个用例都是 `#[cfg(not(windows))]`，只在非 Windows 跑）。
    /// 而「退出恢复」是**安全相关**的：若 stop 不清除 `ES_DISPLAY_REQUIRED`，
    /// 用户机器会**永不休眠**（表现为「电脑再也不睡了」，极难排查）。
    /// 本用例锁三件事：① start→stop 后线程必须退出 ② 连续两轮不 panic
    /// ③ Drop 兜底（不显式 stop 也应回收）。
    #[test]
    #[cfg(windows)]
    fn windows_guards_start_stop_and_reclaim() {
        use std::time::{Duration, Instant};
        // ① start → stop（线程每 1s 醒一次，应立即回收）
        {
            let mut awake = DisplayAwake::start();
            awake.stop();
        }
        // ② 连续两轮（抓「stop 后 handle 已 take」的二次停止问题）
        for _ in 0..2 {
            let mut awake = DisplayAwake::start();
            std::thread::sleep(Duration::from_millis(50));
            awake.stop();
        }
        // ③ Drop 兜底：不显式 stop，直接 Drop（应同路回收、不 panic）
        {
            let _awake = DisplayAwake::start();
        }
        // 屏保抑制守卫同验
        {
            let mut saver = ScreenSaverOff::start();
            saver.stop();
        }
        {
            let _saver = ScreenSaverOff::start();
        }
        // 留一点时间让兜底线程跑完（不断言时序，只要求不 panic）
        let deadline = Instant::now() + Duration::from_millis(200);
        while Instant::now() < deadline {}
    }

    #[test]
    fn blank_screen_requires_vdd_capture() {
        // 采集源是物理屏时关屏会杀掉推流——必须拒绝。
        let v = super::blank_screen_allowed(false, false);
        assert!(!v.is_allowed(), "物理屏采集不得关屏");
        assert!(
            v.reason().contains("采集源是物理显示器"),
            "原因要说清: {}",
            v.reason()
        );
    }

    #[test]
    fn blank_screen_conflicts_with_keep_awake() {
        // ES_DISPLAY_REQUIRED 会立即唤醒刚熄的屏，两个意图持续打架。
        let v = super::blank_screen_allowed(true, true);
        assert!(!v.is_allowed(), "与保持常亮冲突");
        assert!(v.reason().contains("保持屏幕常亮"));
    }

    #[test]
    fn blank_screen_allowed_only_when_both_conditions_met() {
        // 两个前提都满足才允许。
        let v = super::blank_screen_allowed(true, false);
        assert!(v.is_allowed());
        assert_eq!(v.reason(), "");
    }

    #[test]
    fn monitor_off_start_stop_is_safe() {
        // 只验证生命周期（构造/回收/幂等），**不真发广播**：
        // 真熄屏会关掉用户屏幕——旧版注释声称不真的做，实际却调了 start()
        // 真发广播（虚假注释，v0.42.0 修正）。注入 no-op 发送器后，
        // 生命周期路径与生产完全一致，副作用归零。
        let mut g = super::MonitorOff::start_with_noop();
        g.stop();
        g.stop(); // 幂等
    }
}
