//! ZakoVDD 虚拟显示器帧通道读取（锁屏画面的正解）。
//!
//! 背景（v0.14.0）：v0.13.0 的 `secure_desktop` 走 `OpenInputDesktop` 直抓，
//! 但**只在控制台会话且已提权**时可用；RDP 会话进程永远拿不到 Winlogon 桌面
//! （`0x80070005`，会话隔离硬边界）。虚拟显示驱动（IddCx IDD）绕开了这个边界：
//! 它在 session 0 的 WUDFHost 里接收 Windows 投递的帧，导出成**命名共享对象**，
//! 任意会话的普通权限进程都能读——这正是 Sunshine 的机制。
//!
//! 本模块只做**读取**，不改驱动、不需要管理员。数据来源两条：
//! 1. `Global\\ZakoVDD_Meta_{n}` —— 128 字节元数据（FILE_MAPPING）
//! 2. `Global\\ZakoVDD_Frame_{n}` / `_Slot_{k}` —— D3D11 共享纹理
//! 3. `Global\\ZakoVDD_FrameReady_{n}` —— 自动重置事件
//!
//! 关键实证（勿改）：
//! - `FrameCounter` 是 UINT64，**偏移 40**（8 字节对齐；朴素偏移 36 读到垃圾）
//! - `MetadataSequence` 高 16 位是**通道代际**，纹理重建时 +1；低 16 位写入
//!   序号**奇数表示正在写**。两者都必须检查，否则会读到撕裂数据或失效纹理。
//! - 尺寸以**元数据 Width/Height 为准**，不能用显示模式推断（实测显示 1600x900
//!   而纹理 800x600 属正常：Windows 给什么就是什么）。
//! - 通道消失**不等于**设备销毁：Sunshine 用 8 秒窗口 + 100ms 重试 + 扫 16 个
//!   索引扛过锁屏/用户切换。这里照抄该策略，失败返回 `Reinit` 而非直接报错。

//! ## 状态：已接线（v0.17.0 起）
//!
//! 本模块已由 `runtime::host_cpu_loop` 经 `try_vdd_frame` 接入采集管线，
//! 是「RDP/锁屏下远程仍看到主机画面」这一核心需求的唯一稳定路径。
//!
//! `#[allow(dead_code)]` 保留的原因已收窄：仅 `VddFrame` / `VddMeta` 的字段访问器
//! （`generation`/`write_seq`/`is_writing`）在本模块内被撕裂检测与代际比较使用，
//! 不被模块外引用。它们不是无人用的死代码，只是内聚在本模块的探针。
//!
//! v0.23.0 审计：原先这里写着「monitor() 只有测试在用」——**该说法不实**，
//! `monitor()` 实为零调用方（含测试），已删除。注释里不许为死代码编理由。
//! 接线记录见 `docs/研发实施/交接-双端显示与端口加密可配置-v0.14.0.md`。

#![cfg(windows)]

use crate::{tr, trf}; // R-190 ✓ 帧通道错误走词条 ✓
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS,
};
use windows::Win32::System::Threading::{
    OpenEventW, WaitForSingleObject, SYNCHRONIZATION_SYNCHRONIZE,
};

/// 元数据魔数 "ZVDF"（Zako VDD Frame）。
const MAGIC: u32 = 0x5A56_4446;
/// 元数据固定 128 字节。
const META_SIZE: usize = 128;
/// 扫描的显示器索引上限（Sunshine 的 `max_probe` 同为 16）。
const MAX_PROBE: u32 = 16;
/// 生产者发现窗口：锁屏/切换时通道会短暂消失，8 秒内持续重试。
const DISCOVERY_WINDOW: Duration = Duration::from_secs(8);
/// 重试间隔。
const RETRY_DELAY: Duration = Duration::from_millis(100);
/// 槽位上限（驱动 `VDD_FRAME_CHANNEL_MAX_SLOTS`）。
const MAX_SLOTS: u32 = 8;

/// 帧通道读取失败的两类语义。
///
/// `Reinit` 是**可恢复**的：调用方应丢弃当前通道、重新发现，而不是终止采集。
/// 这是 Sunshine `capture_e::reinit` 的等价物，也是它能扛过锁屏的关键。
#[derive(Debug)]
pub enum VddError {
    /// 通道暂时不可用（设备重建/拓扑切换/锁屏过渡）——重试即可。
    Reinit(String),
    /// 真实错误（无驱动/无权限/格式不支持）——重试无意义。
    Fatal(String),
}

