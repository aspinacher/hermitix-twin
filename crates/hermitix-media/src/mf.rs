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

use super::annexb;
use super::decoder::VideoDecoder;
use super::encoder::VideoEncoder;
use super::nv12;
use super::p010;
use hermitix_core::{HermitixError, MediaKind, Result};
use std::mem::ManuallyDrop;
use std::ptr;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncVideoForceKeyFrame, IMFActivate, IMFAttributes, IMFDXGIDeviceManager,
    IMFMediaEventGenerator, IMFMediaType, IMFSample, IMFTransform,
    MF_E_NOTACCEPTING, MF_E_NO_EVENTS_AVAILABLE, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NO_WAIT, MF_LOW_LATENCY, MF_MT_AVG_BITRATE,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_LEVEL, MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE, MF_SA_D3D_AWARE, MF_TRANSFORM_ASYNC,
    MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION, METransformHaveOutput, METransformNeedInput,
    MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateVideoSampleFromSurface, MFMediaType_Video, MFShutdown, MFStartup,
    MFT_CATEGORY_VIDEO_DECODER, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_ALL,
    MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SYNCMFT, MFT_FRIENDLY_NAME_Attribute,
    MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_NV12, MFVideoFormat_P010, MFVideoInterlace_Progressive,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::core::Interface;

/// 默认帧率（与 consts::DEFAULT_FPS 对齐；v0.4.0.1 起 30）。
const DEFAULT_FPS: u32 = 30;
/// 默认码率：0 = 沿用分辨率与质量的自动估算。
const DEFAULT_BITRATE_KBPS: u32 = 0;
/// 解码器默认 100ns 时间戳步进。
const DEFAULT_FRAME_DURATION_100NS: i64 = 10_000_000 / DEFAULT_FPS as i64;
/// GOP 关键帧间隔默认 30 帧 = 30fps 下约 1 秒（v0.4.2：v0.4.1 及以前为
/// 1 = 每帧 IDR，原生高分辨率下码率浪费大；用 set_keyframe_interval 调回 1）。
const DEFAULT_KEYFRAME_INTERVAL: u64 = 30;

fn clamp_fps(fps: u32) -> u32 {
    fps.clamp(1, 240)
}

fn clamp_bitrate_kbps(bitrate_kbps: u32) -> u32 {
    if bitrate_kbps == 0 {
        DEFAULT_BITRATE_KBPS
    } else {
        bitrate_kbps.clamp(500, 100_000)
    }
}

fn frame_duration_100ns(fps: u32) -> i64 {
    10_000_000 / clamp_fps(fps) as i64
}

fn bitrate_bps(width: u32, height: u32, quality: u8, bitrate_kbps: u32) -> u32 {
    if bitrate_kbps != 0 {
        return bitrate_kbps * 1_000;
    }
    let base = width * height * 4;
    (base as u64 * quality as u64 / 80).max(1_000_000) as u32
}

/// MF/COM 初始化守卫：按线程计数创建/销毁（同一线程内 MFT 生命周期内保持）。
struct MfPlatformGuard;

