//! mf 的mf/h264段（按规则 22 从 mf.rs 拆出）。

use super::*;
// crate 根的兄弟模块（原 mf.rs 的 use super::X 就是这些）。
use crate::annexb;
use crate::decoder::VideoDecoder;
use crate::encoder::VideoEncoder;
use crate::nv12;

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
pub(crate) const HEVC_PROFILE_MAIN10: u32 = 2;

/// 异步 MFT 事件等待上限：超出即判编码器异常（上层回退 CPU/JPG 兜底），
/// 绝不在帧循环里无限阻塞。正常低延迟硬件编码器的事件往返在毫秒级。
pub(crate) const ASYNC_MFT_EVENT_TIMEOUT: Duration = Duration::from_secs(5);

/// 异步 MFT 事件种类（MSDN「异步 MFT」客户端模型只需要这两类：
/// METransformNeedInput=MFT 可收输入 / METransformHaveOutput=MFT 有输出）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AsyncMftEvent {
    NeedInput,
    HaveOutput,
    Other,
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
        if let Some((w, h)) = crate::sps::frame_size(&input) {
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
pub(crate) fn activate_decoder_hevc() -> Result<(IMFTransform, IMFActivate, String)> {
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
