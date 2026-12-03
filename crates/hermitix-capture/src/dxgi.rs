//! Windows DXGI Desktop Duplication 捕获（M2-T03）。
//!
//! 替代 `screenshots` crate 的 GDI（BitBlt/StretchBlt）路径——GDI 在高分辨率
//! 桌面复制上实测 ~350ms/帧，无法满足 30fps。DXGI DuplicateOutput + staging
//! texture + Map 是 Windows 上唯一 GPU 级桌面复制路径。
//!
//! 平台限制（DXGI 规范）：
//! - 桌面分辨率变化/全屏独占应用切换/安全桌面（UAC）时 AcquireNextFrame 超时或
//!   返回访问丢失 → 本模块以错误退出，由上层回退到 GDI 捕获器。
//! - 只复制主显示器的合成桌面（多屏拼接虚拟桌面）。
//!
//! 帧格式：GPU 合成桌面即 B8G8R8A8_UNORM（与 gdk MemoryTexture 的 B8g8r8a8 一致）。
//! HDR（R1 v0.7）：`IDXGIOutput5::DuplicateOutput1` 以格式表
//! `[R10G10B10A2_UNORM, B8G8R8A8_UNORM]` 协商——桌面处于 HDR 模式时 DXGI
//! 交付 R10G10B10A2（PQ+BT.2020 10bit），否则交付 BGRA；staging 与实际
//! 桌面纹理格式跟随（`capture_bgra` 内按帧重建）。

use hermitix_core::{HermitixError, Result};
use windows::{
    Win32::Foundation::HMODULE,
    Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_FLAG, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
        D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
        ID3D11DeviceContext, ID3D11Texture2D,
    },
    Win32::Graphics::Dxgi::Common::{
        DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_SAMPLE_DESC,
    },
    Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_ACCESS_LOST,
        DXGI_ERROR_NOT_FOUND, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter,
        IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIOutput1, IDXGIOutput5, IDXGIOutput6,
        IDXGIOutputDuplication, IDXGIResource,
    },
    core::Interface,
};

/// D3D11 SDK 版本（windows 0.58 未导出该常量）。
const D3D11_SDK_VERSION: u32 = 7;

/// 帧超时（毫秒）：>0 表示等待一帧到达的上限。
const FRAME_TIMEOUT_MS: u32 = 100;

/// DXGI 适配器信息。
#[derive(Debug, Clone)]
pub struct GpuAdapterInfo {
    /// 适配器在 DXGI 枚举中的索引。
    pub index: u32,
    /// 适配器名称。
    pub name: String,
    /// 专用显存大小（字节）。
    pub dedicated_video_memory: u64,
    /// 是否有「已附加到桌面」的输出：纯渲染节点/断连独显/未激活的 IDD
    /// 虚拟显示驱动没有桌面输出，不可能产出桌面帧（命中即推流纯色）。
    pub has_desktop_output: bool,
    /// 是否持有包含桌面原点 (0,0) 的输出——即主显示器所在适配器。
    pub owns_primary_output: bool,
    /// 是否疑似虚拟显示驱动（按适配器名称启发式）。
    /// 远控软件（向日葵/AweSun、ToDesk、TeamViewer、spacedesk 等）安装的 IDD
    /// 虚拟显示驱动**不带 SOFTWARE 标志**混进硬件列表，且激活后也有
    /// AttachedToDesktop 输出——v0.3.2 的输出级探测拦不住它。典型症状：
    /// DuplicateOutput 成功、帧正常到达但**全部纯色且不报错**（无错误码失效）。
    pub is_virtual_suspect: bool,
}

