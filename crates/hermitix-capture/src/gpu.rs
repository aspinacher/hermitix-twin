//! D3D11 VideoProcessor GPU 转换（M2-T03，Sunshine/GameStream 同款原理）。
//!
//! DXGI 桌面纹理是 BGRA 全分辨率；本模块用 D3D11 **VideoProcessor 硬件单元**
//! 在 GPU 上一次完成：缩放（任意目标尺寸）+ 色彩空间转换（BGRA→NV12），
//! 输出 NV12 GPU 纹理直送 MF 硬件编码器（纹理 sample 输入）。
//!
//! 全程零 CPU 像素处理（DXGI DuplicateOutput 只归还 GPU texture pointer），
//! 这是串流 Host 的性能命脉：实测 DXGI 桌面复制 ~4ms/帧，而 CPU resize
//! ~96ms/帧，VideoProcessor 缩放单帧 <1ms。
//!
//! 输出纹理按 4 环池管理：同步 MFT 可能在 ProcessOutput 前沿用上一帧的
//! surface sample，单纹理复用有踩踏风险——Sunshine 同样用纹理池。
//! `readback_nv12` 提供 GPU→CPU 回读（正确性验证 / 软件编码器中间层路径）。
//!
//! 降级链：VideoProcessor 不可用 → 上层回退 staging+Map CPU 路径。

use hermitix_core::{HermitixError, Result};
use windows::{
    core::Interface,
    Win32::Foundation::RECT,
    Win32::Graphics::Direct3D11::{
        ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, ID3D11VideoContext,
        ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
        ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
        ID3D11VideoProcessorOutputView, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE,
        D3D11_MAP_READ, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
        D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
        D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
    },
    Win32::Graphics::Dxgi::Common::{
        DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020,
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_P010,
        DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_RATIONAL,
    },
};

/// VP 源矩形：必须覆盖整个输入纹理。
/// 防回归（v0.3.4 现场根因）：`RECT{0,0,0,0}` 在 D3D11 VideoProcessor
/// 语义里是**空矩形**（right<=left / bottom<=top），Blt 对该流一像素都不
/// 渲染，输出整帧被填充为 VP 背景色（整数常量）——表现为「Tier2 编码链 +
/// 本机预览全纯色，而原始桌面帧正常、纯色质检（读原始 BGRA）不失明」。
pub fn full_source_rect(in_w: u32, in_h: u32) -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: in_w as i32,
        bottom: in_h as i32,
    }
}

/// SDR 输入纹理（BGRA，DXGI 桌面合成格式）。
const INPUT_FORMAT_SDR: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;
/// SDR 输出（NV12，MF H.264 编码器的原生输入）。
const OUTPUT_FORMAT_SDR: DXGI_FORMAT = DXGI_FORMAT_NV12;
/// HDR（R1 v0.7）输入纹理：桌面 HDR 模式下 DuplicateOutput1 交付的
/// R10G10B10A2_UNORM（10bit RGB，PQ 传递函数 + BT.2020 隐含）。
const INPUT_FORMAT_HDR: DXGI_FORMAT = DXGI_FORMAT_R10G10B10A2_UNORM;
/// HDR 输出：P010（10bit 4:2:0，MF HEVC Main10 编码器的原生输入）。
const OUTPUT_FORMAT_HDR: DXGI_FORMAT = DXGI_FORMAT_P010;

/// DXGI_FORMAT 别名（windows 0.58 Common 模块的 newtype）。
#[allow(non_camel_case_types)]
type DXGI_FORMAT = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// 输出纹理环池大小：同步 MFT 路径下最多在途 1 帧，4 环足够隔离编码器持有期。
const RING_N: usize = 4;

/// GPU 转换器：桌面纹理 → 缩放 → 编码器输入纹理（NV12 / P010）。
pub struct GpuConverter {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    /// 直接设备/上下文（纹理创建、CopyResource、Map 用）。
    raw_device: ID3D11Device,
    raw_context: ID3D11DeviceContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    /// 输出纹理环池（每个纹理配套一个 VP 输出视图，逐帧轮转）。
    outputs: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    /// 下一帧写入的环槽。
    ring: usize,
    /// 最近一次 Blt 的环槽（readback 读这一槽）。
    last_written: usize,
    /// 输出纹理 staging 纹理（回读用；尺寸变化重建）。
    readback: Option<(ID3D11Texture2D, u32, u32)>,
    /// HDR 管线（R1 v0.7）：输入 R10G10B10A2 → 输出 P010 + VP PQ/BT.2020
    /// 色彩空间配置；false = SDR（输入 BGRA → 输出 NV12）。
    hdr: bool,
    /// 输入尺寸（桌面纹理）：源矩形必须显式给全图——D3D11 语义里
    /// RECT{0,0,0,0} 是**空矩形**（left==right），VideoProcessorBlt 对该流
    /// 一个像素都不渲染，输出被 VP 背景色填充（整数常量，v0.3.4 现场实证：
    /// Tier2 链全纯色均值恒 216.5，而原始桌面帧正常——客户端/预览全纯色
    /// 而纯色质检（读原始 BGRA）不失明的根因）。
    in_w: u32,
    in_h: u32,
    out_w: u32,
    out_h: u32,
}