impl MfPlatformGuard {
    fn init() -> Result<Self> {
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
fn friendly_name(activate: &IMFActivate) -> Option<String> {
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
fn list_encoders_by_type(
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
fn reg_type(
    major: windows::core::GUID,
    sub: windows::core::GUID,
) -> windows::Win32::Media::MediaFoundation::MFT_REGISTER_TYPE_INFO {
    windows::Win32::Media::MediaFoundation::MFT_REGISTER_TYPE_INFO {
        guidMajorType: major,
        guidSubtype: sub,
    }
}

/// 释放 MFTEnumEx 返回数组中的全部 IMFActivate（在 CoTaskMemFree 之前调用）。
unsafe fn release_activators(slice: &mut [Option<IMFActivate>]) {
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
fn is_async_transform(t: &IMFTransform) -> bool {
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
fn activate_encoder() -> Result<(IMFTransform, IMFActivate, String)> {
    activate_encoder_typed(MFVideoFormat_NV12, MFVideoFormat_H264, false)
}

/// 按（输入子类型，输出子类型）枚举并激活编码器 MFT（硬件优先，软件回退）。
/// `allow_async` = 允许异步 MFT：HEVC 硬编 MFT（NVIDIA/Intel/AMD）几乎全是
/// 异步——同步调用路径直接被 MF_E_NOTACCEPTING/E_UNEXPECTED 拒绝。异步 MFT
/// 激活后必须先按 MSDN 在其属性上设置 `MF_TRANSFORM_ASYNC_UNLOCK` 解锁异步
/// 使用（同步 MFT 不需要该属性）。
/// 返回 (transform, activate, name)：activate 语义同 activate_encoder。
fn activate_encoder_typed(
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
fn unlock_async_transform(transform: &IMFTransform) -> bool {
    match unsafe { transform.GetAttributes() } {
        Ok(attrs) => unsafe { attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }.is_ok(),
        Err(_) => false,
    }
}

/// Media Foundation H.264 编码器（硬件优先，软件回退）。
///
/// 字段顺序即析构顺序：`transform`/`_activate`（COM Release）必须先于
/// `_guard`（MFShutdown + CoUninitialize）销毁——COM 对象在 apartment 拆除后
/// 释放会 segfault（实测：NVIDIA/内置 MFT 均触发，故 `_guard` 必须声明在最后）。
pub struct H264Encoder {
    _activate: IMFActivate,
    transform: IMFTransform,
    width: u32,
    height: u32,
    name: String,
    frame_index: i64,
    /// 输出样本分配：MFT 是否自行分配（PROVIDES_SAMPLES），否则调用方预分配。
    out_provides: bool,
    /// MFT 建议的输出缓冲尺寸/对齐（未分配样本时预分配用）。
    out_cb_size: u32,
    out_alignment: u32,
    /// 质量参数（自动码率缩放的输入，1-100）。
    quality: u8,
    /// 编码帧率，同时用于媒体类型和样本时间戳。
    fps: u32,
    /// 显式平均码率（kbps）；0 = 按质量自动估算。
    bitrate_kbps: u32,
    /// 设置变化后在下一帧重新协商 MFT。
    settings_dirty: bool,
    /// DXGI 设备管理器：D3D-aware 编码器的纹理输入桥（M2-T03）。
    dxgi_manager: Option<IMFDXGIDeviceManager>,
    /// 产生纹理的 D3D11 设备（声明在 manager 之后 → 先于 manager 析构？
    /// 否：字段按声明序析构，device 声明在后 = 后析构，manager 先析构，正确）。
    d3d_device: Option<ID3D11Device>,
    /// manager ResetDevice 令牌。
    dxgi_reset_token: u32,
    /// 纹理输入可用（编码器 D3D-aware 且 manager 注入成功）。
    texture_ready: bool,
    /// 单次请求关键帧（request_keyframe，消费后清零）。
    pending_keyframe: bool,
    /// GOP 关键帧间隔（帧）：1 = 每帧 IDR。
    keyframe_interval: u64,
    /// 平台守卫声明在最后：析构时最后执行 MFShutdown/CoUninitialize。
    _guard: MfPlatformGuard,
}

impl H264Encoder {
    /// 探测并创建编码器（未指定分辨率；首帧编码时按实际尺寸配置 MFT）。
    pub fn new(quality: u8) -> Result<Self> {
        // 先初始化平台（MFStartup），再枚举/激活 MFT；守卫与结构体同生命周期。
        let guard = MfPlatformGuard::init()?;
        let (transform, activate, name) = activate_encoder()?;
        Ok(Self {
            _activate: activate,
            transform,
            width: 0,
            height: 0,
            name,
            frame_index: 0,
            out_provides: false,
            out_cb_size: 0,
            out_alignment: 0,
            quality: quality.clamp(1, 100),
            fps: DEFAULT_FPS,
            bitrate_kbps: DEFAULT_BITRATE_KBPS,
            settings_dirty: true,
            dxgi_manager: None,
            d3d_device: None,
            dxgi_reset_token: 0,
            texture_ready: false,
            pending_keyframe: false,
            keyframe_interval: DEFAULT_KEYFRAME_INTERVAL,
            _guard: guard,
        })
    }

    /// 建立 D3D 设备管理器并注入编码器（M2-T03 纹理输入前提）。
    /// 返回 true = 编码器 D3D-aware 且注入成功；false = 不支持纹理输入
    /// （调用方应改用 NV12 回读 encode_nv12 或 CPU 路径）。
    /// `device` 必须与产出纹理的 D3D11 设备一致（由 DxgiCapturer 提供）。
    pub fn enable_d3d(&mut self, device: &ID3D11Device) -> bool {
        // 探测 MFT 的 D3D-aware 属性（MF_SA_D3D_AWARE 非零）。
        let aware = match unsafe { self.transform.GetAttributes() } {
            Ok(attrs) => unsafe { attrs.GetUINT32(&MF_SA_D3D_AWARE) }.unwrap_or(0) != 0,
            Err(_) => false,
        };
        if !aware {
            tracing::info!(
                "编码器 {} 非 D3D-aware，纹理输入不可用（NV12 回读路径）",
                self.name
            );
            return false;
        }
        let mut token: u32 = 0;
        let mut mgr: Option<IMFDXGIDeviceManager> = None;
        if unsafe { MFCreateDXGIDeviceManager(&mut token, &mut mgr) }.is_err() {
            return false;
        }
        let Some(mgr) = mgr else { return false };
        // ResetDevice 绑定纹理来源设备（编码器经 manager 拿到同一设备上下文）。
        if unsafe { mgr.ResetDevice(device, token) }.is_err() {
            return false;
        }
        self.dxgi_reset_token = token;
        self.dxgi_manager = Some(mgr);
        self.d3d_device = Some(device.clone());
        self.texture_ready = true;
        true
    }

    /// 纹理输入是否可用（enable_d3d 成功的编码器）。
    pub fn texture_ready(&self) -> bool {
        self.texture_ready
    }

    /// 请求下一帧强制关键帧（单次生效；用于信道重同步/客户端请求刷新）。
    pub fn request_keyframe(&mut self) {
        self.pending_keyframe = true;
    }

    /// 设置 GOP 关键帧间隔（帧）。1 = 每帧 IDR（旧默认，无重传链路上最稳）；
    /// 默认 30（30fps 约 1 秒）——一个关键帧的帧内编码约等于 3～5 个 P 帧，
    /// 每帧 IDR 会把 30% 以上码率预算耗在帧内编码上。
    pub fn set_keyframe_interval(&mut self, frames: u64) {
        self.keyframe_interval = frames.max(1);
    }

    /// 设置编码帧率（钳位到 1..=240），下一帧协商媒体类型并应用新时间戳步进。
    pub fn set_fps(&mut self, fps: u32) {
        let fps = clamp_fps(fps);
        if self.fps != fps {
            self.fps = fps;
            self.settings_dirty = true;
        }
    }

    /// 设置平均码率（kbps）。0 = 自动估算；显式值钳位到 500..=100000。
    pub fn set_bitrate_kbps(&mut self, bitrate_kbps: u32) {
        let bitrate_kbps = clamp_bitrate_kbps(bitrate_kbps);
        if self.bitrate_kbps != bitrate_kbps {
            self.bitrate_kbps = bitrate_kbps;
            self.settings_dirty = true;
        }
    }

    /// 按分辨率配置 MFT（首次或尺寸变化时）。当前实际使用尺寸（供上层对齐目标）。
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// 按分辨率配置 MFT（首次或尺寸变化时）。
    fn configure(&mut self, width: u32, height: u32) -> Result<()> {
        let w = width & !1;
        let h = height & !1;
        // 低延迟属性。
        if let Ok(attrs) = unsafe { self.transform.GetAttributes() } {
            let _ = unsafe { attrs.SetUINT32(&MF_LOW_LATENCY, 1) };
        }
        // D3D 设备管理器必须先于媒体类型协商注入（MSDN: SET_D3D_MANAGER
        // 必须在 SetInputType/SetOutputType 之前发）。失败即禁用纹理路径。
        if let Some(mgr) = self.dxgi_manager.as_ref() {
            let raw = mgr.as_raw() as usize;
            let ok = unsafe {
                self.transform
                    .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, raw)
            };
            if ok.is_err() {
                tracing::warn!("MFT_MESSAGE_SET_D3D_MANAGER 注入失败，纹理输入禁用: {ok:?}");
                self.texture_ready = false;
            }
        }
        // 输出类型先于输入类型（编码器约定）。
        let out_mt = unsafe { MFCreateMediaType() }
            .map_err(|e| HermitixError::Media(format!("创建输出媒体类型失败: {e}")))?;
        let in_mt = unsafe { MFCreateMediaType() }
            .map_err(|e| HermitixError::Media(format!("创建输入媒体类型失败: {e}")))?;
        unsafe {
            set_video_type(&out_mt, MFVideoFormat_H264, w, h, self.fps)?;
            // Windows 软件 H.264 编码器要求输出类型带码率/profile/level。
            // 显式码率优先；0 沿用像素数与 quality 的自动估算（下限 1Mbps）。
            let bitrate = bitrate_bps(w, h, self.quality, self.bitrate_kbps);
            out_mt
                .SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
                .map_err(|e| HermitixError::Media(format!("设置码率失败: {e}")))?;
            out_mt
                .SetUINT32(&MF_MT_MPEG2_PROFILE, 66) // H.264 Baseline
                .map_err(|e| HermitixError::Media(format!("设置 H.264 profile 失败: {e}")))?;
            out_mt
                .SetUINT32(&MF_MT_MPEG2_LEVEL, h264_level(w, h, self.fps))
                .map_err(|e| HermitixError::Media(format!("设置 H.264 level 失败: {e}")))?;
            set_video_type(&in_mt, MFVideoFormat_NV12, w, h, self.fps)?;
            // 顺序：先输出后输入；失败即报错（不再静默尝试另一种无效顺序）。
            self.transform.SetOutputType(0, &out_mt, 0).map_err(|e| {
                HermitixError::Media(format!("设置编码器输出类型失败（{w}x{h}）: {e}"))
            })?;
            self.transform.SetInputType(0, &in_mt, 0).map_err(|e| {
                HermitixError::Media(format!("设置编码器输入类型失败（{w}x{h} NV12）: {e}"))
            })?;
            // 编码器流就绪消息：软件 H.264 编码器要求先 BEGIN_STREAMING 再 START_OF_STREAM，
            // 否则 ProcessOutput 可能返回 E_INVALIDARG。
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
            // 查询输出流分配策略：MFT 不自分配样本时（如 Windows 软件 H.264 编码器），
            // 调用方必须每次 ProcessOutput 预分配输出 sample，否则 E_INVALIDARG。
            if let Ok(info) = self.transform.GetOutputStreamInfo(0) {
                self.out_provides = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
                self.out_cb_size = info.cbSize.max(4096);
                self.out_alignment = info.cbAlignment;
            }
        }
        self.width = w;
        self.height = h;
        self.settings_dirty = false;
        Ok(())
    }

    /// 每帧关键帧属性：GOP 间隔 + 单次请求；首帧恒关键帧（SPS/PPS 起点）。
    fn apply_frame_attrs(&mut self) {
        let pending = std::mem::take(&mut self.pending_keyframe);
        let force = pending || (self.frame_index as u64).is_multiple_of(self.keyframe_interval);
        if let Ok(attrs) = unsafe { self.transform.GetAttributes() } {
            let _ = unsafe { attrs.SetUINT32(&CODECAPI_AVEncVideoForceKeyFrame, force as u32) };
        }
    }

    /// 通用编帧原语：应用每帧属性 → 建样本 → ProcessInput → 排空输出 → Annex-B。
    /// `make_sample` 惰性建样本（纹理路径在闭包内创建 surface sample）。
    fn encode_frame(
        &mut self,
        width: u32,
        height: u32,
        make_sample: impl FnOnce(i64, i64) -> Result<IMFSample>,
    ) -> Result<Vec<u8>> {
        if self.settings_dirty || self.width != (width & !1) || self.height != (height & !1) {
            self.configure(width, height)?;
        }
        self.apply_frame_attrs();
        let duration = frame_duration_100ns(self.fps);
        let sample = make_sample(self.frame_index * duration, duration)?;
        self.frame_index += 1;
        unsafe {
            self.transform
                .ProcessInput(0, &sample, 0)
                .map_err(|e| HermitixError::Media(format!("编码器 ProcessInput 失败: {e}")))?;
        }
        self.drain_output()
    }

    /// 编码一帧 RGBA8 → H.264 Annex-B（CPU 路径：标量 RGB→NV12 + 内存样本）。
    fn encode_rgba_cpu(&mut self, rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
        if self.width != (width & !1) || self.height != (height & !1) {
            self.configure(width, height)?;
        }
        let (y, uv, _stride) = nv12::rgba_to_nv12(rgba, self.width, self.height);
        let mut nv12 = y;
        nv12.extend_from_slice(&uv);
        self.encode_frame(width, height, move |t, duration| {
            make_input_sample(&nv12, t, duration)
        })
    }

    /// 编码一帧 NV12 字节（Y: w*h + UV: w*h/2）→ H.264（CPU 样本）。
    /// NV12 由 GPU 转换器读回得到：编码器非 D3D-aware 时的中间层——
    /// 缩放与色彩转换仍在 GPU 完成，回读量比 BGRA 小 2/3。
    pub fn encode_nv12(&mut self, nv12: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
        let w = width & !1;
        let h = height & !1;
        if nv12.len() < (w * h * 3 / 2) as usize {
            return Err(HermitixError::Media(format!(
                "NV12 缓冲不足: {} < {}",
                nv12.len(),
                w * h * 3 / 2
            )));
        }
        self.encode_frame(width, height, move |t, duration| {
            make_input_sample(nv12, t, duration)
        })
    }

    /// 编码一帧 GPU NV12 纹理 → H.264（M2-T03 纹理直送：surface sample → MFT，
    /// 全程零 CPU 像素拷贝）。`texture` 须与 enable_d3d 的 D3D11 设备同源。
    pub fn encode_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        if !self.texture_ready {
            return Err(HermitixError::Media(
                "编码器未启用 D3D 纹理输入（enable_d3d 未成功）".into(),
            ));
        }
        self.encode_frame(width, height, move |t, duration| {
            let surface: IDXGISurface = texture
                .cast()
                .map_err(|e| HermitixError::Media(format!("纹理转 IDXGISurface 失败: {e}")))?;
            let sample = unsafe { MFCreateVideoSampleFromSurface(&surface) }
                .map_err(|e| HermitixError::Media(format!("surface 样本创建失败: {e}")))?;
            // MF 编码器要求每个输入样本带时间戳（否则 MF_E_NO_SAMPLE_TIMESTAMP）。
            unsafe {
                sample
                    .SetSampleTime(t)
                    .map_err(|e| HermitixError::Media(format!("纹理样本时间戳失败: {e}")))?;
                sample
                    .SetSampleDuration(duration)
                    .map_err(|e| HermitixError::Media(format!("纹理样本时长失败: {e}")))?;
            }
            Ok(sample)
        })
    }

    /// 排空编码器输出 → Annex-B。NEED_MORE_INPUT = 无产出（缓冲中）→ 空 Vec。
    /// MFT 不自分配样本时必须预分配输出 sample（GetOutputStreamInfo 判定）。
    fn drain_output(&mut self) -> Result<Vec<u8>> {
        let out_sample = if self.out_provides {
            None
        } else {
            Some(make_output_sample(self.out_cb_size, self.out_alignment)?)
        };
        let mut buf = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(out_sample),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status: u32 = 0;
        match unsafe { self.transform.ProcessOutput(0, &mut buf, &mut status) } {
            Ok(()) => {
                let out = buf[0].pSample.take();
                match out {
                    Some(s) => sample_to_annexb(&s),
                    None => Ok(Vec::new()),
                }
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(Vec::new()),
            Err(e) => Err(HermitixError::Media(format!(
                "编码器 ProcessOutput 失败: {e}"
            ))),
        }
    }
}

impl VideoEncoder for H264Encoder {
    fn encode(&mut self, rgba: &[u8], width: u32, height: u32) -> Result<(MediaKind, Vec<u8>)> {
        let data = self.encode_rgba_cpu(rgba, width, height)?;
        Ok((MediaKind::H264, data))
    }

    fn name(&self) -> String {
        format!("H.264（{}）", self.name)
    }

    fn set_keyframe_interval(&mut self, frames: u64) {
        // 显式走固有方法（trait 方法与固有方法同名，避开递归歧义）。
        H264Encoder::set_keyframe_interval(self, frames);
    }

    fn request_keyframe(&mut self) {
        // 同上：显式走固有方法避开同名递归歧义。
        H264Encoder::request_keyframe(self);
    }
}

/// HEVC Main10 profile（eAVEncH265Profile_Main10，codecapi.h）——P010 输入
/// 的 HDR10 10bit 4:2:0 编码档。
const HEVC_PROFILE_MAIN10: u32 = 2;

/// 异步 MFT 事件等待上限：超出即判编码器异常（上层回退 CPU/JPG 兜底），
/// 绝不在帧循环里无限阻塞。正常低延迟硬件编码器的事件往返在毫秒级。
const ASYNC_MFT_EVENT_TIMEOUT: Duration = Duration::from_secs(5);

/// 异步 MFT 事件种类（MSDN「异步 MFT」客户端模型只需要这两类：
/// METransformNeedInput=MFT 可收输入 / METransformHaveOutput=MFT 有输出）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AsyncMftEvent {
    NeedInput,
    HaveOutput,
    Other,
}

/// Media Foundation HEVC Main10 编码器（R1 HDR v0.7 主机 HDR 链核心）。
///
/// HEVC 硬编 MFT（NVIDIA/Intel/AMD）几乎全是**异步 MFT**——同步调用路径
/// （裸 ProcessInput/ProcessOutput）会被 MF_E_NOTACCEPTING / E_UNEXPECTED
/// 直接拒绝。本实现按 MSDN「异步 MFT」客户端模型驱动：
/// - 激活后先 SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK) 解锁异步使用
///   （在 `activate_encoder_typed` 完成）；
/// - MFT 以 `IMFMediaEventGenerator` 发带外事件；本类用 GetEvent(NO_WAIT)
///   轮询事件队列（不引入回调对象：帧循环本身就是单帧节奏的同步消费者，
///   1ms 步进自旋的成本低于回调派发复杂度）；
/// - 每帧节奏：等 NeedInput → ProcessInput 喂帧 → 等 HaveOutput →
///   ProcessOutput 取 Annex-B 输出。
///
/// P010 输入（10bit 4:2:0）+ HEVC 输出（Main10）+ 低延迟属性；
/// 纹理直送（D3D-aware）与内存样本两条输入路径都支持。
///
/// 字段顺序同 H264Encoder：COM 对象先于平台守卫析构（`_guard` 声明在最后）。
pub struct HevcMain10Encoder {
    _activate: IMFActivate,
    transform: IMFTransform,
    /// 异步事件生成器（MFT 暴露 IMFMediaEventGenerator 即异步模式；
    /// None = 同步 MFT，走经典 ProcessInput/ProcessOutput 路径）。
    event_gen: Option<IMFMediaEventGenerator>,
    width: u32,
    height: u32,
    name: String,
    frame_index: i64,
    /// 输出样本分配：MFT 是否自行分配（PROVIDES_SAMPLES），否则调用方预分配。
    out_provides: bool,
    /// MFT 建议的输出缓冲尺寸/对齐（未分配样本时预分配用）。
    out_cb_size: u32,
    out_alignment: u32,
    /// 质量参数（自动码率缩放的输入，1-100）。
    quality: u8,
    /// 编码帧率，同时用于媒体类型和样本时间戳。
    fps: u32,
    /// 显式平均码率（kbps）；0 = 按质量自动估算。
    bitrate_kbps: u32,
    /// 设置变化后在下一帧重新协商 MFT。
    settings_dirty: bool,
    /// DXGI 设备管理器：D3D-aware 编码器的纹理输入桥（M2-T03 同款机制）。
    dxgi_manager: Option<IMFDXGIDeviceManager>,
    d3d_device: Option<ID3D11Device>,
    dxgi_reset_token: u32,
    /// 纹理输入可用（编码器 D3D-aware 且 manager 注入成功）。
    texture_ready: bool,
    /// 单次请求关键帧（request_keyframe，消费后清零）。
    pending_keyframe: bool,
    /// GOP 关键帧间隔（帧）：1 = 每帧 IDR。
    keyframe_interval: u64,
    _guard: MfPlatformGuard,
}

impl HevcMain10Encoder {
    /// 探测并创建编码器（P010 输入 / HEVC 输出；异步 MFT 也在候选内）。
    pub fn new(quality: u8) -> Result<Self> {
        let guard = MfPlatformGuard::init()?;
        let (transform, activate, name) =
            activate_encoder_typed(MFVideoFormat_P010, MFVideoFormat_HEVC, true)?;
        let event_gen = transform.cast::<IMFMediaEventGenerator>().ok();
        Ok(Self {
            _activate: activate,
            transform,
            event_gen,
            width: 0,
            height: 0,
            name,
            frame_index: 0,
            out_provides: false,
            out_cb_size: 0,
            out_alignment: 0,
            quality: quality.clamp(1, 100),
            fps: DEFAULT_FPS,
            bitrate_kbps: DEFAULT_BITRATE_KBPS,
            settings_dirty: true,
            dxgi_manager: None,
            d3d_device: None,
            dxgi_reset_token: 0,
            texture_ready: false,
            pending_keyframe: false,
            keyframe_interval: DEFAULT_KEYFRAME_INTERVAL,
            _guard: guard,
        })
    }

    /// 建立 D3D 设备管理器并注入编码器（纹理输入前提；机制同 H264Encoder）。
    pub fn enable_d3d(&mut self, device: &ID3D11Device) -> bool {
        let aware = match unsafe { self.transform.GetAttributes() } {
            Ok(attrs) => unsafe { attrs.GetUINT32(&MF_SA_D3D_AWARE) }.unwrap_or(0) != 0,
            Err(_) => false,
        };
        if !aware {
            tracing::info!(
                "HEVC 编码器 {} 非 D3D-aware，纹理输入不可用（P010 回读路径）",
                self.name
            );
            return false;
        }
        let mut token: u32 = 0;
        let mut mgr: Option<IMFDXGIDeviceManager> = None;
        if unsafe { MFCreateDXGIDeviceManager(&mut token, &mut mgr) }.is_err() {
            return false;
        }
        let Some(mgr) = mgr else { return false };
        if unsafe { mgr.ResetDevice(device, token) }.is_err() {
            return false;
        }
        self.dxgi_reset_token = token;
        self.dxgi_manager = Some(mgr);
        self.d3d_device = Some(device.clone());
        self.texture_ready = true;
        true
    }

    /// 纹理输入是否可用。
    pub fn texture_ready(&self) -> bool {
        self.texture_ready
    }

    /// 请求下一帧强制关键帧（单次生效）。
    pub fn request_keyframe(&mut self) {
        self.pending_keyframe = true;
    }

    /// 设置 GOP 关键帧间隔（帧）。
    pub fn set_keyframe_interval(&mut self, frames: u64) {
        self.keyframe_interval = frames.max(1);
    }

    /// 设置编码帧率（钳位 1..=240；下一帧协商媒体类型）。
    pub fn set_fps(&mut self, fps: u32) {
        let fps = clamp_fps(fps);
        if self.fps != fps {
            self.fps = fps;
            self.settings_dirty = true;
        }
    }

    /// 设置平均码率（kbps）。0 = 自动估算。
    pub fn set_bitrate_kbps(&mut self, bitrate_kbps: u32) {
        let bitrate_kbps = clamp_bitrate_kbps(bitrate_kbps);
        if self.bitrate_kbps != bitrate_kbps {
            self.bitrate_kbps = bitrate_kbps;
            self.settings_dirty = true;
        }
    }

    /// 当前实际使用尺寸。
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// 按分辨率配置 MFT（首次或尺寸变化时）：输出 HEVC(Main10) 先于输入 P010。
    fn configure(&mut self, width: u32, height: u32) -> Result<()> {
        // 重协商前先 FLUSH + 排空事件队列（异步 MFT 的旧许可/输出事件不清掉，
        // 会在新类型上错乱）。
        if self.event_gen.is_some() {
            let _ = unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) };
            while self.poll_event()?.is_some() {}
        }
        let w = width & !1;
        let h = height & !1;
        if let Ok(attrs) = unsafe { self.transform.GetAttributes() } {
            let _ = unsafe { attrs.SetUINT32(&MF_LOW_LATENCY, 1) };
        }
        if let Some(mgr) = self.dxgi_manager.as_ref() {
            let raw = mgr.as_raw() as usize;
            let ok = unsafe {
                self.transform
                    .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, raw)
            };
            if ok.is_err() {
                tracing::warn!("HEVC MFT_MESSAGE_SET_D3D_MANAGER 注入失败，纹理输入禁用: {ok:?}");
                self.texture_ready = false;
            }
        }
        let out_mt = unsafe { MFCreateMediaType() }
            .map_err(|e| HermitixError::Media(format!("创建输出媒体类型失败: {e}")))?;
        let in_mt = unsafe { MFCreateMediaType() }
            .map_err(|e| HermitixError::Media(format!("创建输入媒体类型失败: {e}")))?;
        unsafe {
            set_video_type(&out_mt, MFVideoFormat_HEVC, w, h, self.fps)?;
            let bitrate = bitrate_bps(w, h, self.quality, self.bitrate_kbps);
            out_mt
                .SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
                .map_err(|e| HermitixError::Media(format!("设置码率失败: {e}")))?;
            // HEVC Main10 profile（MF_MT_MPEG2_PROFILE 对 HEVC 复用 eAVEncH265Profile 值）。
            out_mt
                .SetUINT32(&MF_MT_MPEG2_PROFILE, HEVC_PROFILE_MAIN10)
                .map_err(|e| HermitixError::Media(format!("设置 HEVC Main10 profile 失败: {e}")))?;
            set_video_type(&in_mt, MFVideoFormat_P010, w, h, self.fps)?;
            self.transform.SetOutputType(0, &out_mt, 0).map_err(|e| {
                HermitixError::Media(format!("设置 HEVC 编码器输出类型失败（{w}x{h} Main10）: {e}"))
            })?;
            self.transform.SetInputType(0, &in_mt, 0).map_err(|e| {
                HermitixError::Media(format!("设置 HEVC 编码器输入类型失败（{w}x{h} P010）: {e}"))
            })?;
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
            if let Ok(info) = self.transform.GetOutputStreamInfo(0) {
                self.out_provides = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
                self.out_cb_size = info.cbSize.max(w * h * 3 + 4096);
                self.out_alignment = info.cbAlignment;
            }
        }
        self.width = w;
        self.height = h;
        self.settings_dirty = false;
        Ok(())
    }

    /// 每帧关键帧属性：GOP 间隔 + 单次请求；首帧恒关键帧（参数集起点）。
    fn apply_frame_attrs(&mut self) {
        let pending = std::mem::take(&mut self.pending_keyframe);
        let force = pending || (self.frame_index as u64).is_multiple_of(self.keyframe_interval);
        if let Ok(attrs) = unsafe { self.transform.GetAttributes() } {
            let _ = unsafe {
                attrs.SetUINT32(&CODECAPI_AVEncVideoForceKeyFrame, force as u32)
            };
        }
    }

    /// 轮询一次异步事件（NO_WAIT）：None = 队列暂时为空。
    fn poll_event(&self) -> Result<Option<AsyncMftEvent>> {
        let Some(gen) = self.event_gen.as_ref() else {
            return Ok(None);
        };
        let ev = match unsafe { gen.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
            Ok(ev) => ev,
            Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(None),
            Err(e) => {
                return Err(HermitixError::Media(format!(
                    "读取 HEVC 编码器事件失败: {e}"
                )))
            }
        };
        let ty = unsafe { ev.GetType() }
            .map_err(|e| HermitixError::Media(format!("读取事件类型失败: {e}")))?;
        Ok(Some(if ty == METransformNeedInput.0 as u32 {
            AsyncMftEvent::NeedInput
        } else if ty == METransformHaveOutput.0 as u32 {
            AsyncMftEvent::HaveOutput
        } else {
            AsyncMftEvent::Other
        }))
    }

    /// 取一次编码输出 → Annex-B（异步/同步共用）。NEED_MORE_INPUT = 无产出
    /// （缓冲中）→ 空 Vec。
    fn collect_output(&mut self) -> Result<Vec<u8>> {
        let out_sample = if self.out_provides {
            None
        } else {
            Some(make_output_sample(self.out_cb_size, self.out_alignment)?)
        };
        let mut buf = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(out_sample),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status: u32 = 0;
        match unsafe { self.transform.ProcessOutput(0, &mut buf, &mut status) } {
            Ok(()) => {
                let out = buf[0].pSample.take();
                match out {
                    Some(s) => sample_to_annexb(&s),
                    None => Ok(Vec::new()),
                }
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(Vec::new()),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                // 输出类型被 MFT 单方面改变（极少数硬件路径）：本帧丢弃，
                // 下一帧重新协商（settings_dirty）。
                tracing::warn!("HEVC 编码器输出类型变化（STREAM_CHANGE），下帧重新协商");
                self.settings_dirty = true;
                Ok(Vec::new())
            }
            Err(e) => Err(HermitixError::Media(format!(
                "HEVC 编码器 ProcessOutput 失败: {e}"
            ))),
        }
    }

    /// 异步驱动喂一帧并取回输出（事件驱动，见结构体注释）。
    fn feed_and_collect_async(&mut self, sample: IMFSample) -> Result<Vec<u8>> {
        let deadline = Instant::now() + ASYNC_MFT_EVENT_TIMEOUT;
        // ① 与 pending METransformNeedInput 对应地喂入一帧（不对应的
        //    ProcessInput 会被 MF_E_NOTACCEPTING 拒绝）。
        let mut fed = false;
        while !fed {
            if Instant::now() >= deadline {
                return Err(HermitixError::Media(format!(
                    "HEVC 编码器等待输入许可超时（{}s）",
                    ASYNC_MFT_EVENT_TIMEOUT.as_secs()
                )));
            }
            match self.poll_event()? {
                Some(AsyncMftEvent::NeedInput) => {
                    match unsafe { self.transform.ProcessInput(0, Some(&sample), 0) } {
                        Ok(()) => fed = true,
                        // 许可已被消耗（多帧信用排队以外的情形）：继续等事件。
                        Err(e) if e.code() == MF_E_NOTACCEPTING => {}
                        Err(e) => {
                            return Err(HermitixError::Media(format!(
                                "HEVC 编码器 ProcessInput 失败: {e}"
                            )))
                        }
                    }
                }
                // 上一帧迟到的输出：先收下（不至于丢帧）。
                Some(AsyncMftEvent::HaveOutput) => {
                    let _ = self.collect_output();
                }
                Some(AsyncMftEvent::Other) => {}
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        // ② 等 METransformHaveOutput → ProcessOutput 取帧。
        loop {
            if Instant::now() >= deadline {
                return Err(HermitixError::Media(format!(
                    "HEVC 编码器等待输出超时（{}s）",
                    ASYNC_MFT_EVENT_TIMEOUT.as_secs()
                )));
            }
            match self.poll_event()? {
                Some(AsyncMftEvent::HaveOutput) => {
                    let out = self.collect_output()?;
                    if !out.is_empty() {
                        return Ok(out);
                    }
                }
                // 编码器预放下一帧输入许可：不吃（本帧 1:1 节奏），事件留队列。
                Some(AsyncMftEvent::NeedInput) => {}
                Some(AsyncMftEvent::Other) => {}
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    /// 通用编帧原语：应用每帧属性 → 建样本 → 按同步/异步路径喂帧 → Annex-B。
    fn encode_frame(
        &mut self,
        width: u32,
        height: u32,
        make_sample: impl FnOnce(i64, i64) -> Result<IMFSample>,
    ) -> Result<Vec<u8>> {
        if self.settings_dirty || self.width != (width & !1) || self.height != (height & !1) {
            self.configure(width, height)?;
        }
        self.apply_frame_attrs();
        let duration = frame_duration_100ns(self.fps);
        let sample = make_sample(self.frame_index * duration, duration)?;
        self.frame_index += 1;
        if self.event_gen.is_some() {
            self.feed_and_collect_async(sample)
        } else {
            unsafe {
                self.transform
                    .ProcessInput(0, Some(&sample), 0)
                    .map_err(|e| HermitixError::Media(format!("HEVC 编码器 ProcessInput 失败: {e}")))?;
            }
            self.collect_output()
        }
    }

    /// 编码一帧 P010 字节（Y: 2*w*h + UV: w*h，共 3*w*h）→ HEVC Main10。
    /// P010 由 GPU 转换器读回得到（Tier2：编码器非 D3D-aware 的中间层）。
    pub fn encode_p010(&mut self, p010: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
        let w = width & !1;
        let h = height & !1;
        if p010.len() < (w * h * 3) as usize {
            return Err(HermitixError::Media(format!(
                "P010 缓冲不足: {} < {}",
                p010.len(),
                w * h * 3
            )));
        }
        self.encode_frame(width, height, move |t, duration| {
            make_input_sample(p010, t, duration)
        })
    }

    /// 编码一帧 GPU P010 纹理 → HEVC Main10（纹理直送，零 CPU 像素拷贝）。
    /// `texture` 须与 enable_d3d 的 D3D11 设备同源。
    pub fn encode_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        if !self.texture_ready {
            return Err(HermitixError::Media(
                "HEVC 编码器未启用 D3D 纹理输入（enable_d3d 未成功）".into(),
            ));
        }
        self.encode_frame(width, height, move |t, duration| {
            let surface: IDXGISurface = texture
                .cast()
                .map_err(|e| HermitixError::Media(format!("纹理转 IDXGISurface 失败: {e}")))?;
            let sample = unsafe { MFCreateVideoSampleFromSurface(&surface) }
                .map_err(|e| HermitixError::Media(format!("surface 样本创建失败: {e}")))?;
            unsafe {
                sample
                    .SetSampleTime(t)
                    .map_err(|e| HermitixError::Media(format!("纹理样本时间戳失败: {e}")))?;
                sample
                    .SetSampleDuration(duration)
                    .map_err(|e| HermitixError::Media(format!("纹理样本时长失败: {e}")))?;
            }
            Ok(sample)
        })
    }
}

impl VideoEncoder for HevcMain10Encoder {
    fn encode(&mut self, _rgba: &[u8], _width: u32, _height: u32) -> Result<(MediaKind, Vec<u8>)> {
        // HEVC Main10 只走 GPU 管线的 P010/纹理路径（RGBA CPU 输入属 HDR
        // 客户端渲染前的降级呈现，不在主机 HDR 链范围内）；显式失败由上层
        // 回退，不静默错编成 8bit。
        Err(HermitixError::Media(
            "HEVC Main10 编码器只接受 GPU 管线的 P010/纹理输入（RGBA 路径请用 H.264）".into(),
        ))
    }

    fn name(&self) -> String {
        format!("HEVC Main10（{}）", self.name)
    }

    fn set_keyframe_interval(&mut self, frames: u64) {
        HevcMain10Encoder::set_keyframe_interval(self, frames);
    }

    fn request_keyframe(&mut self) {
        HevcMain10Encoder::request_keyframe(self);
    }
}

/// 按宏块尺寸与每秒宏块率选择足够承载当前设置的 H.264 Level。
/// 固定 Level 4.0 只能覆盖 1080p30；1440p、4K 和高帧率必须提升 Level，
/// 否则部分 Media Foundation 编码器会在 SetOutputType 阶段直接拒绝配置。
fn h264_level(width: u32, height: u32, fps: u32) -> u32 {
    let frame_mbs = width.div_ceil(16).saturating_mul(height.div_ceil(16));
    let mbs_per_sec = frame_mbs.saturating_mul(fps.max(1));
    const LEVELS: &[(u32, u64, u32)] = &[
        (3600, 108_000, 31),
        (8192, 245_760, 40),
        (8704, 522_240, 42),
        (22_080, 589_824, 50),
        (36_864, 983_040, 51),
        (36_864, 2_073_600, 52),
        (139_264, 4_177_920, 60),
        (139_264, 8_355_840, 61),
        (139_264, 16_711_680, 62),
    ];
    LEVELS
        .iter()
        .find(|(max_frame, max_rate, _)| {
            frame_mbs <= *max_frame && u64::from(mbs_per_sec) <= *max_rate
        })
        .map(|(_, _, level)| *level)
        // 超出 6.2 的极端自定义参数交给编码器能力检查，失败时上层回退 JPEG。
        .unwrap_or(62)
}

/// Media Foundation H.264 解码器（内置软件解码器）。
///
/// 字段顺序同编码器：COM 对象先于平台守卫析构（详见 H264Encoder 注释）。
pub struct H264Decoder {
    _activate: IMFActivate,
    transform: IMFTransform,
    width: u32,
    height: u32,
    /// SPS/PPS 缓存（前置到每个输入帧前）。
    param_sets: Vec<u8>,
    /// 输出类型是否已协商（解码器解析出 SPS 后按需重协商）。
    output_type_set: bool,
    /// 输出样本分配（与编码器同策略）：MFT 自分配标志 + 缓冲尺寸/对齐。
    out_provides: bool,
    out_cb_size: u32,
    out_alignment: u32,
    /// 输入帧序号（解码样本时间戳，单调递增）。
    frame_index: i64,
    /// 平台守卫声明在最后：析构时最后执行 MFShutdown/CoUninitialize。
    _guard: MfPlatformGuard,
}

impl H264Decoder {
    pub fn new() -> Result<Self> {
        // 同编码器：先 MFStartup 再激活，守卫全程持有。
        let guard = MfPlatformGuard::init()?;
        let (transform, activate, _name) = activate_decoder()?;
        let mut dec = Self {
            _activate: activate,
            transform,
            width: 0,
            height: 0,
            param_sets: Vec::new(),
            output_type_set: false,
            out_provides: false,
            out_cb_size: 0,
            out_alignment: 0,
            frame_index: 0,
            _guard: guard,
        };
        // 解码器输入类型必须先设（不带尺寸，SPS 动态解析），随后流消息就绪。
        dec.set_input_type()?;
        // 低延迟属性：MS H.264 解码器默认带重排序/深度缓冲（实测首帧输出要
        // ~27 个输入帧才吐第一帧）。MF_LOW_LATENCY=TRUE 关掉该缓冲行为——
        // 编码器侧早已设置，解码器侧历史上漏设（M3 债项，见性能基线 §3）。
        if let Ok(attrs) = unsafe { dec.transform.GetAttributes() } {
            let _ = unsafe { attrs.SetUINT32(&MF_LOW_LATENCY, 1) };
        }
        unsafe {
            let _ = dec
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = dec
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
        }
        Ok(dec)
    }

    /// 设置 H.264 输入类型（尺寸由 SPS 动态解析）。
    fn set_input_type(&mut self) -> Result<()> {
        let mt = unsafe { MFCreateMediaType() }
            .map_err(|e| HermitixError::Media(format!("创建解码输入类型失败: {e}")))?;
        unsafe {
            set_video_type(&mt, MFVideoFormat_H264, 0, 0, DEFAULT_FPS)?;
            self.transform
                .SetInputType(0, &mt, 0)
                .map_err(|e| HermitixError::Media(format!("设置 H.264 解码器输入类型失败: {e}")))?;
        }
        Ok(())
    }

    /// 解一个 Annex-B 帧 → (width, height, BGRA8)。
    fn decode_inner(&mut self, annexb: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>> {
        // 仅在当前帧不含参数集时前置此前缓存的 SPS/PPS（避免与帧内自带参数集重复，
        // 重复参数集会导致 MF 解码器 ProcessInput 失败）。
        let in_frame_ps = annexb::extract_parameter_sets(annexb);
        
        let input = if !in_frame_ps.is_empty() {
            self.param_sets = in_frame_ps;
            annexb.to_vec()
        } else if !self.param_sets.is_empty() {
            [self.param_sets.as_slice(), annexb].concat()
        } else {
            annexb.to_vec()
        };

        // 从首帧 SPS 解析真实帧尺寸并显式配置（MS H.264 解码器要求输入/输出
        // 类型都带真实尺寸：只有默认类型时它无限缓冲输入、ProcessOutput 恒
        // NEED_MORE_INPUT，队列满后 ProcessInput 报 MF_E_NOTACCEPTING——实测行为）。
        // 每帧都检查新 SPS。实测 MS H.264 MFT 在已出帧后即使 FLUSH 并
        // 重设输入/输出类型，仍可能对热切换后的码流持续 NEED_MORE_INPUT；
        // 因此尺寸变化时重建内部 MFT，但保留同一个 H264Decoder/网络会话。
        if let Some((w, h)) = super::sps::frame_size(&input) {
            if self.output_type_set && (w, h) != (self.width, self.height) {
                tracing::info!(
                    "H.264 SPS 尺寸变化 {}x{} → {w}x{h}，重建解码 MFT",
                    self.width,
                    self.height,
                );
                let mut replacement = Self::new()?;
                replacement.param_sets = self.param_sets.clone();
                *self = replacement;
            }
            if !self.output_type_set {
                self.configure_for_size(w, h)?;
            }
        }
        if !self.output_type_set {
            // 尚无尺寸信息（SPS 未到/不可解析）：等待下一帧。
            return Ok(None);
        }

        // 喂入一帧（解码器不强制要求时间戳，但统一设置无副作用）。
        // MF_E_NOTACCEPTING = 解码器内部队列已满：非错误，直接转去取输出排空。
        let sample = make_input_sample(
            &input,
            self.frame_index * DEFAULT_FRAME_DURATION_100NS,
            DEFAULT_FRAME_DURATION_100NS,
        )?;
        self.frame_index += 1;
        match unsafe { self.transform.ProcessInput(0, &sample, 0) } {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_NOTACCEPTING => {}
            Err(e) => {
                return Err(HermitixError::Media(format!(
                    "解码器 ProcessInput 失败: {e}"
                )));
            }
        }

        // 取输出：正确的 MF 解码器时序——先 ProcessOutput，由其返回的
        // MF_E_TRANSFORM_STREAM_CHANGE 驱动输出类型协商（SPS 解析后才有真实尺寸；
        // 提前 GetOutputAvailableType 只能拿到默认类型，锁错尺寸会永远 NEED_MORE_INPUT）。
        //
        // M2-T03 延迟策略：MS H.264 解码器内部有 ~30 帧深度缓冲，逐帧只取一个输出
        // 会让显示延迟随缓冲增长。改为**排空到 NEED_MORE_INPUT，返回最新帧**——
        // 丢弃的是缓冲里的旧帧（真实场景下已被更晚内容替代），显示永远是最新画面。
        let mut latest: Option<(u32, u32, Vec<u8>)> = None;
        for _attempt in 0..8 {
            let out_sample = if self.out_provides {
                None
            } else {
                Some(make_output_sample(self.out_cb_size, self.out_alignment)?)
            };
            let mut buf = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(out_sample),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status: u32 = 0;
            match unsafe { self.transform.ProcessOutput(0, &mut buf, &mut status) } {
                Ok(()) => {
                    let out = buf[0].pSample.take();
                    let sample = match out {
                        Some(s) => s,
                        None => continue,
                    };
                    let (w, h) = self.output_size()?;
                    if w == 0 || h == 0 {
                        continue;
                    }
                    let mut bgra = sample_nv12_to_bgra(&sample, w, h)?;
                    if (w, h) != (self.width, self.height) {
                        if w < self.width || h < self.height {
                            return Err(HermitixError::Media(format!(
                                "解码输出 {w}x{h} 小于可见尺寸 {}x{}",
                                self.width, self.height,
                            )));
                        }
                        let visible_row = (self.width * 4) as usize;
                        let mut cropped = Vec::with_capacity(visible_row * self.height as usize);
                        for row in bgra
                            .chunks_exact((w * 4) as usize)
                            .take(self.height as usize)
                        {
                            cropped.extend_from_slice(&row[..visible_row]);
                        }
                        bgra = cropped;
                    }
                    latest = Some((self.width, self.height, bgra));
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(latest),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    // 分辨率/参数变化：重新协商输出类型后重试。
                    self.output_type_set = false;
                    if self.renegotiate_output_type().is_err() {
                        return Ok(latest);
                    }
                }
                Err(e) => {
                    return Err(HermitixError::Media(format!(
                        "解码器 ProcessOutput 失败: {e}"
                    )));
                }
            }
        }
        Ok(latest)
    }

    /// 按 SPS 解析出的可见尺寸配置输入/输出类型；非 16 对齐尺寸输出后裁剪。
    fn configure_for_size(&mut self, w: u32, h: u32) -> Result<()> {
        if self.output_type_set && self.width == w && self.height == h {
            return Ok(());
        }
        // H.264 以 16×16 宏块编码；MS 解码器对 640×360、1920×1080
        // 等裁剪尺寸要求媒体类型使用编码尺寸（例如 640×368）。
        let coded_w = w.div_ceil(16) * 16;
        let coded_h = h.div_ceil(16) * 16;
        // 尺寸变化时先 FLUSH（MFT 持有旧参数样本时 SetInputType 可能被拒）。
        if self.output_type_set {
            let _ = unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) };
        }
        let in_mt = unsafe { MFCreateMediaType() }
            .map_err(|e| HermitixError::Media(format!("创建解码输入类型失败: {e}")))?;
        let out_mt = unsafe { MFCreateMediaType() }
            .map_err(|e| HermitixError::Media(format!("创建解码输出类型失败: {e}")))?;
        unsafe {
            set_video_type(&in_mt, MFVideoFormat_H264, coded_w, coded_h, DEFAULT_FPS)?;
            self.transform.SetInputType(0, &in_mt, 0).map_err(|e| {
                HermitixError::Media(format!(
                    "按编码尺寸 {coded_w}x{coded_h} 设置 H.264 解码输入类型失败: {e}"
                ))
            })?;
            set_video_type(&out_mt, MFVideoFormat_NV12, coded_w, coded_h, DEFAULT_FPS)?;
            self.transform.SetOutputType(0, &out_mt, 0).map_err(|e| {
                HermitixError::Media(format!("按尺寸 {w}x{h} 设置 NV12 输出类型失败: {e}"))
            })?;
        }
        self.width = w;
        self.height = h;
        self.output_type_set = true;
        // 同步刷新输出分配策略。
        if let Ok(info) = unsafe { self.transform.GetOutputStreamInfo(0) } {
            self.out_provides = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
            self.out_cb_size = info.cbSize.max(coded_w * coded_h * 3 / 2 + 4096);
            self.out_alignment = info.cbAlignment;
        }
        Ok(())
    }

    /// STREAM_CHANGE 后重新协商输出类型：遍历可用类型列表，选与输入流
    /// （已解析 SPS，尺寸可从输入当前类型读出）尺寸匹配的 NV12 类型。
    fn renegotiate_output_type(&mut self) -> Result<()> {
        // 输入当前类型携带解析后的帧尺寸（解码器解析 SPS 后更新）。
        let stream_size = unsafe { self.transform.GetInputCurrentType(0) }
            .ok()
            .and_then(|mt| unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) }.ok())
            .map(|p| ((p >> 32) as u32, p as u32))
            .unwrap_or((0, 0));
        for idx in 0..8u32 {
            let mt = match unsafe { self.transform.GetOutputAvailableType(0, idx) } {
                Ok(mt) => mt,
                Err(_) => break,
            };
            let size = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) }
                .ok()
                .map(|p| ((p >> 32) as u32, p as u32));
            let (w, h) = match size {
                Some((w, h)) if w > 0 && h > 0 => (w, h),
                _ => continue,
            };
            // 优先匹配输入流尺寸；无输入尺寸信息时取第一个有效尺寸。
            if stream_size == (0, 0) || stream_size == (w, h) {
                unsafe { self.transform.SetOutputType(0, &mt, 0) }
                    .map_err(|e| HermitixError::Media(format!("重协商输出类型失败: {e}")))?;
                self.output_type_set = true;
                if let Ok(info) = unsafe { self.transform.GetOutputStreamInfo(0) } {
                    self.out_provides =
                        info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
                    self.out_cb_size = info.cbSize.max(w * h * 3 / 2 + 4096);
                    self.out_alignment = info.cbAlignment;
                }
                return Ok(());
            }
        }
        Err(HermitixError::Media("未找到匹配的 NV12 输出类型".into()))
    }

    /// 当前输出尺寸（解码器解析出 SPS 后可查）。
    fn output_size(&self) -> Result<(u32, u32)> {
        let mt = unsafe { self.transform.GetOutputCurrentType(0) }
            .map_err(|e| HermitixError::Media(format!("查询输出类型失败: {e}")))?;
        let packed = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) }
            .map_err(|e| HermitixError::Media(format!("查询输出尺寸失败: {e}")))?;
        Ok(((packed >> 32) as u32, packed as u32))
    }
}