impl std::fmt::Display for VddError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VddError::Reinit(m) => write!(f, "VDD 通道需重建：{m}"),
            VddError::Fatal(m) => write!(f, "VDD 通道不可用：{m}"),
        }
    }
}

impl std::error::Error for VddError {}

/// 元数据快照（只取消费端真正需要的字段）。
#[derive(Debug, Clone, Copy)]
pub struct VddMeta {
    pub width: u32,
    pub height: u32,
    pub dxgi_format: u32,
    pub frame_counter: u64,
    pub slot_index: u32,
    pub slot_count: u32,
    pub sequence: u32,
}

impl VddMeta {
    /// 通道代际（高 16 位）。变化即表示纹理已被重建，旧句柄失效。
    pub fn generation(&self) -> u16 {
        (self.sequence >> 16) as u16
    }

    /// 低 16 位写入序号；奇数表示生产者正在写，此时读到的数据可能撕裂。
    pub fn write_seq(&self) -> u16 {
        (self.sequence & 0xFFFF) as u16
    }

    /// 当前是否处于「正在写」状态。
    pub fn is_writing(&self) -> bool {
        self.write_seq() & 1 == 1
    }
}

/// 一帧 RGBA 数据 + 尺寸。
pub struct VddFrame {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub frame_counter: u64,
}

/// 打开的帧通道（元数据映射 + 纹理 + 事件）。
struct RawChannel {
    meta_map: HANDLE,
    meta_ptr: *const u8,
    event: HANDLE,
    textures: Vec<ID3D11Texture2D>,
    staging: Option<ID3D11Texture2D>,
    staging_for: (u32, u32, u32),
    generation: u16,
    last_counter: u64,
}

// 句柄与映射指针由本结构独占，跨线程移动安全（不共享可变状态）。
unsafe impl Send for RawChannel {}

