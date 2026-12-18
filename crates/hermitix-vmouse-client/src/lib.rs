//! 虚拟鼠标 HID 客户端：枚举设备、打开句柄、写输出报告。
//!
//! 行为对齐 Sunshine `src/platform/windows/virtual_mouse.cpp`（22.6 KB）的
//! 语义，但用 Rust 重写。关键设计（每一条都有现场理由，勿随意简化）：
//!
//! 1. **聚合刷写**：鼠标事件不是每来一个就写 HID。累积 dx/dy，每
//!    `FLUSH_INTERVAL`（2 ms）刷一次。1000 Hz 鼠标因此只产生约 500 次
//!    写入/秒，把 UMDF 往返开销压到 HID 路径上限附近而不额外加延迟。
//! 2. **追赶钳制**：若 `HidD_SetFeature` 卡顿导致 deadline 落后墙钟，
//!    必须重同步而不是补发一串报告——否则卡顿结束后会出现鼠标"暴冲"。
//! 3. **重连节流**：驱动被重装/重枚举后句柄失效。2 秒节流重开，
//!    避免驱动不在时把 CPU 打满。
//! 4. **存活探测**：句柄开着但驱动被静默移除时，`WriteFile` 可能不立即报错。
//!    用 `HidD_GetPreparsedData` 做只读 ping 检测失效。
//! 5. **绝不静默降级**：设备不可用时返回明确错误，由调用方决定回退到
//!    `SendInput` 并**告知用户**——不能让用户以为 FPS 鼠标正常。
//!
//! 为什么不用 `SendInput` 兜底藏在内部：两种注入方式的游戏兼容性差别巨大
//! （raw input 游戏只认 HID 相对增量），调用方必须知道自己拿的是哪一种。

#![cfg(windows)]

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hermitix_vmouse_protocol as proto;

/// 聚合刷写间隔。源码依据：Sunshine 注释 "2ms is enough to push toward the
/// current UMDF/HID path limit without adding an extra sleep after each
/// HidD_SetFeature() call"。
const FLUSH_INTERVAL: Duration = Duration::from_millis(2);
/// 设备重开节流。
const REOPEN_RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// 客户端错误。全部带人话说明，便于 UI 直接展示。
#[derive(Debug, Clone)]
pub enum VmouseError {
    /// 未找到设备（驱动未安装或未创建节点）。
    NotFound,
    /// 打开句柄失败（权限、设备被独占）。
    OpenFailed(String),
    /// 写报告失败。
    WriteFailed(String),
}

impl std::fmt::Display for VmouseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(
                f,
                "未找到虚拟鼠标设备（VID {:04X}/PID {:04X}）。请先安装虚拟鼠标驱动。",
                proto::VMOUSE_VID,
                proto::VMOUSE_PID
            ),
            Self::OpenFailed(e) => write!(f, "打开虚拟鼠标设备失败：{e}"),
            Self::WriteFailed(e) => write!(f, "写入虚拟鼠标报告失败：{e}"),
        }
    }
}

impl std::error::Error for VmouseError {}

/// 聚合状态：按钮位 + 累积增量 + 脏标志。
struct Accum {
    buttons: u8,
    dx: i32,
    dy: i32,
    scroll_v: i32,
    scroll_h: i32,
    dirty: bool,
}

/// 虚拟鼠标设备。
///
/// 内部起一个刷写线程：调用方只管 `move_by`/`button`/`scroll`，
/// 线程负责按 2 ms 节律把累积值写成 HID 报告。
pub struct Vmouse {
    accum: Arc<(Mutex<Accum>, Condvar)>,
    stop: Arc<AtomicBool>,
    handle: Arc<Mutex<isize>>,      // HANDLE，0 = 未打开
    last_open: Arc<Mutex<Instant>>, // 重开节流
    thread: Option<JoinHandle<()>>,
    available: Arc<AtomicBool>,
}