impl VideoDecoder for H264Decoder {
    fn decode(&mut self, data: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>> {
        let annexb = annexb::lp_to_annexb(data);
        if annexb.is_empty() {
            return Ok(None);
        }
        self.decode_inner(&annexb)
    }

    fn name(&self) -> String {
        "H.264（Media Foundation）".into()
    }
}

/// 枚举并激活第一个可用的 HEVC 解码器 MFT（输入 HEVC × 输出 P010，跳过异步 MFT）。
/// 输出侧限定 P010 = 只接受能做 10bit（Main10）解码的 MFT——HDR 回放链的
/// 硬前提；只注册 NV12 输出的解码器不入选（调用方显式报错指引，不静默降级）。
/// 返回 (transform, activate, name)：activate 语义同 activate_decoder。
fn activate_decoder_hevc() -> Result<(IMFTransform, IMFActivate, String)> {
    let in_type = reg_type(MFMediaType_Video, MFVideoFormat_HEVC);
    let out_type = reg_type(MFMediaType_Video, MFVideoFormat_P010);
    let mut arr: *mut Option<IMFActivate> = ptr::null_mut();
    let mut count: u32 = 0;
    let ok = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_ALL | MFT_ENUM_FLAG_SYNCMFT,
            Some(&in_type),
            Some(&out_type),
            &mut arr,
            &mut count,
        )
    };
    if ok.is_err() || count == 0 || arr.is_null() {
        return Err(HermitixError::Media(
            "未找到支持 P010（10bit）输出的 HEVC 解码器".into(),
        ));
    }
    let mut found: Option<(IMFTransform, IMFActivate, String)> = None;
    unsafe {
        let slice = std::slice::from_raw_parts_mut(arr, count as usize);
        for slot in slice.iter_mut() {
            let act = match slot.take() {
                Some(a) => a,
                None => continue,
            };
            let name = friendly_name(&act).unwrap_or_else(|| "HEVC 解码器".into());
            match act.ActivateObject() {
                Ok(t) => {
                    if is_async_transform(&t) {
                        tracing::info!("跳过异步 HEVC 解码 MFT（同步管线不支持）: {name}");
                        drop(t);
                        continue;
                    }
                    let kept = act.clone();
                    found = Some((t, kept, name));
                    drop(act);
                    break;
                }
                Err(e) => {
                    drop(act);
                    tracing::warn!("激活 HEVC 解码器 {name} 失败: {e}");
                }
            }
        }
        release_activators(slice);
        CoTaskMemFree(Some(arr as *const _));
    }
    found.ok_or_else(|| HermitixError::Media("未找到可用的同步 HEVC 解码器".into()))
}