/// 虚拟显示驱动名称启发式（纯函数，单测覆盖）：命中 = 该适配器不该被选为
/// 桌面复制源。覆盖主流远控/虚拟显示器厂商标识（大小写不敏感）：
/// IddBox、（通用 IDD 驱动名含 "idd"）、ToDesk、向日葵/Oray/AweSun/ Sunlogin、
/// Parsec、spacedesk、Hyperspace、USB 显示器中间件（usbmmidd）等。
pub fn looks_like_virtual_display_driver(name: &str) -> bool {
    let lower = name.to_lowercase();
    const MARKS: [&str; 15] = [
        "iddbox",
        "idd", // Generic IDD driver names, e.g. "IDD Multi-Monitor Driver Device 1"
        "virtual display",
        "虚拟显示",
        "oray",
        "awesun",
        "sunlogin",
        "parsec",
        "spacedesk",
        "hyperspace",
        "usbmmidd",
        "remote display",
        "tdd", // ToDesk
        "sldisplay", // Sunlogin/Herol
        "mttvdd",
    ];
    MARKS.iter().any(|m| lower.contains(m))
}

/// 枚举硬件 DXGI 适配器，跳过 WARP 等软件适配器。
pub fn enumerate_adapters() -> Vec<GpuAdapterInfo> {
    unsafe {
        let factory: IDXGIFactory1 = match CreateDXGIFactory1() {
            Ok(factory) => factory,
            Err(_) => return Vec::new(),
        };
        let mut adapters = Vec::new();
        for index in 0..u32::MAX {
            let adapter = match factory.EnumAdapters1(index) {
                Ok(adapter) => adapter,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(_) => continue,
            };
            let desc = match adapter.GetDesc1() {
                Ok(desc) => desc,
                Err(_) => continue,
            };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            // 输出级探测：枚举该适配器全部输出，判定桌面附加与主屏归属。
            // IDD 虚拟显示驱动（向日葵/ToDesk 等远控安装）不带 SOFTWARE 标志、
            // 会混进本列表；未激活时无输出、激活时只有虚拟桌面输出——
            // 两种状态都不该被选为桌面复制源（命中症状：帧正常到达但是纯色）。
            let mut has_desktop_output = false;
            let mut owns_primary_output = false;
            for output_index in 0..u32::MAX {
                let output = match adapter.EnumOutputs(output_index) {
                    Ok(output) => output,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(_) => continue,
                };
                let Ok(odesc) = output.GetDesc() else {
                    continue;
                };
                if !odesc.AttachedToDesktop.as_bool() {
                    continue;
                }
                has_desktop_output = true;
                let rc = odesc.DesktopCoordinates;
                // 主显示器 = 桌面虚拟坐标包含原点 (0,0) 的输出。
                if rc.left <= 0 && rc.top <= 0 && rc.right > 0 && rc.bottom > 0 {
                    owns_primary_output = true;
                }
            }
            let name = String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_string();
            adapters.push(GpuAdapterInfo {
                index,
                name: name.clone(),
                dedicated_video_memory: desc.DedicatedVideoMemory as u64,
                has_desktop_output,
                owns_primary_output,
                is_virtual_suspect: looks_like_virtual_display_driver(&name),
            });
        }
        adapters
    }
}

/// GPU 适配器裁决结果（纯函数 `gpu_adapter_plan` 输出）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuAdapterPlan {
    /// 有序候选适配器索引：首选项初始化硬失败（DuplicateOutput 不支持等）
    /// 时由上层按序改试，全部失败才回退 CPU。
    pub candidates: Vec<u32>,
    /// 用户所选项被自动替换时的原值（None = 首选即用户所选）。
    pub switched_from: Option<u32>,
    /// 自动切换原因（供 UI 状态栏/日志播报；None = 未切换）。
    pub switch_reason: Option<String>,
}