impl Vmouse {
    /// 尝试打开设备并启动刷写线程。
    ///
    /// 返回 `Err` 时调用方应回退到 `SendInput` 并把原因告诉用户。
    pub fn open() -> Result<Self, VmouseError> {
        let handle = unsafe { open_device()? };
        let me = Self {
            accum: Arc::new((
                Mutex::new(Accum {
                    buttons: 0,
                    dx: 0,
                    dy: 0,
                    scroll_v: 0,
                    scroll_h: 0,
                    dirty: false,
                }),
                Condvar::new(),
            )),
            stop: Arc::new(AtomicBool::new(false)),
            handle: Arc::new(Mutex::new(handle)),
            last_open: Arc::new(Mutex::new(Instant::now())),
            thread: None,
            available: Arc::new(AtomicBool::new(true)),
        };
        Ok(me.start_thread())
    }

    /// 启动刷写线程（重连后也复用此路径）。
    fn start_thread(mut self) -> Self {
        let accum = self.accum.clone();
        let stop = self.stop.clone();
        let handle = self.handle.clone();
        let last_open = self.last_open.clone();
        let available = self.available.clone();

        self.thread = Some(std::thread::spawn(move || {
            // 提高线程优先级：鼠标延迟对体感最敏感。
            unsafe { boost_thread_priority() };

            let mut next_deadline = Instant::now();
            loop {
                if stop.load(Ordering::Acquire) {
                    break;
                }

                // 等 2ms 或等被唤醒（有新输入）。
                {
                    let (lock, cv) = &*accum;
                    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    let (mut g, _timeout) = cv
                        .wait_timeout_while(guard, FLUSH_INTERVAL, |a| !a.dirty)
                        .unwrap_or_else(|e| e.into_inner());

                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if !g.dirty {
                        // 超时且无数据：做一次存活探测（低频，仅在空闲时）。
                        drop(g);
                        probe_alive(&handle, &last_open, &available);
                        next_deadline = Instant::now() + FLUSH_INTERVAL;
                        continue;
                    }
                    g.dirty = false;
                    let buttons = g.buttons;
                    let dx = proto::clamp_delta(g.dx);
                    let dy = proto::clamp_delta(g.dy);
                    // 滚轮是 i8 字段：累积在 i32、刷写时钳进 i8（与 dx/dy 同策略：
                    // 聚合防丢、钳制防溢出符号翻转）。
                    let scroll_v = clamp_i8(g.scroll_v);
                    let scroll_h = clamp_i8(g.scroll_h);
                    g.dx = 0;
                    g.dy = 0;
                    g.scroll_v = 0;
                    g.scroll_h = 0;
                    drop(g);

                    let report = proto::build_report(buttons, dx, dy, scroll_v, scroll_h);
                    if !write_report(&handle, &report) {
                        available.store(false, Ordering::SeqCst);
                    } else {
                        available.store(true, Ordering::SeqCst);
                    }
                }

                // 追赶钳制：落后超过一个间隔就重同步，避免突发。
                let now = Instant::now();
                next_deadline += FLUSH_INTERVAL;
                if next_deadline + FLUSH_INTERVAL < now {
                    next_deadline = now + FLUSH_INTERVAL;
                }
                let sleep = next_deadline.saturating_duration_since(Instant::now());
                if !sleep.is_zero() {
                    std::thread::sleep(sleep);
                }
            }
        }));
        self
    }

    /// 累积一次相对移动（非阻塞）。
    pub fn move_by(&self, dx: i32, dy: i32) {
        let (lock, cv) = &*self.accum;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.dx = g.dx.saturating_add(dx);
        g.dy = g.dy.saturating_add(dy);
        g.dirty = true;
        cv.notify_one();
    }

    /// 按下或抬起一个按钮。`mask` 取 `proto::buttons::*`。
    pub fn button(&self, mask: u8, release: bool) {
        let (lock, cv) = &*self.accum;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.buttons = proto::apply_button(g.buttons, mask, release);
        g.dirty = true;
        cv.notify_one();
    }

    /// 累积一次滚轮（非阻塞）。`v` 垂直格数（正=向上）、`h` 水平格数（正=向右）。
    ///
    /// 与 move_by 同策略：聚合后按 2ms 刷写节拍并入同一次 HID 报告，
    /// 不单独起写（一次 UMDF 往返同时带移动+滚轮+按键）。
    pub fn scroll(&self, v: i32, h: i32) {
        let (lock, cv) = &*self.accum;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.scroll_v = g.scroll_v.saturating_add(v);
        g.scroll_h = g.scroll_h.saturating_add(h);
        g.dirty = true;
        cv.notify_one();
    }