/// HEVC Main10（HDR 10bit 回放链）解码是否可用（R1 P2-C：客户端 HELLO 能力位依据）。
/// 与 `hevc_main10_available`（编码侧）对称：枚举输入 HEVC × 输出 P010 的同步解码器。
pub fn hevc_decoder_available() -> bool {
    let _guard = match MfPlatformGuard::init() {
        Ok(g) => g,
        Err(_) => return false,
    };
    let in_type = reg_type(MFMediaType_Video, MFVideoFormat_HEVC);
    let out_type = reg_type(MFMediaType_Video, MFVideoFormat_P010);
    let mut arr: *mut Option<IMFActivate> = ptr::null_mut();
    let mut count: u32 = 0;
    let ok = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_ALL | MFT_ENUM_FLAG_SYNCMFT,
            Some(&in_type),
            Some(&out_type),
            &mut arr,
            &mut count,
        )
    };
    let found = ok.is_ok() && count > 0 && !arr.is_null();
    if !arr.is_null() {
        unsafe {
            let slice = std::slice::from_raw_parts_mut(arr, count as usize);
            release_activators(slice);
            CoTaskMemFree(Some(arr as *const _));
        }
    }
    found
}

/// P010（Main10）解码输出样本 → BGRA8（HDR→SDR 色调映射链，见 `p010` 模块）。
/// 布局按两平面共同字节步距 `stride`（0 = 紧凑排布，函数内部按宽度推导最小值）。
fn sample_p010_to_bgra(sample: &IMFSample, w: u32, h: u32, stride: usize) -> Result<Vec<u8>> {
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }
        .map_err(|e| HermitixError::Media(format!("合并 P010 解码缓冲失败: {e}")))?;
    let len = unsafe { buffer.GetCurrentLength() }
        .map_err(|e| HermitixError::Media(format!("读取 P010 解码长度失败: {e}")))?
        as usize;
    let mut ptr: *mut u8 = ptr::null_mut();
    unsafe { buffer.Lock(&mut ptr, None, None) }
        .map_err(|e| HermitixError::Media(format!("锁定 P010 解码缓冲失败: {e}")))?;
    let data = unsafe { std::slice::from_raw_parts(ptr, len) };
    let w = w as usize;
    let h = h as usize;
    // 统一步距下限：Y 行 2w 与 UV 行 ceil(w/2)*4 的较大者（奇宽约束）。
    let min_stride = (w * 2).max(w.div_ceil(2) * 4);
    let s = if stride >= min_stride { stride } else { min_stride };
    let y_len = h * s;
    let uv_len = h.div_ceil(2) * s;
    let out = if data.len() >= y_len + uv_len {
        p010::p010_to_bgra(&data[..y_len], &data[y_len..y_len + uv_len], w as u32, h as u32, s, s)
    } else {
        Vec::new()
    };
    unsafe { buffer.Unlock() }
        .map_err(|e| HermitixError::Media(format!("解锁 P010 解码缓冲失败: {e}")))?;
    Ok(out)
}