impl RawChannel {
    fn open(device: &ID3D11Device, monitor: u32) -> Result<Self, VddError> {
        let meta_name = wide(&format!("Global\\ZakoVDD_Meta_{monitor}"));
        let meta_map =
            unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(meta_name.as_ptr())) }
                .map_err(|e| {
                    VddError::Reinit(trf!(
                        "vch.meta_open",
                        &[("m", &monitor.to_string()), ("e", &e.to_string())]
                    ))
                })?;
        if meta_map.is_invalid() {
            return Err(VddError::Reinit(trf!(
                "vch.meta_handle",
                &[("m", &monitor.to_string())]
            )));
        }

        let meta_ptr = unsafe { MapViewOfFile(meta_map, FILE_MAP_READ, 0, 0, META_SIZE) };
        if meta_ptr.Value.is_null() {
            unsafe {
                let _ = CloseHandle(meta_map);
            }
            return Err(VddError::Reinit(trf!(
                "vch.meta_map",
                &[("m", &monitor.to_string())]
            )));
        }
        let meta_ptr = meta_ptr.Value as *const u8;

        // 魔数校验：不是 VDD 通道就立刻放弃该索引。
        let magic = unsafe { read_u32(meta_ptr, 0) };
        if magic != MAGIC {
            unsafe {
                let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: meta_ptr as *mut _,
                });
                let _ = CloseHandle(meta_map);
            }
            return Err(VddError::Reinit(format!(
                "Meta_{monitor} 魔数不符：0x{magic:08X}"
            )));
        }

        let event_name = wide(&format!("Global\\ZakoVDD_FrameReady_{monitor}"));
        let event = unsafe {
            OpenEventW(
                SYNCHRONIZATION_SYNCHRONIZE,
                false,
                PCWSTR(event_name.as_ptr()),
            )
        }
        .map_err(|e| {
            VddError::Reinit(trf!(
                "vch.fr_open",
                &[("m", &monitor.to_string()), ("e", &e.to_string())]
            ))
        })?;

        let meta = unsafe { read_meta(meta_ptr) };
        let slots = meta.slot_count.clamp(1, MAX_SLOTS);

        let mut textures = Vec::with_capacity(slots as usize);
        for slot in 0..slots {
            let tex_name = if slot == 0 {
                format!("Global\\ZakoVDD_Frame_{monitor}")
            } else {
                format!("Global\\ZakoVDD_Frame_{monitor}_Slot_{slot}")
            };
            let wn = wide(&tex_name);
            // 纹理读取权限即可；驱动用 KEYEDMUTEX 保护，但读帧走 CopyResource 不必持锁。
            let opened: windows::core::Result<ID3D11Texture2D> = (|| unsafe {
                use windows::core::Interface as _;
                let dev1: windows::Win32::Graphics::Direct3D11::ID3D11Device1 = device.cast()?;
                dev1.OpenSharedResourceByName(
                    PCWSTR(wn.as_ptr()),
                    windows::Win32::Graphics::Dxgi::DXGI_SHARED_RESOURCE_READ.0
                        | windows::Win32::Graphics::Dxgi::DXGI_SHARED_RESOURCE_WRITE.0,
                )
            })();
            match opened {
                Ok(t) => textures.push(t),
                Err(e) => {
                    // 槽位缺失不算致命：可能驱动是单槽位变体。
                    tracing::debug!(monitor, slot, error = %e, "VDD 槽位纹理打开失败");
                }
            }
        }
        if textures.is_empty() {
            unsafe {
                let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: meta_ptr as *mut _,
                });
                let _ = CloseHandle(meta_map);
                let _ = CloseHandle(event);
            }
            return Err(VddError::Reinit(trf!(
                "vch.no_texture",
                &[("m", &monitor.to_string())]
            )));
        }

        Ok(Self {
            meta_map,
            meta_ptr,
            event,
            textures,
            staging: None,
            staging_for: (0, 0, 0),
            generation: meta.generation(),
            last_counter: 0,
        })
    }

    /// 双读校验：序列号前后一致且非写入态，才认为快照可信。
    fn stable_meta(&self) -> Option<VddMeta> {
        for _ in 0..8 {
            let a = unsafe { read_meta(self.meta_ptr) };
            if a.is_writing() {
                std::hint::spin_loop();
                continue;
            }
            let b = unsafe { read_meta(self.meta_ptr) };
            if a.sequence == b.sequence && a.width > 0 && a.height > 0 {
                return Some(a);
            }
            std::hint::spin_loop();
        }
        None
    }

    /// 取一帧。返回 `Ok(None)` = 超时无新帧（不是错误）。
    fn next_frame(
        &mut self,
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        timeout: Duration,
    ) -> Result<Option<VddFrame>, VddError> {
        let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
        let wait = unsafe { WaitForSingleObject(self.event, ms) };
        if wait == WAIT_TIMEOUT {
            return Ok(None);
        }
        if wait != WAIT_OBJECT_0 {
            return Err(VddError::Reinit(trf!(
                "vch.fr_wait",
                &[("w", &format!("{wait:?}"))]
            )));
        }

        let meta = self
            .stable_meta()
            .ok_or_else(|| VddError::Reinit("元数据持续撕裂".into()))?;

        // 代际变化 → 纹理已重建，必须重开句柄（否则读到失效资源）。
        if meta.generation() != self.generation {
            return Err(VddError::Reinit(format!(
                "通道代际 {}→{}",
                self.generation,
                meta.generation()
            )));
        }

        // 同一帧重复唤醒：跳过，避免空转。
        if meta.frame_counter == self.last_counter {
            return Ok(None);
        }

        let slot = (meta.slot_index as usize).min(self.textures.len() - 1);
        let src = &self.textures[slot];

        // staging 纹理按当前尺寸/格式懒创建，尺寸变了就重建。
        let key = (meta.width, meta.height, meta.dxgi_format);
        if self.staging.is_none() || self.staging_for != key {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: meta.width,
                Height: meta.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT(meta.dxgi_format as i32),
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging: Option<ID3D11Texture2D> = None;
            unsafe {
                device
                    .CreateTexture2D(&desc, None, Some(&mut staging))
                    .map_err(|e| {
                        VddError::Fatal(trf!("vch.staging_create", &[("e", &e.to_string())]))
                    })?;
            }
            self.staging = staging;
            self.staging_for = key;
        }
        // 不变量 unwrap → 明确错误 ✓（2026-12-12 修 ✓）：采集线程 panic = 画面直接断 ✗；
        // 而 VddError::Reinit 会走**重试路径** ✓（本文件的既有错误语义 ✓）✓。
        let Some(staging) = self.staging.as_ref() else {
            return Err(VddError::Reinit(
                "staging 纹理未就绪（不变量被破坏）".into(),
            ));
        };

        unsafe {
            ctx.CopyResource(staging, src);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|e| VddError::Reinit(trf!("vch.staging_map", &[("e", &e.to_string())])))?;

            let w = meta.width as usize;
            let h = meta.height as usize;
            let pitch = mapped.RowPitch as usize;
            let src_ptr = mapped.pData as *const u8;
            let mut rgba = vec![0u8; w * h * 4];

            // BGRA → RGBA，并强制不透明（锁屏帧无 alpha 语义，避免客户端半透明）。
            for y in 0..h {
                let row = src_ptr.add(y * pitch);
                let dst = &mut rgba[y * w * 4..(y + 1) * w * 4];
                for x in 0..w {
                    let s = row.add(x * 4);
                    dst[x * 4] = *s.add(2);
                    dst[x * 4 + 1] = *s.add(1);
                    dst[x * 4 + 2] = *s;
                    dst[x * 4 + 3] = 255;
                }
            }
            ctx.Unmap(staging, 0);

            self.last_counter = meta.frame_counter;
            Ok(Some(VddFrame {
                rgba,
                width: meta.width,
                height: meta.height,
                frame_counter: meta.frame_counter,
            }))
        }
    }

    fn close(&mut self) {
        unsafe {
            if !self.meta_ptr.is_null() {
                let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.meta_ptr as *mut _,
                });
                self.meta_ptr = std::ptr::null();
            }
            if !self.meta_map.is_invalid() {
                let _ = CloseHandle(self.meta_map);
                self.meta_map = HANDLE::default();
            }
            if !self.event.is_invalid() {
                let _ = CloseHandle(self.event);
                self.event = HANDLE::default();
            }
        }
        self.textures.clear();
        self.staging = None;
    }
}