impl GpuConverter {
    /// 创建转换器；`out_w/out_h` 为串流目标分辨率（如 1280x720）。
    /// `hdr` = HDR 管线（R1 v0.7）：输入 R10G10B10A2（PQ RGB）→ 输出 P010，
    /// VideoProcessor 色彩空间配置为「输入 RGB_FULL_G2084_P2020 / 输出
    /// YCBCR_STUDIO_G2084_P2020（limited range，编码器期望）」；任一格式
    /// 不支持或色彩空间设置失败即 Err（上层回退 SDR 管线）。
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        hdr: bool,
    ) -> Result<Self> {
        let (input_format, output_format) = if hdr {
            (INPUT_FORMAT_HDR, OUTPUT_FORMAT_HDR)
        } else {
            (INPUT_FORMAT_SDR, OUTPUT_FORMAT_SDR)
        };
        unsafe {
            let vdevice: ID3D11VideoDevice = device
                .cast()
                .map_err(|e| HermitixError::Media(format!("获取 ID3D11VideoDevice 失败: {e}")))?;
            let vcontext: ID3D11VideoContext = context
                .cast()
                .map_err(|e| HermitixError::Media(format!("获取 ID3D11VideoContext 失败: {e}")))?;
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                InputWidth: in_w,
                InputHeight: in_h,
                OutputFrameRate: DXGI_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                OutputWidth: out_w,
                OutputHeight: out_h,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let enumerator = vdevice
                .CreateVideoProcessorEnumerator(&content)
                .map_err(|e| HermitixError::Media(format!("视频处理器枚举失败: {e}")))?;
            // 格式支持校验（CheckVideoProcessorFormat 返回 support flags，非零 = 支持）。
            let in_ok = enumerator
                .CheckVideoProcessorFormat(input_format)
                .map_err(|e| HermitixError::Media(format!("查询输入格式支持失败: {e}")))?;
            let out_ok = enumerator
                .CheckVideoProcessorFormat(output_format)
                .map_err(|e| HermitixError::Media(format!("查询输出格式支持失败: {e}")))?;
            if in_ok == 0 || out_ok == 0 {
                let pair = if hdr {
                    "R10G10B10A2→P010"
                } else {
                    "BGRA→NV12"
                };
                return Err(HermitixError::Media(format!(
                    "视频处理器不支持 {pair}（设备过于古老？）"
                )));
            }
            let processor = vdevice
                .CreateVideoProcessor(&enumerator, 0)
                .map_err(|e| HermitixError::Media(format!("创建视频处理器失败: {e}")))?;
            // HDR 色彩空间（R1 v0.7）：VP 默认走 BT.601/709 的 8bit YUV 语义，
            // 不解释 PQ/BT.2020——必须在 Blt 前显式配置输入（RGB 全范围 PQ
            // BT.2020）与输出（BT.2020 PQ limited range，编码器期望）。
            if hdr {
                let vcontext1: ID3D11VideoContext1 = vcontext.cast().map_err(|e| {
                    HermitixError::Media(format!("获取 ID3D11VideoContext1 失败: {e}"))
                })?;
                // windows 0.58 色彩空间设置为 void 返回（D3D11 语义：无效
                // 颜色空间值被忽略而非报错），此处用枚举常量保证取值合法。
                vcontext1.VideoProcessorSetStreamColorSpace1(
                    Some(&processor),
                    0,
                    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
                );
                vcontext1.VideoProcessorSetOutputColorSpace1(
                    Some(&processor),
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020,
                );
            }
            // 环池：RING_N 个输出纹理 + 各自输出视图（一次创建，逐帧轮转）。
            let mut outputs = Vec::with_capacity(RING_N);
            for _ in 0..RING_N {
                let tex = make_output_tex(device, out_w, out_h, output_format)?;
                let mut out_view: Option<ID3D11VideoProcessorOutputView> = None;
                let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                vdevice
                    .CreateVideoProcessorOutputView(
                        &tex,
                        &enumerator,
                        std::ptr::addr_of!(out_desc),
                        Some(&mut out_view),
                    )
                    .map_err(|e| HermitixError::Media(format!("输出视图创建失败: {e}")))?;
                let view = out_view.ok_or_else(|| HermitixError::Media("输出视图为空".into()))?;
                outputs.push((tex, view));
            }
            Ok(Self {
                device: vdevice,
                context: vcontext,
                raw_device: device.clone(),
                raw_context: context.clone(),
                enumerator,
                processor,
                outputs,
                ring: 0,
                last_written: 0,
                readback: None,
                hdr,
                in_w,
                in_h,
                out_w,
                out_h,
            })
        }
    }

    /// 转换一帧：`src` 为 DXGI 桌面纹理（BGRA 全分辨率）。
    /// 返回输出 NV12 纹理引用（直送 MF 编码器；环池保证编码器持引用时安全）。
    pub fn convert(&mut self, src: &ID3D11Texture2D) -> Result<&ID3D11Texture2D> {
        let slot = self.ring;
        self.ring = (self.ring + 1) % RING_N;
        self.last_written = slot;
        unsafe {
            let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut in_view: Option<ID3D11VideoProcessorInputView> = None;
            self.device
                .CreateVideoProcessorInputView(
                    src,
                    &self.enumerator,
                    std::ptr::addr_of!(in_desc),
                    Some(&mut in_view),
                )
                .map_err(|e| HermitixError::Media(format!("输入视图创建失败: {e}")))?;
            let in_view = in_view.ok_or_else(|| HermitixError::Media("输入视图为空".into()))?;
            // 流描述：源全图 → 目标全图（缩放由 VideoProcessor 硬件完成）。
            let streams = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(in_view.clone())),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            }];
            // 源矩形：全输入（0,0,in_w,in_h）。注意不能用 RECT{0,0,0,0}——
            // D3D11 语义里零宽高是空矩形，Blt 对该流不渲染，输出整帧是
            // VP 背景色（v0.3.4 修复：曾导致 Tier2/预览全链纯色）。
            let src_rect = full_source_rect(self.in_w, self.in_h);
            self.context.VideoProcessorSetStreamSourceRect(
                &self.processor,
                0,
                windows::Win32::Foundation::BOOL(1),
                Some(&src_rect),
            );
            // 目标矩形：全输出纹理。
            let dst_rect = RECT {
                left: 0,
                top: 0,
                right: self.out_w as i32,
                bottom: self.out_h as i32,
            };
            self.context.VideoProcessorSetStreamDestRect(
                &self.processor,
                0,
                windows::Win32::Foundation::BOOL(1),
                Some(&dst_rect),
            );
            // Blt 到本帧轮转的输出纹理 + 视图。
            let (_, out_view) = &self.outputs[slot];
            self.context
                .VideoProcessorBlt(&self.processor, out_view, 0, &streams)
                .map_err(|e| HermitixError::Media(format!("VideoProcessorBlt 失败: {e}")))?;
            Ok(&self.outputs[slot].0)
        }
    }

    /// 回读最近一次转换的输出纹理 → CPU 字节（Tier2 编码中间层路径）。
    /// SDR = NV12 布局（Y: w*h + UV: w*h/2）；HDR = P010 布局（16bit 采样：
    /// Y: 2*w*h + UV: 2*w*h/2 = 3*w*h）。返回 (字节, pitch)。
    ///
    /// 用途：① 正确性验证；② 编码器非 D3D-aware 时喂 CPU 样本的中间层路径
    ///   （缩放/色彩转换仍全在 GPU，回读量比 BGRA 小 2/3，且省掉 CPU 上
    ///   96ms 的 resize）。
    pub fn readback_nv12(&mut self) -> Result<(Vec<u8>, u32)> {
        let (rw, rh) = self
            .readback
            .as_ref()
            .map(|(_, w, h)| (*w, *h))
            .unwrap_or((0, 0));
        let output_format = if self.hdr {
            OUTPUT_FORMAT_HDR
        } else {
            OUTPUT_FORMAT_SDR
        };
        if rw != self.out_w || rh != self.out_h {
            let tex = unsafe {
                make_output_staging(&self.raw_device, self.out_w, self.out_h, output_format)
            }?;
            self.readback = Some((tex, self.out_w, self.out_h));
        }
        let staging = &self.readback.as_ref().unwrap().0;
        let src = &self.outputs[self.last_written].0;
        unsafe {
            // GPU→CPU：CopyResource 到 staging，再 Map 读行数据。
            self.raw_context.CopyResource(staging, src);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.raw_context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|e| HermitixError::Media(format!("输出 staging Map 失败: {e}")))?;
            let base = mapped.pData as *const u8;
            let pitch = mapped.RowPitch as usize;
            let w = self.out_w as usize;
            let h = self.out_h as usize;
            // P010：每采样 16bit；NV12：8bit。UV 行宽同 Y 行宽（P010 交错 U/V）。
            let sample_bytes = if self.hdr { 2 } else { 1 };
            let y_bytes = w * sample_bytes;
            let total = w * h * 3 / 2 * sample_bytes;
            let mut out = vec![0u8; total];
            // Y 平面：h 行，每行 y_bytes 字节（RowPitch 去对齐填充）。
            for y in 0..h {
                std::ptr::copy_nonoverlapping(
                    base.add(y * pitch),
                    out.as_mut_ptr().add(y * y_bytes),
                    y_bytes,
                );
            }
            // UV 平面：h/2 行，每行 y_bytes 字节（NV12: w/2 对 U/V；P010:
            // w/2 对 16bit U/V），跟在 Y 平面之后。
            for r in 0..h / 2 {
                std::ptr::copy_nonoverlapping(
                    base.add(h * pitch + r * pitch),
                    out.as_mut_ptr().add(h * y_bytes + r * y_bytes),
                    y_bytes,
                );
            }
            self.raw_context.Unmap(staging, 0);
            Ok((out, pitch as u32))
        }
    }

    /// 输出纹理尺寸。
    pub fn size(&self) -> (u32, u32) {
        (self.out_w, self.out_h)
    }
}