/// Media Foundation HEVC Main10 解码器（HDR 10bit 回放，R1 P2-C）。
///
/// 结构同 H264Decoder：VPS/SPS/PPS 参数集从首帧抽取并前置于后续输入；SPS
/// 解析出显式尺寸后协商输入/输出类型（输出恒 P010——HDR 链的 10bit 前提）；
/// 输出样本经 `p010` 管线做 PQ→SDR 色调映射后进 BGRA8 呈现链。
///
/// 字段顺序同编码器：COM 对象先于平台守卫析构（详见 H264Encoder 注释）。
pub struct HevcDecoder {
    _activate: IMFActivate,
    transform: IMFTransform,
    width: u32,
    height: u32,
    /// VPS/SPS/PPS 缓存（前置到每个输入帧前）。
    param_sets: Vec<u8>,
    /// 输出类型是否已协商（SPS 解析出尺寸后显式配置）。
    output_type_set: bool,
    /// 输出样本分配策略：MFT 自分配标志 + 缓冲尺寸/对齐。
    out_provides: bool,
    out_cb_size: u32,
    out_alignment: u32,
    /// P010 输出字节步距（Y/UV 两平面同行）；0 = 紧凑排布。
    out_stride: usize,
    /// 输入帧序号（解码样本时间戳，单调递增）。
    frame_index: i64,
    /// 平台守卫声明在最后：析构时最后执行 MFShutdown/CoUninitialize。
    _guard: MfPlatformGuard,
}

