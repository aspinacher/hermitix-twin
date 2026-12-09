// mf 的 common 段（按规则 22 从 mf.rs 拆出；原模块级文档保持置顶）。

//! Windows Media Foundation H.264 编解码（M2-T02 平台 API 路径）。
//!
//! 编码：`MFTEnumEx` 枚举 H.264 编码器（硬件优先）→ IMFTransform
//!   （NV12 输入 / H.264 输出，低延迟属性 + GOP 关键帧间隔）。
//! 解码：枚举内置 H.264 解码器 → IMFTransform（Annex-B 输入 / NV12 输出），
//!   SPS/PPS 从首帧抽取并前置于后续输入（MF 解码器丢失参数集时需要）。
//!
//! D3D 纹理输入（M2-T03）：`enable_d3d` 建 IMFDXGIDeviceManager +
//!   `MFT_MESSAGE_SET_D3D_MANAGER` 注入编码器，`encode_texture` 用
//!   `MFCreateVideoSampleFromSurface` 把 GPU NV12 纹理直接喂编码器——
//! 全程零 CPU 像素拷贝（Sunshine/GameStream 同款原理）。编码器非 D3D-aware
//!   （如软件 H.264 编码器）时 texture_ready=false，上层改用 NV12 回读
//!   （encode_nv12）或纯 CPU 路径。
//!
//! 说明：MF 只在 Windows 上可用；其他平台 H.264 编解码属 M2-T03+ 范围
//! （FFmpeg/GStreamer 接入），当前自动回退 JPEG 软编路径。
//!
//! 已知简化：标量 RGB↔NV12（性能债，后续 SSE/AVX——GPU 纹理路径不经此路）；
//! GOP 默认约 1 秒关键帧（v0.4.2：0 秒=每帧 IDR 是旧默认，见
//! DEFAULT_KEYFRAME_INTERL；`set_keyframe_interval` 可调）。

pub(crate) use hermitix_core::{HermitixError, MediaKind, Result};
pub(crate) use std::mem::ManuallyDrop;
pub(crate) use std::ptr;
pub(crate) use std::time::{Duration, Instant};
pub(crate) use windows::core::Interface;
pub(crate) use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
pub(crate) use windows::Win32::Graphics::Dxgi::IDXGISurface;
pub(crate) use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncVideoForceKeyFrame, IMFActivate, IMFAttributes, IMFDXGIDeviceManager,
    IMFMediaEventGenerator, IMFMediaType, IMFSample, IMFTransform, METransformHaveOutput,
    METransformNeedInput, MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFCreateVideoSampleFromSurface, MFMediaType_Video, MFShutdown, MFStartup,
    MFTEnumEx, MFT_FRIENDLY_NAME_Attribute, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_NV12, MFVideoFormat_P010, MFVideoInterlace_Progressive,
    MFT_CATEGORY_VIDEO_DECODER, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_ALL,
    MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MF_EVENT_FLAG_NO_WAIT, MF_E_NOTACCEPTING, MF_E_NO_EVENTS_AVAILABLE,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY,
    MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_LEVEL, MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE,
    MF_SA_D3D_AWARE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION,
};
pub(crate) use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
};

/// 默认帧率（与 consts::DEFAULT_FPS 对齐；v0.4.0.1 起 30）。
pub(crate) const DEFAULT_FPS: u32 = 30;
/// 默认码率：0 = 沿用分辨率与质量的自动估算。
pub(crate) const DEFAULT_BITRATE_KBPS: u32 = 0;
/// 解码器默认 100ns 时间戳步进。
pub(crate) const DEFAULT_FRAME_DURATION_100NS: i64 = 10_000_000 / DEFAULT_FPS as i64;
/// GOP 关键帧间隔默认 30 帧 = 30fps 下约 1 秒（v0.4.2：v0.4.1 及以前为
/// 1 = 每帧 IDR，原生高分辨率下码率浪费大；用 set_keyframe_interval 调回 1）。
pub(crate) const DEFAULT_KEYFRAME_INTERVAL: u64 = 30;

pub(crate) fn clamp_fps(fps: u32) -> u32 {
    fps.clamp(1, 240)
}

pub(crate) fn clamp_bitrate_kbps(bitrate_kbps: u32) -> u32 {
    if bitrate_kbps == 0 {
        DEFAULT_BITRATE_KBPS
    } else {
        bitrate_kbps.clamp(500, 100_000)
    }
}

pub(crate) fn frame_duration_100ns(fps: u32) -> i64 {
    10_000_000 / clamp_fps(fps) as i64
}