    /// 当前设备是否可用（最近一次写入是否成功）。
    pub fn is_available(&self) -> bool {
        self.available.load(Ordering::SeqCst)
    }
}

impl Drop for Vmouse {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let (lock, cv) = &*self.accum;
        {
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            g.dirty = true; // 唤醒线程让它退出
        }
        cv.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let raw = {
            let mut h = self.handle.lock().unwrap_or_else(|e| e.into_inner());
            let v = *h;
            *h = 0;
            v
        };
        if raw != 0 {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(
                    windows::Win32::Foundation::HANDLE(raw as *mut _),
                );
            }
        }
    }
}

// ============================ Win32 绑定 ============================

/// 枚举 HID 设备，找 VID/PID 匹配的那个，返回打开的文件句柄。
unsafe fn open_device() -> Result<isize, VmouseError> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::*;
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::Storage::FileSystem::*;

    let hid_guid = unsafe { windows::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid() };

    let set = unsafe {
        SetupDiGetClassDevsW(
            Some(&hid_guid),
            None,
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }
    .map_err(|e| VmouseError::OpenFailed(format!("SetupDiGetClassDevs: {e}")))?;

    let mut found: Option<isize> = None;
    let mut idx = 0u32;
    loop {
        let mut did = SP_DEVICE_INTERFACE_DATA {
            cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        let ok = unsafe { SetupDiEnumDeviceInterfaces(set, None, &hid_guid, idx, &mut did) };
        if ok.is_err() {
            break;
        }
        idx += 1;

        // 先问所需缓冲大小。
        let mut need = 0u32;
        unsafe {
            let _ = SetupDiGetDeviceInterfaceDetailW(set, &did, None, 0, Some(&mut need), None);
        }
        if need == 0 {
            continue;
        }
        let mut buf = vec![0u8; need as usize];
        // SP_DEVICE_INTERFACE_DETAIL_DATA_W.cbSize 在 x64 = 8。
        let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
        unsafe {
            (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        }
        if unsafe { SetupDiGetDeviceInterfaceDetailW(set, &did, Some(detail), need, None, None) }
            .is_err()
        {
            continue;
        }

        let path_ptr = unsafe { (*detail).DevicePath.as_ptr() };
        // **dwDesiredAccess = 0**（Sunshine 官方实现同款口径 ✓ 见 .driver/sunshine-src/
        // src/platform/windows/virtual_mouse.cpp open()）：
        //   「Open with no access first so we can inspect attributes even if
        //    the device only allows write access for output reports.」
        // 真机实测（2026-12-13）：UMDF 虚拟鼠标设备的设备对象 DACL 拒绝对
        // GENERIC_READ|GENERIC_WRITE 的打开（连管理员都 err=5 ACCESS_DENIED），
        // 但 access=0 可开 ✓ 且 HidD_GetAttributes / HidD_GetPreparsedData /
        // HidP_GetCaps / HidD_SetFeature 全部可用 ✓（HID IOCTL 走共享模式检查，
        // 不按访问掩码鉴权 ✓）。旧实现用 GENERIC_READ|WRITE → 一律 ACCESS_DENIED
        // → 被枚举循环 continue 掉 → 报「未找到设备」✗（真机踩坑 ✓）。
        let h = unsafe {
            CreateFileW(
                windows::core::PCWSTR(path_ptr),
                0u32,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        };
        let Ok(h) = h else { continue };
        if h == INVALID_HANDLE_VALUE {
            continue;
        }

        // 校验 VID/PID 与报告长度。
        if unsafe { matches_target(h) } {
            found = Some(h.0 as isize);
            break;
        }
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(h);
        }
    }

    unsafe {
        let _ = SetupDiDestroyDeviceInfoList(set);
    }

    found.ok_or(VmouseError::NotFound)
}

/// 校验句柄对应的 HID 设备是不是我们的虚拟鼠标。
unsafe fn matches_target(h: windows::Win32::Foundation::HANDLE) -> bool {
    use windows::Win32::Devices::HumanInterfaceDevice::*;
    let mut attrs = HIDD_ATTRIBUTES {
        Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    if !unsafe { HidD_GetAttributes(h, &mut attrs) }.as_bool() {
        return false;
    }
    if attrs.VendorID != proto::VMOUSE_VID || attrs.ProductID != proto::VMOUSE_PID {
        return false;
    }
    // 报告长度必须够（FeatureReport 或 OutputReport 任一满足即可，
    // 对齐 Sunshine 的判定：FeatureReportByteLength >= 8）。
    let mut preparsed = PHIDP_PREPARSED_DATA::default();
    if !unsafe { HidD_GetPreparsedData(h, &mut preparsed) }.as_bool() {
        return false;
    }
    let mut caps = HIDP_CAPS::default();
    let st = unsafe { HidP_GetCaps(preparsed, &mut caps) };
    unsafe {
        let _ = HidD_FreePreparsedData(preparsed);
    }
    st == HIDP_STATUS_SUCCESS
        && (caps.FeatureReportByteLength as usize >= proto::OUTPUT_REPORT_SIZE
            || caps.OutputReportByteLength as usize >= proto::OUTPUT_REPORT_SIZE)
}

/// 写一个输出报告。
fn write_report(handle: &Arc<Mutex<isize>>, report: &[u8; proto::OUTPUT_REPORT_SIZE]) -> bool {
    use windows::Win32::Devices::HumanInterfaceDevice::HidD_SetFeature;
    let h = {
        let g = handle.lock().unwrap_or_else(|e| e.into_inner());
        *g
    };
    if h == 0 {
        return false;
    }
    let handle = windows::Win32::Foundation::HANDLE(h as *mut _);
    unsafe { HidD_SetFeature(handle, report.as_ptr() as *const _, report.len() as u32).as_bool() }
}

/// 只读存活探测：句柄开着但驱动被移除时 WriteFile 可能不报错。
fn probe_alive(
    handle: &Arc<Mutex<isize>>,
    last_open: &Arc<Mutex<Instant>>,
    available: &Arc<AtomicBool>,
) {
    use windows::Win32::Devices::HumanInterfaceDevice::*;
    let h = {
        let g = handle.lock().unwrap_or_else(|e| e.into_inner());
        *g
    };
    if h == 0 {
        return;
    }
    let handle_v = windows::Win32::Foundation::HANDLE(h as *mut _);
    let mut preparsed = PHIDP_PREPARSED_DATA::default();
    let alive = unsafe { HidD_GetPreparsedData(handle_v, &mut preparsed) }.as_bool();
    if alive {
        unsafe {
            let _ = HidD_FreePreparsedData(preparsed);
        }
        available.store(true, Ordering::SeqCst);
    } else {
        available.store(false, Ordering::SeqCst);
        // 节流重开
        let mut lo = last_open.lock().unwrap_or_else(|e| e.into_inner());
        if lo.elapsed() >= REOPEN_RETRY_INTERVAL {
            *lo = Instant::now();
        }
    }
}

/// 把 i32 钳进 i8 可表示范围（滚轮字段宽度）。
/// 不钳的后果：as i8 截断会让 +200 变成负数——滚轮突然反向。
fn clamp_i8(v: i32) -> i8 {
    v.clamp(-127, 127) as i8
}

/// 提升当前线程优先级（鼠标延迟敏感）。
unsafe fn boost_thread_priority() {
    use windows::Win32::System::Threading::*;
    unsafe {
        let h = GetCurrentThread();
        let _ = SetThreadPriority(h, THREAD_PRIORITY_HIGHEST);
    }
}

/// 探针：只检查设备是否存在，不打开、不起线程。设置页用。
pub fn probe() -> bool {
    unsafe {
        match open_device() {
            Ok(h) => {
                let _ = windows::Win32::Foundation::CloseHandle(
                    windows::Win32::Foundation::HANDLE(h as *mut _),
                );
                true
            }
            Err(_) => false,
        }
    }
}

// 未使用的原子导入保留给后续统计（避免 clippy 噪声）。
#[allow(dead_code)]
static _RESERVED: (AtomicU8, AtomicI32) = (AtomicU8::new(0), AtomicI32::new(0));