impl HevcDecoder {
    pub fn new() -> Result<Self> {
        let guard = MfPlatformGuard::init()?;
        let (transform, activate, name) = activate_decoder_hevc()?;
        let mut dec = Self {
            _activate: activate,
            transform,
            width: 0,
            height: 0,
            param_sets: Vec::new(),
            output_type_set: false,
            out_provides: false,
            out_cb_size: 0,
            out_alignment: 0,
            out_stride: 0,
            frame_index: 0,
            _guard: guard,
        };
        dec.set_input_type()?;
        tracing::info!("使用 MF HEVC Main10 解码器: {name}");
        if let Ok(attrs) = unsafe { dec.transform.GetAttributes() } {
            let _ = unsafe { attrs.SetUINT32(&MF_LOW_LATENCY, 1) };
        }
        unsafe {
            let _ = dec
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = dec
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
        }
        Ok(dec)
    }

    /// 设置 HEVC 输入类型（尺寸由 SPS 动态解析）。
    fn set_input_type(&mut self) -> Result<()> {
        let mt = unsafe { MFCreateMediaType() }
            .map_err(|e| HermitixError::Media(format!("创建解码输入类型失败: {e}")))?;
        unsafe {
            set_video_type(&mt, MFVideoFormat_HEVC, 0, 0, DEFAULT_FPS)?;
            self.transform
                .SetInputType(0, &mt, 0)
                .map_err(|e| HermitixError::Media(format!("设置 HEVC 解码器输入类型失败: {e}")))?;
        }
        Ok(())
    }