pub(crate) fn bitrate_bps(width: u32, height: u32, quality: u8, bitrate_kbps: u32) -> u32 {
    if bitrate_kbps != 0 {
        return bitrate_kbps * 1_000;
    }
    let base = width * height * 4;
    (base as u64 * quality as u64 / 80).max(1_000_000) as u32
}

/// MF/COM 初始化守卫：按线程计数创建/销毁（同一线程内 MFT 生命周期内保持）。
pub(crate) struct MfPlatformGuard;

impl MfPlatformGuard {
    pub(crate) fn init() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|e| HermitixError::Media(format!("CoInitializeEx 失败: {e}")))?;
        unsafe { MFStartup(MF_VERSION, 0) }
            .map_err(|e| HermitixError::Media(format!("MFStartup 失败: {e}")))?;
        Ok(Self)
    }
}

impl Drop for MfPlatformGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

/// 从 IMFActivate 读友好名（能力探测展示）。
pub(crate) fn friendly_name(activate: &IMFActivate) -> Option<String> {
    let attrs: IMFAttributes = activate.cast().ok()?;
    let mut buf = vec![0u16; 256];
    unsafe { attrs.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut buf, None) }.ok()?;
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

/// 枚举 H.264 编码器（友好名列表）。
pub fn list_h264_encoders() -> Vec<String> {
    list_encoders_by_type(MFVideoFormat_NV12, MFVideoFormat_H264)
}

/// 枚举支持 P010（10bit 4:2:0）输入的 HEVC 编码器（友好名列表）。
/// P010 输入 = Main10 能力探测；异步 MFT 也计入候选——能力枚举只看存在性，
/// 异步驱动实现属 R1 P2b。
pub fn list_hevc_main10_encoders() -> Vec<String> {
    list_encoders_by_type(MFVideoFormat_P010, MFVideoFormat_HEVC)
}

/// HEVC Main10（HDR 10bit 编码链）是否可用（R1 P1 能力枚举）。
pub fn hevc_main10_available() -> bool {
    !list_hevc_main10_encoders().is_empty()
}

/// 按（输入子类型，输出子类型）枚举编码器友好名（硬件优先；两轮 flags 筛选，
/// 首轮命中即止）。返回空 = 该类型编码链在本机不可用。
pub(crate) fn list_encoders_by_type(
    in_sub: windows::core::GUID,
    out_sub: windows::core::GUID,
) -> Vec<String> {
    let mut names = Vec::new();
    let _guard = match MfPlatformGuard::init() {
        Ok(g) => g,
        Err(_) => return names,
    };
    let in_type = reg_type(MFMediaType_Video, in_sub);
    let out_type = reg_type(MFMediaType_Video, out_sub);
    for flags in [
        MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SYNCMFT,
        MFT_ENUM_FLAG_ALL | MFT_ENUM_FLAG_SYNCMFT,
    ] {
        let mut arr: *mut Option<IMFActivate> = ptr::null_mut();
        let mut count: u32 = 0;
        let ok = unsafe {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                Some(&in_type),
                Some(&out_type),
                &mut arr,
                &mut count,
            )
        };
        if ok.is_ok() && count > 0 && !arr.is_null() {
            unsafe {
                let slice = std::slice::from_raw_parts_mut(arr, count as usize);
                for slot in slice.iter_mut() {
                    if let Some(act) = slot.take() {
                        let name = friendly_name(&act).unwrap_or_else(|| "未命名编码器".into());
                        names.push(name);
                        drop(act);
                    }
                }
                release_activators(slice);
                CoTaskMemFree(Some(arr as *const _));
            }
        }
        if !names.is_empty() {
            break;
        }
    }
    names
}

/// 构造 MFT_REGISTER_TYPE_INFO（注册筛选类型）。
pub(crate) fn reg_type(
    major: windows::core::GUID,
    sub: windows::core::GUID,
) -> windows::Win32::Media::MediaFoundation::MFT_REGISTER_TYPE_INFO {
    windows::Win32::Media::MediaFoundation::MFT_REGISTER_TYPE_INFO {
        guidMajorType: major,
        guidSubtype: sub,
    }
}

/// 释放 MFTEnumEx 返回数组中的全部 IMFActivate（在 CoTaskMemFree 之前调用）。
pub(crate) unsafe fn release_activators(slice: &mut [Option<IMFActivate>]) {
    for slot in slice.iter_mut() {
        if let Some(a) = slot.take() {
            drop(a);
        }
    }
}

