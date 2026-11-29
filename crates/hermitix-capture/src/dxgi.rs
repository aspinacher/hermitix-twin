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

use hermitix_core::{HermitixError, Result};
use windows::{
    Win32::Foundation::HMODULE,
    Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_FLAG, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
        D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
        ID3D11DeviceContext, ID3D11Texture2D,
    },
    Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
    Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_ACCESS_LOST,
        DXGI_ERROR_NOT_FOUND, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter,
        IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication,
        IDXGIResource,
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
            adapters.push(GpuAdapterInfo {
                index,
                name: String::from_utf16_lossy(&desc.Description)
                    .trim_end_matches('\0')
                    .to_string(),
                dedicated_video_memory: desc.DedicatedVideoMemory as u64,
                has_desktop_output,
                owns_primary_output,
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
/// 1. 用户所选存在且有桌面输出 → 首选之，并附其余候选（硬失败时按序改试）；
/// 2. 用户所选不存在或无桌面输出 → 自动切「主屏所属适配器」，给出切换原因；
/// 3. 全都无桌面输出（远程会话怪相）→ 保持用户所选/0，让上层照常失败
///    回退 CPU——不谎报修复。
pub fn gpu_adapter_plan(adapters: &[GpuAdapterInfo], requested: u32) -> GpuAdapterPlan {
    let mut candidates: Vec<u32> = Vec::new();
    let mut switched_from = None;
    let mut switch_reason = None;
    let requested_usable = adapters
        .iter()
        .any(|a| a.index == requested && a.has_desktop_output);
    let primary = adapters
        .iter()
        .find(|a| a.has_desktop_output && a.owns_primary_output)
        .map(|a| a.index)
        .or_else(|| {
            adapters
                .iter()
                .find(|a| a.has_desktop_output)
                .map(|a| a.index)
        });
    if requested_usable {
        candidates.push(requested);
    } else if let Some(p) = primary {
        candidates.push(p);
        switched_from = Some(requested);
        let exists = adapters.iter().any(|a| a.index == requested);
        switch_reason = Some(if exists {
            format!("所选显卡 #{requested} 没有已附加桌面的输出（虚拟显示驱动常见形态），无法桌面复制")
        } else {
            format!("所选显卡 #{requested} 不在当前枚举列表中")
        });
    } else if adapters.iter().any(|a| a.index == requested) {
        // 没有任何适配器有桌面输出：保持用户所选，照常失败由上层回退。
        candidates.push(requested);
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

/// DXGI 桌面复制捕获器（Windows only）。
pub struct DxgiCapturer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    /// staging 纹理尺寸（跟随桌面变化重建）。
    tex_w: u32,
    tex_h: u32,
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
        Self::new_with_adapter_output(adapter_index, 0)
    }

    /// 使用指定 DXGI 适配器 + 输出索引初始化桌面复制捕获。
    /// `output_index` 与 `hermitix_capture::enumerate_monitors` 的索引语义一致
    /// （单显卡多屏时直接对应；多显卡时以该适配器内输出为准，失败由上层回退 CPU 路径）。
    pub fn new_with_adapter_output(adapter_index: u32, output_index: u32) -> Result<Self> {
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
            let duplication: IDXGIOutputDuplication = output1
                .DuplicateOutput(&device)
                .map_err(|e| {
                    HermitixError::Capture(format!(
                        "适配器 {adapter_index} 输出 {output_index} 的 DuplicateOutput 失败: {e}"
                    ))
                })?;
            let staging = make_staging(&device, w, h)?;
            Ok(Self {
                device,
                context,
                duplication,
                staging,
                tex_w: w,
                tex_h: h,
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
            // 桌面尺寸变化（分辨率切换）：duplication.GetDesc 实时报告 ModeDesc。
            let dupl_desc = self.duplication.GetDesc();
            if dupl_desc.ModeDesc.Width != self.tex_w || dupl_desc.ModeDesc.Height != self.tex_h {
                self.staging = make_staging(
                    &self.device,
                    dupl_desc.ModeDesc.Width,
                    dupl_desc.ModeDesc.Height,
                )?;
                self.tex_w = dupl_desc.ModeDesc.Width;
                self.tex_h = dupl_desc.ModeDesc.Height;
            }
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

/// 创建 BGRA 系统内存 staging 纹理（CPU 可读）。
unsafe fn make_staging(device: &ID3D11Device, w: u32, h: u32) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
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
        GpuAdapterInfo {
            index,
            name: format!("GPU-{index}"),
            dedicated_video_memory: 4 << 30,
            has_desktop_output: has_output,
            owns_primary_output: primary,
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
}