/// GPU 适配器裁决（纯函数，单测覆盖——判定逻辑不依赖真实 DXGI 环境）：
/// 1. 用户所选存在、有桌面输出且**不是虚拟显示驱动嫌疑**（真实可用源）
///    → 首选之，并附其余候选（硬失败时按序改试）；
/// 2. 用户所选是虚拟显示驱动嫌疑（向日葵 IDD 等）或无桌面输出或不在列表
///    → 自动切「主屏所属且非虚拟嫌疑」的适配器，给出切换原因；
/// 3. 全部候选都不可信（全无输出/全是虚拟嫌疑）→ 保持用户所选/已有行为，
///    让上层照常失败回退 CPU——不谎报修复。
pub fn gpu_adapter_plan(adapters: &[GpuAdapterInfo], requested: u32) -> GpuAdapterPlan {
    let mut candidates: Vec<u32> = Vec::new();
    let mut switched_from = None;
    let mut switch_reason = None;
    let requested_info = adapters.iter().find(|a| a.index == requested);
    let requested_trusted = requested_info
        .is_some_and(|a| a.has_desktop_output && !a.is_virtual_suspect);
    let best = adapters
        .iter()
        .find(|a| a.has_desktop_output && !a.is_virtual_suspect && a.owns_primary_output)
        .or_else(|| {
            adapters
                .iter()
                .find(|a| a.has_desktop_output && !a.is_virtual_suspect)
        })
        .map(|a| a.index);
    if requested_trusted {
        candidates.push(requested);
    } else if let Some(p) = best {
        candidates.push(p);
        switched_from = Some(requested);
        switch_reason = Some(match requested_info {
            Some(a) if a.is_virtual_suspect => format!(
                "所选显卡 #{requested}（{}）疑似虚拟显示驱动（向日葵/ToDesk 等远控安装的 IDD 虚拟显示器，DXGI 会回传纯色画面），已自动改用显卡 #{p}",
                a.name
            ),
            Some(_) => format!(
                "所选显卡 #{requested} 没有已附加桌面的输出（虚拟显示驱动常见形态），无法桌面复制"
            ),
            None => format!("所选显卡 #{requested} 不在当前枚举列表中"),
        });
    } else if requested_info.is_some() {
        // 没有任何可信适配器：保持用户所选，照常失败由上层回退。
        candidates.push(requested);
    } else if let Some(first_with_output) =
        adapters.iter().find(|a| a.has_desktop_output).map(|a| a.index)
    {
        // 仅有虚拟嫌疑适配器有输出：仍把它交给上层硬失败改试链，明确播报。
        candidates.push(first_with_output);
        switched_from = Some(requested);
        switch_reason = Some(format!(
            "所选显卡 #{requested} 不在当前枚举列表中（当前仅有疑似虚拟显示驱动的适配器有桌面输出）"
        ));
    } else {
        candidates.push(0);
    }
    for a in adapters {
        if !candidates.contains(&a.index) {
            candidates.push(a.index);
        }
    }
    if candidates.is_empty() {
        candidates.push(0);
    }
    GpuAdapterPlan {
        candidates,
        switched_from,
        switch_reason,
    }
}

/// 判定 DXGI 色域值是否为 HDR10 桌面（纯函数，单测覆盖）：仅
/// `DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`（RGB 全范围 + SMPTE ST.2084
/// PQ 传递函数 + BT.2020 原色，枚举值 12）代表 Windows「HDR 显示」处于开启。
pub fn is_hdr10_color_space(value: i32) -> bool {
    value == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020.0
}

/// 单输出 HDR 判定：cast IDXGIOutput6 → GetDesc1().ColorSpace。
/// cast 或描述获取任一失败一律 false——保守按 SDR 处理，绝不中断推流。
fn output_hdr(output: &IDXGIOutput) -> bool {
    unsafe {
        let Ok(output6) = output.cast::<IDXGIOutput6>() else {
            return false;
        };
        match output6.GetDesc1() {
            Ok(desc1) => is_hdr10_color_space(desc1.ColorSpace.0),
            Err(_) => false,
        }
    }
}

/// 探测指定 DXGI（适配器，输出）的桌面是否处于 HDR 模式（R1 P1）。
/// GPU 管线用：运行时持有实际生效的 adapter/output 索引（自动切换后可能
/// 与设置不同），按实值探测。任何失败一律 false。
pub fn output_hdr_active(adapter_index: u32, output_index: u32) -> bool {
    unsafe {
        let factory: IDXGIFactory1 = match CreateDXGIFactory1() {
            Ok(f) => f,
            Err(_) => return false,
        };
        let Ok(adapter) = factory.EnumAdapters1(adapter_index) else {
            return false;
        };
        let Ok(output) = adapter.EnumOutputs(output_index) else {
            return false;
        };
        output_hdr(&output)
    }
}

