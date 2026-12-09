//! mf 的mf/hevc_dec段（按规则 22 从 mf.rs 拆出）。

use super::*;
// crate 根的兄弟模块（原 mf.rs 的 use super::X 就是这些）。
use crate::annexb;
use crate::decoder::VideoDecoder;
use crate::nv12;
use crate::p010;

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
pub(crate) fn sample_p010_to_bgra(
    sample: &IMFSample,
    w: u32,
    h: u32,
    stride: usize,
) -> Result<Vec<u8>> {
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
    let s = if stride >= min_stride {
        stride
    } else {
        min_stride
    };
    let y_len = h * s;
    let uv_len = h.div_ceil(2) * s;
    let out = if data.len() >= y_len + uv_len {
        p010::p010_to_bgra(
            &data[..y_len],
            &data[y_len..y_len + uv_len],
            w as u32,
            h as u32,
            s,
            s,
        )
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
        if let Some((w, h)) = crate::sps_hevc::frame_size(&input) {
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
pub(crate) fn activate_decoder() -> Result<(IMFTransform, IMFActivate, String)> {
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
pub(crate) unsafe fn set_video_type(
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
pub(crate) fn make_input_sample(
    data: &[u8],
    time_100ns: i64,
    duration_100ns: i64,
) -> Result<IMFSample> {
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
pub(crate) fn make_output_sample(cb_size: u32, cb_alignment: u32) -> Result<IMFSample> {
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
pub(crate) fn sample_to_annexb(sample: &IMFSample) -> Result<Vec<u8>> {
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
pub(crate) fn sample_nv12_to_bgra(sample: &IMFSample, w: u32, h: u32) -> Result<Vec<u8>> {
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