/// 创建输出纹理（编码器输入 / VP 输出环池槽位；NV12 或 P010）。
unsafe fn make_output_tex(
    device: &ID3D11Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
) -> Result<ID3D11Texture2D> {
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_FLAG, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_FLAG(32).0 as u32, // RENDER_TARGET（VP 输出视图必需）
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex: Option<ID3D11Texture2D> = None;
    device
        .CreateTexture2D(&desc, None, Some(&mut tex))
        .map_err(|e| HermitixError::Media(format!("输出纹理创建失败: {e}")))?;
    tex.ok_or_else(|| HermitixError::Media("输出纹理为空".into()))
}

/// 创建输出纹理 staging 纹理（CPU 可读回读；NV12 或 P010）。
unsafe fn make_output_staging(
    device: &ID3D11Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
) -> Result<ID3D11Texture2D> {
    use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING};
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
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
        .map_err(|e| HermitixError::Media(format!("输出 staging 创建失败: {e}")))?;
    tex.ok_or_else(|| HermitixError::Media("输出 staging 为空".into()))
}

/// 防回归：源矩形必须是非空全图矩形。
///
/// v0.3.4 现场根因——`VideoProcessorSetStreamSourceRect` 收到
/// `RECT{0,0,0,0}` 时 D3D11 语义为**空矩形**（right<=left / bottom<=top），
/// VideoProcessorBlt 对该流一像素不渲染，输出整帧被 VP 背景色填充（整数常量，
/// 实测 BGRA 均值恒 216.5）——客户端纯色 + 本机预览纯色，而原始桌面帧正常、
/// 只读原始 BGRA 的纯色质检完全失明。本测试锁死该形状。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_source_rect_covers_input() {
        let r = full_source_rect(1280, 800);
        assert_eq!(r.left, 0);
        assert_eq!(r.top, 0);
        assert_eq!(r.right, 1280);
        assert_eq!(r.bottom, 800);
    }

    #[test]
    /// 反例：源矩形永不为空（right<=left / bottom<=top 时 Blt 不渲染 → 黑屏）。
    /// 反例：源矩形永不为空（right<=left / bottom<=top 时 Blt 不渲染 → 黑屏）。
    fn full_source_rect_is_never_empty() {
        // D3D11 语义：right<=left 或 bottom<=top 即空矩形，Blt 不渲染。
        for (w, h) in [(1u32, 1u32), (640, 360), (1920, 1080), (3840, 2160)] {
            let r = full_source_rect(w, h);
            assert!(
                r.right > r.left,
                "源矩形水平为空（w={w}）：left={} right={}",
                r.left,
                r.right
            );
            assert!(
                r.bottom > r.top,
                "源矩形垂直为空（h={h}）：top={} bottom={}",
                r.top,
                r.bottom
            );
            assert_eq!((r.right - r.left) as u32, w);
            assert_eq!((r.bottom - r.top) as u32, h);
        }
    }

    #[test]
    fn zero_sized_rect_is_what_caused_the_incident() {
        // 事故形状存档：确认历史裸字面量确实是空矩形（供未来读者对照）。
        let bad = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        assert!(!(bad.right > bad.left && bad.bottom > bad.top));
    }
}