/// HDR 桌面峰值亮度（尼特）：desc1.MaxLuminance（mastering display 上限）。
/// 0（未配置/驱动未上报）或任何失败 = None——调用方按未知处理，
/// 不猜默认值（反硬编码：峰值亮度是显示器物理属性，只能实测或没有）。
pub fn output_hdr_max_luminance(adapter_index: u32, output_index: u32) -> Option<u32> {
    unsafe {
        let factory: IDXGIFactory1 = match CreateDXGIFactory1() {
            Ok(f) => f,
            Err(_) => return None,
        };
        let Ok(adapter) = factory.EnumAdapters1(adapter_index) else {
            return None;
        };
        let Ok(output) = adapter.EnumOutputs(output_index) else {
            return None;
        };
        let Ok(output6) = output.cast::<IDXGIOutput6>() else {
            return None;
        };
        let Ok(desc1) = output6.GetDesc1() else {
            return None;
        };
        let nits = desc1.MaxLuminance.round();
        if nits.is_finite() && nits >= 100.0 {
            Some(nits as u32)
        } else {
            None
        }
    }
}

/// 按显示器索引探测桌面 HDR（R1 P1；索引语义与 `enumerate_monitors` 一致：
/// 跨适配器收集已附加桌面的输出按序对应，越界回退最后一块——与
/// `Capturer::new_for` 的回退语义相同）。CPU 路径用：无精确 DXGI 映射时
/// 仍能给出显式状态。任何失败一律 false（保守 SDR）。
pub fn monitor_hdr_active(monitor_index: u32) -> bool {
    unsafe {
        let factory: IDXGIFactory1 = match CreateDXGIFactory1() {
            Ok(f) => f,
            Err(_) => return false,
        };
        let mut attached: Vec<IDXGIOutput> = Vec::new();
        for a in 0..u32::MAX {
            let adapter = match factory.EnumAdapters1(a) {
                Ok(adapter) => adapter,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(_) => continue,
            };
            let desc = match adapter.GetDesc1() {
                Ok(desc) => desc,
                Err(_) => continue,
            };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            for o in 0..u32::MAX {
                match adapter.EnumOutputs(o) {
                    Ok(output) => {
                        let Ok(odesc) = output.GetDesc() else {
                            continue;
                        };
                        if odesc.AttachedToDesktop.as_bool() {
                            attached.push(output);
                        }
                    }
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(_) => continue,
                }
            }
        }
        if attached.is_empty() {
            return false;
        }
        let index = (monitor_index as usize).min(attached.len() - 1);
        output_hdr(&attached[index])
    }
}

/// DXGI 桌面复制捕获器（Windows only）。
pub struct DxgiCapturer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    /// staging 纹理尺寸（跟随桌面变化重建）。
    tex_w: u32,
    tex_h: u32,
    /// staging 纹理像素格式（跟随实际桌面纹理格式重建：HDR 桌面为
    /// R10G10B10A2_UNORM，SDR 为 B8G8R8A8_UNORM）。
    staging_format: DXGI_FORMAT,
    /// 最近一帧桌面纹理的像素格式（None = 从未取到帧）。
    last_frame_format: Option<DXGI_FORMAT>,
    /// 上一帧指针内容是否已处理（ReleaseFrame 幂等保护）。
    frame_held: bool,
}

impl DxgiCapturer {
    /// 初始化：默认适配器（索引 0）第一个输出 + DuplicateOutput + staging texture。
    pub fn new() -> Result<Self> {
        Self::new_with_adapter(0)
    }