    /// 解一个 Annex-B 帧 → (width, height, BGRA8)。
    fn decode_inner(&mut self, annexb: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>> {
        // 仅在当前帧不含参数集时前置此前缓存的 VPS/SPS/PPS（避免重复注入
        // 导致 ProcessInput 失败）。
        let in_frame_ps = annexb::extract_parameter_sets_hevc(annexb);
        let input = if !in_frame_ps.is_empty() {
            self.param_sets = in_frame_ps;
            annexb.to_vec()
        } else if !self.param_sets.is_empty() {
            [self.param_sets.as_slice(), annexb].concat()
        } else {
            annexb.to_vec()
        };

        // 从 SPS 解析真实帧尺寸并显式配置输入/输出类型（同 H.264 路径的实测结论：
        // 只有默认类型时 MS 解码器无限缓冲输入、ProcessOutput 恒 NEED_MORE_INPUT）。
        // 尺寸变化时重建内部 MFT（热切换后持续 NEED_MORE_INPUT 的已知行为），
        // 但保留同一个 HevcDecoder/网络会话。
        if let Some((w, h)) = super::sps_hevc::frame_size(&input) {
            if self.output_type_set && (w, h) != (self.width, self.height) {
                tracing::info!(
                    "HEVC SPS 尺寸变化 {}x{} → {w}x{h}，重建解码 MFT",
                    self.width,
                    self.height,
                );
                let mut replacement = Self::new()?;
                replacement.param_sets = self.param_sets.clone();
                *self = replacement;
            }
            if !self.output_type_set {
                self.configure_for_size(w, h)?;
            }
        }
        if !self.output_type_set {
            // 尚无尺寸信息（SPS 未到/不可解析）：等待下一帧。
            return Ok(None);
        }

        let sample = make_input_sample(
            &input,
            self.frame_index * DEFAULT_FRAME_DURATION_100NS,
            DEFAULT_FRAME_DURATION_100NS,
        )?;
        self.frame_index += 1;
        match unsafe { self.transform.ProcessInput(0, &sample, 0) } {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_NOTACCEPTING => {}
            Err(e) => {
                return Err(HermitixError::Media(format!(
                    "HEVC 解码器 ProcessInput 失败: {e}"
                )));
            }
        }

        // 排空到 NEED_MORE_INPUT，返回最新帧（M2-T03 延迟策略同 H.264）。
        let mut latest: Option<(u32, u32, Vec<u8>)> = None;
        for _attempt in 0..8 {
            let out_sample = if self.out_provides {
                None
            } else {
                Some(make_output_sample(self.out_cb_size, self.out_alignment)?)
            };
            let mut buf = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(out_sample),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status: u32 = 0;
            match unsafe { self.transform.ProcessOutput(0, &mut buf, &mut status) } {
                Ok(()) => {
                    let out = buf[0].pSample.take();
                    let sample = match out {
                        Some(s) => s,
                        None => continue,
                    };
                    let (w, h) = self.output_size()?;
                    if w == 0 || h == 0 {
                        continue;
                    }
                    let mut bgra = sample_p010_to_bgra(&sample, w, h, self.out_stride)?;
                    if bgra.is_empty() {
                        continue;
                    }
                    if (w, h) != (self.width, self.height) {
                        if w < self.width || h < self.height {
                            return Err(HermitixError::Media(format!(
                                "解码输出 {w}x{h} 小于可见尺寸 {}x{}",
                                self.width, self.height,
                            )));
                        }
                        let visible_row = (self.width * 4) as usize;
                        let mut cropped = Vec::with_capacity(visible_row * self.height as usize);
                        for row in bgra
                            .chunks_exact((w * 4) as usize)
                            .take(self.height as usize)
                        {
                            cropped.extend_from_slice(&row[..visible_row]);
                        }
                        bgra = cropped;
                    }
                    latest = Some((self.width, self.height, bgra));
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(latest),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.output_type_set = false;
                    if self.renegotiate_output_type().is_err() {
                        return Ok(latest);
                    }
                }
                Err(e) => {
                    return Err(HermitixError::Media(format!(
                        "HEVC 解码器 ProcessOutput 失败: {e}"
                    )));
                }
            }
        }
        Ok(latest)
    }

    /// 按 SPS 解析出的可见尺寸配置输入/输出类型；输出后裁剪非 16 对齐余量。
    fn configure_for_size(&mut self, w: u32, h: u32) -> Result<()> {
        if self.output_type_set && self.width == w && self.height == h {
            return Ok(());
        }
        if self.output_type_set {
            let _ = unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) };
        }
        let in_mt = unsafe { MFCreateMediaType() }
            .map_err(|e| HermitixError::Media(format!("创建解码输入类型失败: {e}")))?;
        let out_mt = unsafe { MFCreateMediaType() }
            .map_err(|e| HermitixError::Media(format!("创建解码输出类型失败: {e}")))?;
        // HEVC 的可见尺寸即 SPS 声称尺寸（裁剪窗口已在解析时扣除）；若解码器
        // 拒绝显式尺寸输入类型，回退无尺寸协商（由其按 SPS 自行接管）。
        let with_size: Result<()> = unsafe {
            set_video_type(&in_mt, MFVideoFormat_HEVC, w, h, DEFAULT_FPS).and_then(|()| {
                self.transform
                    .SetInputType(0, &in_mt, 0)
                    .map_err(|e| HermitixError::Media(format!("设置 HEVC 解码输入类型失败: {e}")))
            })
        };
        if with_size.is_err() {
            tracing::info!("HEVC 解码器拒绝显式尺寸输入类型 {w}x{h}，回退无尺寸协商");
            unsafe {
                set_video_type(&in_mt, MFVideoFormat_HEVC, 0, 0, DEFAULT_FPS)?;
                self.transform.SetInputType(0, &in_mt, 0).map_err(|e| {
                    HermitixError::Media(format!("设置 HEVC 解码输入类型（无尺寸）失败: {e}"))
                })?;
            }
        }
        unsafe {
            set_video_type(&out_mt, MFVideoFormat_P010, w, h, DEFAULT_FPS)?;
            self.transform.SetOutputType(0, &out_mt, 0).map_err(|e| {
                HermitixError::Media(format!("按尺寸 {w}x{h} 设置 P010 输出类型失败: {e}"))
            })?;
        }
        self.width = w;
        self.height = h;
        self.output_type_set = true;
        // 同步刷新输出分配策略与字节步距。
        if let Ok(info) = unsafe { self.transform.GetOutputStreamInfo(0) } {
            self.out_provides = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
            self.out_cb_size = info.cbSize.max(w * h * 3 + 4096);
            self.out_alignment = info.cbAlignment;
        }
        // 优先读 MFT 声明的默认步距（MF_MT_DEFAULT_STRIDE，硬解对齐常见 128）；
        // 不可用或小于紧凑值时按紧凑排布（软解 MFT 的常见输出）。
        self.out_stride = self.query_default_stride().unwrap_or(0);
        Ok(())
    }

    /// 查询当前输出类型的默认字节步距（Y 平面）；无声明返回 None。
    fn query_default_stride(&self) -> Option<usize> {
        let mt = unsafe { self.transform.GetOutputCurrentType(0) }.ok()?;
        let stride = unsafe { mt.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.ok()? as usize;
        if stride == 0 {
            return None;
        }
        Some(stride)
    }

    /// STREAM_CHANGE 后重新协商输出类型：遍历可用类型列表，选与输入流尺寸
    /// 匹配的 P010 类型。
    fn renegotiate_output_type(&mut self) -> Result<()> {
        let stream_size = unsafe { self.transform.GetInputCurrentType(0) }
            .ok()
            .and_then(|mt| unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) }.ok())
            .map(|p| ((p >> 32) as u32, p as u32))
            .unwrap_or((0, 0));
        for idx in 0..8u32 {
            let mt = match unsafe { self.transform.GetOutputAvailableType(0, idx) } {
                Ok(mt) => mt,
                Err(_) => break,
            };
            // 只接受 P010（10bit 输出）——HDR 链不降级 NV12。
            let sub = match unsafe { mt.GetGUID(&MF_MT_SUBTYPE) } {
                Ok(g) => g,
                Err(_) => continue,
            };
            if sub != MFVideoFormat_P010 {
                continue;
            }
            let size = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) }
                .ok()
                .map(|p| ((p >> 32) as u32, p as u32));
            let (w, h) = match size {
                Some((w, h)) if w > 0 && h > 0 => (w, h),
                _ => continue,
            };
            if stream_size == (0, 0) || stream_size == (w, h) {
                unsafe { self.transform.SetOutputType(0, &mt, 0) }
                    .map_err(|e| HermitixError::Media(format!("重协商 P010 输出类型失败: {e}")))?;
                self.output_type_set = true;
                if let Ok(info) = unsafe { self.transform.GetOutputStreamInfo(0) } {
                    self.out_provides =
                        info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
                    self.out_cb_size = info.cbSize.max(w * h * 3 + 4096);
                    self.out_alignment = info.cbAlignment;
                }
                self.out_stride = self.query_default_stride().unwrap_or(0);
                return Ok(());
            }
        }
        Err(HermitixError::Media("未找到匹配的 P010 输出类型".into()))
    }

    /// 当前输出尺寸（SPS 解析后可查）。
    fn output_size(&self) -> Result<(u32, u32)> {
        let mt = unsafe { self.transform.GetOutputCurrentType(0) }
            .map_err(|e| HermitixError::Media(format!("查询输出类型失败: {e}")))?;
        let packed = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) }
            .map_err(|e| HermitixError::Media(format!("查询输出尺寸失败: {e}")))?;
        Ok(((packed >> 32) as u32, packed as u32))
    }
}