/// MFT 是否为异步 MFT（MF_TRANSFORM_ASYNC 置位）。
/// 同步调用路径（ProcessInput/ProcessOutput）不支持异步 MFT；异步的实例化后
/// 直接丢弃、继续枚举下一个（实测本机 NVIDIA MFT 走此路径，需先创建再判断——
/// 在 IMFActivate 上查询该属性不可靠）。
pub(crate) fn is_async_transform(t: &IMFTransform) -> bool {
    if let Ok(attrs) = unsafe { t.GetAttributes() } {
        if let Ok(v) = unsafe { attrs.GetUINT32(&MF_TRANSFORM_ASYNC) } {
            return v != 0;
        }
    }
    false
}

/// 枚举并激活第一个可用的 H.264 编码器 MFT（硬件优先，跳过异步 MFT，软件回退）。
/// 返回 (transform, activate, name)：activate 必须与 transform 同生命周期持有——
/// 部分 MFT（尤其硬件）由 activate 对象持有/缓存，提前释放会得到野指针；
/// 数组内其余激活对象必须先逐个释放，再释放数组内存（顺序反了会崩）。
/// 前置条件：调用方已 MFStartup（MfPlatformGuard 存活）。
pub(crate) fn activate_encoder() -> Result<(IMFTransform, IMFActivate, String)> {
    activate_encoder_typed(MFVideoFormat_NV12, MFVideoFormat_H264, false)
}

/// 按（输入子类型，输出子类型）枚举并激活编码器 MFT（硬件优先，软件回退）。
/// `allow_async` = 允许异步 MFT：HEVC 硬编 MFT（NVIDIA/Intel/AMD）几乎全是
/// 异步——同步调用路径直接被 MF_E_NOTACCEPTING/E_UNEXPECTED 拒绝。异步 MFT
/// 激活后必须先按 MSDN 在其属性上设置 `MF_TRANSFORM_ASYNC_UNLOCK` 解锁异步
/// 使用（同步 MFT 不需要该属性）。
/// 返回 (transform, activate, name)：activate 语义同 activate_encoder。
pub(crate) fn activate_encoder_typed(
    in_sub: windows::core::GUID,
    out_sub: windows::core::GUID,
    allow_async: bool,
) -> Result<(IMFTransform, IMFActivate, String)> {
    let in_type = reg_type(MFMediaType_Video, in_sub);
    let out_type = reg_type(MFMediaType_Video, out_sub);
    for flags in [
        MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SYNCMFT,
        MFT_ENUM_FLAG_ALL | MFT_ENUM_FLAG_SYNCMFT,
    ] {
        let mut arr: *mut Option<IMFActivate> = ptr::null_mut();
        let mut count: u32 = 0;
        let enum_ok = unsafe {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                Some(&in_type),
                Some(&out_type),
                &mut arr,
                &mut count,
            )
        };
        if enum_ok.is_err() || count == 0 || arr.is_null() {
            continue;
        }
        let mut found: Option<(IMFTransform, IMFActivate, String)> = None;
        unsafe {
            let slice = std::slice::from_raw_parts_mut(arr, count as usize);
            for slot in slice.iter_mut() {
                // take 出所有权：迭代内持有 owned 引用，逐一 Release。
                let act = match slot.take() {
                    Some(a) => a,
                    None => continue,
                };
                let name = friendly_name(&act).unwrap_or_else(|| "视频编码器".into());
                match act.ActivateObject() {
                    Ok(t) => {
                        // 异步判定放在 transform 上（activate 属性在本机不可靠）。
                        let is_async = is_async_transform(&t);
                        if is_async && !allow_async {
                            // 同步调用路径不支持异步 MFT：直接丢弃、继续枚举。
                            tracing::info!("跳过异步 MFT（同步管线不支持）: {name}");
                            drop(t);
                            continue;
                        }
                        if is_async && !unlock_async_transform(&t) {
                            // 解锁失败（异常硬件 MFT）：不冒险用，继续枚举。
                            drop(t);
                            continue;
                        }
                        let kept = act.clone();
                        found = Some((t, kept, name));
                        break;
                    }
                    Err(e) => tracing::warn!("激活视频编码器 {name} 失败: {e}"),
                }
            }
            release_activators(slice);
            CoTaskMemFree(Some(arr as *const _));
        }
        if let Some(pair) = found {
            return Ok(pair);
        }
    }
    Err(HermitixError::Media("未找到可用的同步视频编码器".into()))
}

/// 解锁异步 MFT（MSDN：管道外使用异步 MFT 必须先把
/// `MF_TRANSFORM_ASYNC_UNLOCK` 属性设为非零）。 false = 设置失败，调用方应丢弃该 MFT。
pub(crate) fn unlock_async_transform(transform: &IMFTransform) -> bool {
    match unsafe { transform.GetAttributes() } {
        Ok(attrs) => unsafe { attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }.is_ok(),
        Err(_) => false,
    }
}