    /// 使用指定 DXGI 适配器初始化桌面复制捕获（取该适配器第一个输出）。
    pub fn new_with_adapter(adapter_index: u32) -> Result<Self> {
        Self::new_with_adapter_output(adapter_index, 0, false)
    }

    /// 使用指定 DXGI 适配器 + 输出索引初始化桌面复制捕获。
    /// `output_index` 与 `hermitix_capture::enumerate_monitors` 的索引语义一致
    /// （单显卡多屏时直接对应；多显卡时以该适配器内输出为准，失败由上层回退 CPU 路径）。
    /// `hdr` = HDR 管线（R1 v0.7）：请求 `DuplicateOutput1` 格式表
    /// `[R10G10B10A2_UNORM, B8G8R8A8_UNORM]`，桌面处于 HDR 模式时交付 10bit
    /// PQ 纹理；DuplicateOutput1 不可用/失败则回落普通 `DuplicateOutput`
    /// （恒 BGRA，上层按实际帧格式感知）。
    pub fn new_with_adapter_output(
        adapter_index: u32,
        output_index: u32,
        hdr: bool,
    ) -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(|e| {
                HermitixError::Capture(format!("创建适配器 {adapter_index} 的 DXGI 工厂失败: {e}"))
            })?;
            let adapter: IDXGIAdapter1 = factory.EnumAdapters1(adapter_index).map_err(|e| {
                HermitixError::Capture(format!("枚举适配器 {adapter_index} 失败: {e}"))
            })?;
            let base_adapter: IDXGIAdapter = adapter.cast().map_err(|e| {
                HermitixError::Capture(format!(
                    "转换适配器 {adapter_index} 为 IDXGIAdapter 失败: {e}"
                ))
            })?;
            let device: ID3D11Device = {
                let mut dev: Option<ID3D11Device> = None;
                let mut ctx: Option<ID3D11DeviceContext> = None;
                let mut level = windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL::default();
                D3D11CreateDevice(
                    Some(&base_adapter),
                    windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
                    None::<&HMODULE>,
                    D3D11_CREATE_DEVICE_FLAG(0),
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut dev),
                    Some(&mut level),
                    Some(&mut ctx),
                )
                .map_err(|e| {
                    HermitixError::Capture(format!(
                        "适配器 {adapter_index} 的 D3D11 设备创建失败: {e}"
                    ))
                })?;
                dev.ok_or_else(|| {
                    HermitixError::Capture(format!("适配器 {adapter_index} 的 D3D11 设备为空"))
                })?
            };
            let context = device.GetImmediateContext().map_err(|e| {
                HermitixError::Capture(format!(
                    "获取适配器 {adapter_index} 的 D3D11 上下文失败: {e}"
                ))
            })?;
            let output: IDXGIOutput = adapter
                .EnumOutputs(output_index)
                .map_err(|e| {
                    HermitixError::Capture(format!(
                        "枚举适配器 {adapter_index} 的输出 {output_index} 失败: {e}"
                    ))
                })?;
            let output1: IDXGIOutput1 = output.cast().map_err(|e| {
                HermitixError::Capture(format!(
                    "转换适配器 {adapter_index} 输出 {output_index} 的 IDXGIOutput1 失败: {e}"
                ))
            })?;
            let desc = output.GetDesc().map_err(|e| {
                HermitixError::Capture(format!(
                    "获取适配器 {adapter_index} 输出 {output_index} 的描述失败: {e}"
                ))
            })?;
            let rect = desc.DesktopCoordinates;
            let w = (rect.right - rect.left).max(1) as u32;
            let h = (rect.bottom - rect.top).max(1) as u32;
            // HDR 管线：DuplicateOutput1 带格式表（R10 优先，BGRA 兜底）；
            // 失败（老系统无 IDXGIOutput5 / 驱动不支持）回落普通 DuplicateOutput。
            let duplication: IDXGIOutputDuplication = if hdr {
                match output.cast::<IDXGIOutput5>() {
                    Ok(output5) => {
                        let formats = [
                            DXGI_FORMAT_R10G10B10A2_UNORM,
                            DXGI_FORMAT_B8G8R8A8_UNORM,
                        ];
                        let device_raw: windows::core::IUnknown =
                            device.cast().map_err(|e| {
                                HermitixError::Capture(format!(
                                    "转换适配器 {adapter_index} 的 D3D11 设备为 IUnknown 失败: {e}"
                                ))
                            })?;
                        match output5.DuplicateOutput1(Some(&device_raw), 0, &formats) {
                            Ok(d) => d,
                            Err(e) => {
                                tracing::warn!(
                                    "HDR 桌面复制（DuplicateOutput1）失败，回落普通 DuplicateOutput: {e}"
                                );
                                output1.DuplicateOutput(&device).map_err(|e| {
                                    HermitixError::Capture(format!(
                                        "适配器 {adapter_index} 输出 {output_index} 的 DuplicateOutput 失败: {e}"
                                    ))
                                })?
                            }
                        }
                    }
                    Err(e) => {
                        tracing::warn!(
                            "输出不支持 IDXGIOutput5（{e}），HDR 管线回落普通 DuplicateOutput"
                        );
                        output1.DuplicateOutput(&device).map_err(|e| {
                            HermitixError::Capture(format!(
                                "适配器 {adapter_index} 输出 {output_index} 的 DuplicateOutput 失败: {e}"
                            ))
                        })?
                    }
                }
            } else {
                output1.DuplicateOutput(&device).map_err(|e| {
                    HermitixError::Capture(format!(
                        "适配器 {adapter_index} 输出 {output_index} 的 DuplicateOutput 失败: {e}"
                    ))
                })?
            };
            let staging = make_staging(&device, w, h, DXGI_FORMAT_B8G8R8A8_UNORM)?;
            Ok(Self {
                device,
                context,
                duplication,
                staging,
                tex_w: w,
                tex_h: h,
                staging_format: DXGI_FORMAT_B8G8R8A8_UNORM,
                last_frame_format: None,
                frame_held: false,
            })
        }
    }

    /// 当前桌面尺寸（像素）。
    pub fn size(&self) -> (u32, u32) {
        (self.tex_w, self.tex_h)
    }

    /// 复制会话实时输出尺寸（读 duplication ModeDesc；分辨率切换后可感知，
    /// 用于 GPU 管线判断是否需要重建转换器）。
    pub fn current_size(&mut self) -> (u32, u32) {
        unsafe {
            let desc = self.duplication.GetDesc();
            (desc.ModeDesc.Width, desc.ModeDesc.Height)
        }
    }

    /// 最近一帧桌面纹理的像素格式（capture/frame_texture 成功后刷新；
    /// 无帧（超时）保持上一次——桌面完全静止时格式信息不丢）。
    pub fn last_frame_format(&self) -> Option<DXGI_FORMAT> {
        self.last_frame_format
    }

    /// 最近一帧是否为 HDR R10G10B10A2 格式。
    pub fn last_frame_is_hdr(&self) -> bool {
        self.last_frame_format
            .is_some_and(|f| f == DXGI_FORMAT_R10G10B10A2_UNORM)
    }

    /// 是否已知最近一帧格式（None = 从未取到帧）。
    pub fn last_frame_format_known(&self) -> bool {
        self.last_frame_format.is_some()
    }

    /// D3D11 设备句柄（供 GPU 转换器/编码器共享）。
    pub fn d3d_device(&self) -> &ID3D11Device {
        &self.device
    }

    /// D3D11 上下文句柄。
    pub fn d3d_context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    /// 取一帧的 **GPU 桌面纹理**（零 CPU 回读；DXGI DuplicateOutput 原生输出）。
    ///
    /// 生命周期约束：返回的纹理仅在 `release_frame()` 之前有效。GPU 管线
    /// （VideoProcessor Blt → NV12）必须先于 release_frame 执行完毕。
    pub fn frame_texture(&mut self) -> Result<Option<ID3D11Texture2D>> {
        let resource = unsafe {
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource: Option<IDXGIResource> = None;
            match self.duplication.AcquireNextFrame(
                FRAME_TIMEOUT_MS,
                &mut frame_info,
                &mut resource,
            ) {
                Ok(()) => {}
                Err(e) => {
                    let code = e.code();
                    if code == DXGI_ERROR_WAIT_TIMEOUT {
                        return Ok(None);
                    }
                    if code == DXGI_ERROR_ACCESS_LOST {
                        return Err(HermitixError::Capture(
                            "DXGI 访问丢失（分辨率变化/安全桌面），需重建会话".into(),
                        ));
                    }
                    return Err(HermitixError::Capture(format!(
                        "AcquireNextFrame 失败: {e}"
                    )));
                }
            }
            self.frame_held = true;
            resource.ok_or_else(|| HermitixError::Capture("AcquireNextFrame 资源为空".into()))?
        };
        let tex: ID3D11Texture2D = resource
            .cast()
            .map_err(|e| HermitixError::Capture(format!("桌面纹理转换失败: {e}")))?;
        // 记录帧格式（HDR 开关切换感知用；帧无格式查询开销——GetDesc 免调用）。
        let tex: ID3D11Texture2D = {
            self.last_frame_format = Some(desktop_texture_format(&tex));
            tex
        };
        Ok(Some(tex))
    }

    /// 捕获一帧并输出 BGRA8 原始字节（Optional 缩放由上层 image crate 完成）。
    ///
    /// 返回 None = 超时未到新帧（桌面静止；调用方应重试或复用上一帧）。
    pub fn capture_bgra(&mut self) -> Result<Option<Vec<u8>>> {
        let bytes = unsafe {
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource: Option<IDXGIResource> = None;
            match self.duplication.AcquireNextFrame(
                FRAME_TIMEOUT_MS,
                &mut frame_info,
                &mut resource,
            ) {
                Ok(()) => {}
                Err(e) => {
                    let code = e.code();
                    if code == DXGI_ERROR_WAIT_TIMEOUT {
                        return Ok(None); // 无新帧（桌面静止）
                    }
                    if code == DXGI_ERROR_ACCESS_LOST {
                        return Err(HermitixError::Capture(
                            "DXGI 访问丢失（分辨率变化/安全桌面），需重建会话".into(),
                        ));
                    }
                    return Err(HermitixError::Capture(format!(
                        "AcquireNextFrame 失败: {e}"
                    )));
                }
            }
            self.frame_held = true;
            let resource = resource
                .ok_or_else(|| HermitixError::Capture("AcquireNextFrame 资源为空".into()))?;
            let desktop: ID3D11Texture2D = resource
                .cast()
                .map_err(|e| HermitixError::Capture(format!("桌面纹理转换失败: {e}")))?;
            // 桌面尺寸/格式变化（分辨率切换、HDR 开关）：duplication.GetDesc
            // 实时报告 ModeDesc，桌面纹理格式从纹理描述读（HDR 桌面=R10G10B10A2）。
            let dupl_desc = self.duplication.GetDesc();
            let frame_format = desktop_texture_format(&desktop);
            if dupl_desc.ModeDesc.Width != self.tex_w
                || dupl_desc.ModeDesc.Height != self.tex_h
                || frame_format != self.staging_format
            {
                self.staging = make_staging(
                    &self.device,
                    dupl_desc.ModeDesc.Width,
                    dupl_desc.ModeDesc.Height,
                    frame_format,
                )?;
                self.tex_w = dupl_desc.ModeDesc.Width;
                self.tex_h = dupl_desc.ModeDesc.Height;
                self.staging_format = frame_format;
            }
            self.last_frame_format = Some(frame_format);
            self.context
                .CopySubresourceRegion(&self.staging, 0, 0, 0, 0, &desktop, 0, None);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|e| HermitixError::Capture(format!("Map staging 失败: {e}")))?;
            // 拷贝：staging 行距（RowPitch）可能含对齐填充，仅取有效像素。
            let row_bytes = (self.tex_w * 4) as usize;
            let src = mapped.pData as *const u8;
            let mut out = vec![0u8; row_bytes * self.tex_h as usize];
            for y in 0..self.tex_h as usize {
                std::ptr::copy_nonoverlapping(
                    src.add(y * mapped.RowPitch as usize),
                    out.as_mut_ptr().add(y * row_bytes),
                    row_bytes,
                );
            }
            self.context.Unmap(&self.staging, 0);
            out
        };
        Ok(Some(bytes))
    }

    /// 释放当前帧（每次 AcquireNextFrame 后必须调用一次）。
    pub fn release_frame(&mut self) {
        if self.frame_held {
            unsafe {
                let _ = self.duplication.ReleaseFrame();
            }
            self.frame_held = false;
        }
    }
}