impl VideoDecoder for HevcDecoder {
    fn decode(&mut self, data: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>> {
        let annexb = annexb::lp_to_annexb(data);
        if annexb.is_empty() {
            return Ok(None);
        }
        self.decode_inner(&annexb)
    }

    fn name(&self) -> String {
        "HEVC Main10（Media Foundation）".into()
    }
}

/// 枚举并激活第一个可用的 H.264 解码器 MFT（输出 NV12，跳过异步 MFT）。
/// 返回 (transform, activate, name)：activate 与 transform 同生命周期持有，语义同 activate_encoder。
/// 枚举并激活第一个可用的 H.264 解码器 MFT。
/// 前置条件：调用方已 MFStartup（MfPlatformGuard 存活）；activate 语义同 activate_encoder。
fn activate_decoder() -> Result<(IMFTransform, IMFActivate, String)> {
    let in_type = reg_type(MFMediaType_Video, MFVideoFormat_H264);
    let out_type = reg_type(MFMediaType_Video, MFVideoFormat_NV12);
    let mut arr: *mut Option<IMFActivate> = ptr::null_mut();
    let mut count: u32 = 0;
    let ok = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_ALL | MFT_ENUM_FLAG_SYNCMFT,
            Some(&in_type),
            Some(&out_type),
            &mut arr,
            &mut count,
        )
    };
    if ok.is_err() || count == 0 || arr.is_null() {
        return Err(HermitixError::Media("未找到 H.264 解码器".into()));
    }
    let mut found: Option<(IMFTransform, IMFActivate, String)> = None;
    unsafe {
        let slice = std::slice::from_raw_parts_mut(arr, count as usize);
        for slot in slice.iter_mut() {
            let act = match slot.take() {
                Some(a) => a,
                None => continue,
            };
            let name = friendly_name(&act).unwrap_or_else(|| "H.264 解码器".into());
            match act.ActivateObject() {
                Ok(t) => {
                    if is_async_transform(&t) {
                        tracing::info!("跳过异步解码 MFT（同步管线不支持）: {name}");
                        drop(t);
                        continue;
                    }
                    let kept = act.clone();
                    found = Some((t, kept, name));
                    drop(act);
                    break;
                }
                Err(e) => {
                    drop(act);
                    tracing::warn!("激活 H.264 解码器 {name} 失败: {e}");
                }
            }
        }
        release_activators(slice);
        CoTaskMemFree(Some(arr as *const _));
    }
    found.ok_or_else(|| HermitixError::Media("未找到可用的同步 H.264 解码器".into()))
}

/// 设置视频媒体类型（输入/输出通用）。
unsafe fn set_video_type(
    mt: &IMFMediaType,
    sub: windows::core::GUID,
    w: u32,
    h: u32,
    fps: u32,
) -> Result<()> {
    mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
        .map_err(|e| HermitixError::Media(format!("设置主类型失败: {e}")))?;
    mt.SetGUID(&MF_MT_SUBTYPE, &sub)
        .map_err(|e| HermitixError::Media(format!("设置子类型失败: {e}")))?;
    // MF 视频 MFT（含 Windows 软件 H.264 编解码器）要求渐进式隔行模式。
    mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
        .map_err(|e| HermitixError::Media(format!("设置隔行模式失败: {e}")))?;
    if w > 0 && h > 0 {
        mt.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)
            .map_err(|e| HermitixError::Media(format!("设置帧尺寸失败: {e}")))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)
            .map_err(|e| HermitixError::Media(format!("设置帧率失败: {e}")))?;
    }
    Ok(())
}

/// 用内存数据建 IMFSample（单缓冲，带时间戳）。
fn make_input_sample(data: &[u8], time_100ns: i64, duration_100ns: i64) -> Result<IMFSample> {
    let sample = unsafe { MFCreateSample() }
        .map_err(|e| HermitixError::Media(format!("创建样本失败: {e}")))?;
    let buffer = unsafe { MFCreateMemoryBuffer(data.len() as u32) }
        .map_err(|e| HermitixError::Media(format!("创建内存缓冲失败: {e}")))?;
    unsafe {
        let mut ptr: *mut u8 = ptr::null_mut();
        let mut cur: u32 = 0;
        buffer
            .Lock(&mut ptr, None, Some(&mut cur))
            .map_err(|e| HermitixError::Media(format!("锁定缓冲失败: {e}")))?;
        if !ptr.is_null() {
            ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        }
        buffer
            .Unlock()
            .map_err(|e| HermitixError::Media(format!("解锁缓冲失败: {e}")))?;
        buffer
            .SetCurrentLength(data.len() as u32)
            .map_err(|e| HermitixError::Media(format!("设置缓冲长度失败: {e}")))?;
        sample
            .AddBuffer(&buffer)
            .map_err(|e| HermitixError::Media(format!("样本添加缓冲失败: {e}")))?;
        // 时间戳恒设（含 0）：MF 编码器要求每个输入样本都有时间戳（MF_E_NO_SAMPLE_TIMESTAMP）。
        sample
            .SetSampleTime(time_100ns)
            .map_err(|e| HermitixError::Media(format!("设置样本时间戳失败: {e}")))?;
        sample
            .SetSampleDuration(duration_100ns)
            .map_err(|e| HermitixError::Media(format!("设置样本时长失败: {e}")))?;
    }
    Ok(sample)
}

/// 预分配输出样本（MFT 不自分配时调用方提供）：带 cb_size 字节的内存缓冲，
/// 尺寸按 MFT 要求向上取整到 cbAlignment。
fn make_output_sample(cb_size: u32, cb_alignment: u32) -> Result<IMFSample> {
    let aligned = if cb_alignment > 0 {
        cb_size.div_ceil(cb_alignment) * cb_alignment
    } else {
        cb_size
    };
    let sample = unsafe { MFCreateSample() }
        .map_err(|e| HermitixError::Media(format!("创建输出样本失败: {e}")))?;
    let buffer = unsafe { MFCreateMemoryBuffer(aligned.max(1)) }
        .map_err(|e| HermitixError::Media(format!("创建输出缓冲失败: {e}")))?;
    unsafe { sample.AddBuffer(&buffer) }
        .map_err(|e| HermitixError::Media(format!("输出样本添加缓冲失败: {e}")))?;
    Ok(sample)
}

/// H.264 编码输出样本 → Annex-B（LP 前缀转换）。
fn sample_to_annexb(sample: &IMFSample) -> Result<Vec<u8>> {
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }
        .map_err(|e| HermitixError::Media(format!("合并输出缓冲失败: {e}")))?;
    let len = unsafe { buffer.GetCurrentLength() }
        .map_err(|e| HermitixError::Media(format!("读取输出长度失败: {e}")))?
        as usize;
    let mut ptr: *mut u8 = ptr::null_mut();
    unsafe { buffer.Lock(&mut ptr, None, None) }
        .map_err(|e| HermitixError::Media(format!("锁定输出缓冲失败: {e}")))?;
    let data = unsafe { std::slice::from_raw_parts(ptr, len) };
    let annexb = annexb::lp_to_annexb(data);
    unsafe { buffer.Unlock() }
        .map_err(|e| HermitixError::Media(format!("解锁输出缓冲失败: {e}")))?;
    Ok(annexb)
}

/// NV12 输出样本 → BGRA8。
fn sample_nv12_to_bgra(sample: &IMFSample, w: u32, h: u32) -> Result<Vec<u8>> {
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }
        .map_err(|e| HermitixError::Media(format!("合并解码缓冲失败: {e}")))?;
    let len = unsafe { buffer.GetCurrentLength() }
        .map_err(|e| HermitixError::Media(format!("读取解码长度失败: {e}")))?
        as usize;
    let mut ptr: *mut u8 = ptr::null_mut();
    unsafe { buffer.Lock(&mut ptr, None, None) }
        .map_err(|e| HermitixError::Media(format!("锁定解码缓冲失败: {e}")))?;
    let data = unsafe { std::slice::from_raw_parts(ptr, len) };
    let y_size = (w * h) as usize;
    let out = if data.len() >= y_size {
        let y = &data[..y_size];
        let uv = &data[y_size..];
        nv12::nv12_to_bgra(y, uv, w, h)
    } else {
        Vec::new()
    };
    unsafe { buffer.Unlock() }
        .map_err(|e| HermitixError::Media(format!("解锁解码缓冲失败: {e}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_encoding_settings_match_current_behavior() {
        // v0.4.0.1：默认帧率 20 → 30（跟手性），其余沿用估算语义。
        assert_eq!(DEFAULT_FPS, 30);
        assert_eq!(DEFAULT_BITRATE_KBPS, 0);
        assert_eq!(frame_duration_100ns(DEFAULT_FPS), 333_333);
        assert_eq!(bitrate_bps(1280, 720, 80, DEFAULT_BITRATE_KBPS), 3_686_400);
        assert_eq!(bitrate_bps(320, 240, 80, DEFAULT_BITRATE_KBPS), 1_000_000);
    }

    #[test]
    fn explicit_encoding_settings_are_clamped_and_override_estimation() {
        assert_eq!(clamp_fps(0), 1);
        assert_eq!(clamp_fps(30), 30);
        assert_eq!(clamp_fps(241), 240);
        assert_eq!(frame_duration_100ns(30), 333_333);

        assert_eq!(clamp_bitrate_kbps(0), 0);
        assert_eq!(clamp_bitrate_kbps(1), 500);
        assert_eq!(clamp_bitrate_kbps(2_000), 2_000);
        assert_eq!(clamp_bitrate_kbps(100_001), 100_000);
        assert_eq!(bitrate_bps(1280, 720, 80, 2_000), 2_000_000);
    }

    #[test]
    fn h264_level_follows_resolution_and_frame_rate() {
        assert_eq!(h264_level(1280, 720, 30), 31);
        assert_eq!(h264_level(1920, 1080, 30), 40);
        assert_eq!(h264_level(1920, 1080, 60), 42);
        assert_eq!(h264_level(2560, 1440, 60), 51);
        assert_eq!(h264_level(3840, 2160, 60), 52);
        assert_eq!(h264_level(7680, 4320, 30), 60);
        // 超出标准 6.2 能力时仍返回明确的最大 Level，由真实 MFT 拒绝并触发兼容回退。
        assert_eq!(h264_level(7680, 4320, 240), 62);
    }
}
