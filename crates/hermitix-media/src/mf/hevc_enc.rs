//! mf 的mf/hevc_enc段（按规则 22 从 mf.rs 拆出）。

use super::*;
// crate 根的兄弟模块（原 mf.rs 的 use super::X 就是这些）。
use crate::encoder::VideoEncoder;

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
                HermitixError::Media(format!(
                    "设置 HEVC 编码器输出类型失败（{w}x{h} Main10）: {e}"
                ))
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
            let _ = unsafe { attrs.SetUINT32(&CODECAPI_AVEncVideoForceKeyFrame, force as u32) };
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
                    .map_err(|e| {
                        HermitixError::Media(format!("HEVC 编码器 ProcessInput 失败: {e}"))
                    })?;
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
pub(crate) fn h264_level(width: u32, height: u32, fps: u32) -> u32 {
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