impl Drop for DxgiCapturer {
    fn drop(&mut self) {
        // COM 对象按字段逆序释放，无需显式操作。
    }
}

/// 桌面纹理的实际像素格式（每帧都可能不同：HDR 桌面 = R10G10B10A2_UNORM，
/// SDR 桌面 = B8G8R8A8_UNORM；DuplicateOutput1 格式表协商的结果只能从
/// 帧纹理描述读）。GPU 管线据此决定转换器输入格式与编码链（R1 v0.7）。
pub fn desktop_texture_format(tex: &ID3D11Texture2D) -> DXGI_FORMAT {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { tex.GetDesc(&mut desc) };
    desc.Format
}

/// HDR 管线期望的桌面纹理格式：DuplicateOutput1 格式表 R10 优先协商结果；
/// SDR 管线恒 BGRA。帧循环用它与实际帧格式比对——不一致（HDR 开关被切换）
/// 即整管重建重协商编码链。
pub fn expected_desktop_format(hdr: bool) -> DXGI_FORMAT {
    if hdr {
        DXGI_FORMAT_R10G10B10A2_UNORM
    } else {
        DXGI_FORMAT_B8G8R8A8_UNORM
    }
}

/// 创建 BGRA/R10G10B10A2 系统内存 staging 纹理（CPU 可读；两种格式均 4 字节/像素，
/// 回读行宽公式一致，仅像素编码不同）。
unsafe fn make_staging(
    device: &ID3D11Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut tex: Option<ID3D11Texture2D> = None;
    device
        .CreateTexture2D(&desc, None, Some(&mut tex))
        .map_err(|e| HermitixError::Capture(format!("staging 纹理创建失败: {e}")))?;
    tex.ok_or_else(|| HermitixError::Capture("staging 纹理为空".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(index: u32, has_output: bool, primary: bool) -> GpuAdapterInfo {
        adapter_with_name(index, &format!("GPU-{index}"), has_output, primary)
    }

    fn adapter_with_name(
        index: u32,
        name: &str,
        has_output: bool,
        primary: bool,
    ) -> GpuAdapterInfo {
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
        let list = vec![adapter_with_name(0, "IDD Multi-Monitor Driver Device 1", true, false)];
        let plan = gpu_adapter_plan(&list, 0);
        assert_eq!(plan.candidates[0], 0);
        assert_eq!(plan.switched_from, None);
        assert_eq!(plan.switch_reason, None);
    }

    #[test]
    fn virtual_driver_name_heuristics() {
        assert!(looks_like_virtual_display_driver("IDD Multi-Monitor Driver Device 1"));
        assert!(looks_like_virtual_display_driver("iddbox driver device 1"));
        assert!(looks_like_virtual_display_driver("Parsec Virtual Display Driver"));
        assert!(looks_like_virtual_display_driver("ToDesk TDDisplay Driver"));
        assert!(looks_like_virtual_display_driver("Spacedesk Virtual Display Adapter"));
        assert!(looks_like_virtual_display_driver("Oray IDD Driver"));
        assert!(!looks_like_virtual_display_driver("NVIDIA GeForce RTX 4060"));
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
}