impl Drop for RawChannel {
    fn drop(&mut self) {
        self.close();
    }
}

/// 对外通道：持有 D3D 设备与底层通道，通道失效时自动重发现。
pub struct VddChannel {
    device: Option<ID3D11Device>,
    ctx: Option<ID3D11DeviceContext>,
    channel: Option<RawChannel>,
    last_reinit: Option<Instant>,
}

impl VddChannel {
    /// 新建（不立即打开通道，首次 `next_frame` 时发现）。
    pub fn new() -> Self {
        Self {
            device: None,
            ctx: None,
            channel: None,
            last_reinit: None,
        }
    }

    /// 本机是否存在可读的 VDD 通道（不建立 D3D 设备，只探元数据）。
    pub fn probe() -> Option<u32> {
        for m in 0..MAX_PROBE {
            let name = wide(&format!("Global\\ZakoVDD_Meta_{m}"));
            let Ok(h) =
                (unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(name.as_ptr())) })
            else {
                continue;
            };
            if h.is_invalid() {
                continue;
            }
            let ptr = unsafe { MapViewOfFile(h, FILE_MAP_READ, 0, 0, META_SIZE) };
            if !ptr.Value.is_null() {
                let magic = unsafe { read_u32(ptr.Value as *const u8, 0) };
                unsafe {
                    let _ = UnmapViewOfFile(ptr);
                    let _ = CloseHandle(h);
                }
                if magic == MAGIC {
                    return Some(m);
                }
            } else {
                unsafe {
                    let _ = CloseHandle(h);
                }
            }
        }
        None
    }

    fn ensure_device(&mut self) -> Result<(), VddError> {
        if self.device.is_some() {
            return Ok(());
        }
        use windows::Win32::Graphics::Direct3D::{
            D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0,
        };
        use windows::Win32::Graphics::Direct3D11::{
            D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
        };
        let mut dev: Option<ID3D11Device> = None;
        let mut ctx: Option<ID3D11DeviceContext> = None;
        let mut level = D3D_FEATURE_LEVEL_11_0;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                Some(&mut level),
                Some(&mut ctx),
            )
            .map_err(|e| VddError::Fatal(trf!("vch.d3d11_fail", &[("e", &e.to_string())])))?;
        }
        self.device = dev;
        self.ctx = ctx;
        Ok(())
    }

    /// 在发现窗口内寻找可用通道（照抄 Sunshine 的 8s/100ms/16 索引策略）。
    fn discover(&mut self) -> Result<(), VddError> {
        // 重发现节流：避免每帧都做完整 8 秒扫描拖垮采集。
        if let Some(t) = self.last_reinit {
            if t.elapsed() < RETRY_DELAY {
                return Err(VddError::Reinit(tr!("vch.throttled")));
            }
        }
        self.ensure_device()?;
        let Some(device) = self.device.as_ref().cloned() else {
            return Err(VddError::Reinit(tr!("vch.dev_not_ready")));
        };

        let deadline = Instant::now() + DISCOVERY_WINDOW;
        loop {
            for m in 0..MAX_PROBE {
                match RawChannel::open(&device, m) {
                    Ok(ch) => {
                        tracing::info!(monitor = m, "VDD 通道已建立（RawChannel 不再自存索引：打开时已用于命名对象，建立后无人再读）");
                        self.channel = Some(ch);
                        self.last_reinit = None;
                        return Ok(());
                    }
                    Err(VddError::Reinit(_)) => continue,
                    Err(e @ VddError::Fatal(_)) => return Err(e),
                }
            }
            if Instant::now() >= deadline {
                self.last_reinit = Some(Instant::now());
                return Err(VddError::Reinit(format!(
                    "{} 秒内未发现 VDD 通道",
                    DISCOVERY_WINDOW.as_secs()
                )));
            }
            std::thread::sleep(RETRY_DELAY);
        }
    }

    /// 取一帧；`Ok(None)` = 超时（正常）。
    ///
    /// 通道失效返回 `VddError::Reinit`，调用方**不应终止采集**，下次调用会
    /// 自动重发现。这是扛过锁屏/用户切换/拓扑变更的关键语义。
    pub fn next_frame(&mut self, timeout: Duration) -> Result<Option<VddFrame>, VddError> {
        if self.channel.is_none() {
            self.discover()?;
        }
        let Some(device) = self.device.as_ref().cloned() else {
            return Err(VddError::Reinit(tr!("vch.dev_not_ready")));
        };
        let Some(ctx) = self.ctx.as_ref().cloned() else {
            return Err(VddError::Reinit(tr!("vch.ctx_not_ready")));
        };
        let ch = self.channel.as_mut().unwrap();

        match ch.next_frame(&device, &ctx, timeout) {
            Ok(v) => Ok(v),
            Err(VddError::Reinit(m)) => {
                tracing::debug!(reason = %m, "VDD 通道需重建");
                self.channel = None;
                self.last_reinit = Some(Instant::now());
                Err(VddError::Reinit(m))
            }
            Err(e) => Err(e),
        }
    }
}

impl Default for VddChannel {
    fn default() -> Self {
        Self::new()
    }
}

// ---- 元数据读取（裸指针，逐字段偏移，勿改偏移量） ---------------------------

unsafe fn read_u32(p: *const u8, off: usize) -> u32 {
    unsafe { std::ptr::read_unaligned(p.add(off) as *const u32) }
}

unsafe fn read_u64(p: *const u8, off: usize) -> u64 {
    unsafe { std::ptr::read_unaligned(p.add(off) as *const u64) }
}

unsafe fn read_meta(p: *const u8) -> VddMeta {
    VddMeta {
        width: unsafe { read_u32(p, 8) },
        height: unsafe { read_u32(p, 12) },
        dxgi_format: unsafe { read_u32(p, 16) },
        // 关键：FrameCounter 在 40（UINT64 8 字节对齐），不是 36。
        frame_counter: unsafe { read_u64(p, 40) },
        slot_count: unsafe { read_u32(p, 100) },
        slot_index: unsafe { read_u32(p, 104) },
        sequence: unsafe { read_u32(p, 108) },
    }
}

/// UTF-16 NUL 结尾宽字符串（OpenFileMappingW/OpenEventW 需要）。
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
