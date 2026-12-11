//! runtime 的 host_gpu 段（按规则 22 拆出）。

use super::*;

/// GPU Host 管线（Windows，Tier1/Tier2）：DXGI 捕获器 + VideoProcessor 转换器 +
/// MF 编码器（SDR=H.264/NV12，HDR=HEVC Main10/P010，R1 v0.7）。
/// `texture` = Tier1 纹理直送；false = Tier2 读回（编码器非 D3D-aware）。
/// 分辨率变化时重建转换器（编码器按尺寸自动重配）。
#[cfg(windows)]
pub(crate) struct HostGpu {
    pub(crate) dx: DxgiCapturer,
    pub(crate) conv: Option<GpuConverter>,
    pub(crate) in_size: (u32, u32),
    pub(crate) out_size: (u32, u32),
    /// 期望的桌面纹理格式（HDR=R10G10B10A2 / SDR=BGRA）；与帧格式不一致
    /// （HDR 开关切换）即整管重建重协商编码链。
    pub(crate) in_format: DXGI_FORMAT,
    pub(crate) encoder: GpuEncoder,
    pub(crate) texture: bool,
    /// R1 v0.7：本管线是否为 HDR（HEVC Main10 + P010）链。
    pub(crate) hdr: bool,
    /// HDR mastering 峰值亮度（尼特；SDR 为 None）。FrameMeta 的
    /// max_luminance_nits 数据源（启动时取一次——会话内重取无意义）。
    pub(crate) max_luminance: Option<u32>,
    /// R6 P1：解析后的推流源显示器索引（CPU 保活帧采集用，与主推流同屏）。
    pub(crate) monitor_index: u32,
    /// R6 P2（v0.11）：复制模式（FrameMeta mirror 标记；SDR 帧也挂尾随段）。
    pub(crate) mirror: bool,
    /// 实际生效的 DXGI 适配器/输出索引（v0.3.2 自动切换后可能与设置不同，
    /// 供状态播报与排查）。
    pub(crate) adapter_index: u32,
    pub(crate) output_index: u32,
    /// 适配器自动切换说明（用户所选项不可用时由 start_gpu_pipe 填入）。
    pub(crate) switch_note: Option<String>,
}

/// GPU 管线编码器：SDR H.264 与 HDR HEVC Main10 双链（R1 v0.7）。
/// 编码链只在管线启动/重建时定档（会话内不变——HDR 开关切换走整管重建）。
#[cfg(windows)]
pub(crate) enum GpuEncoder {
    H264(H264Encoder),
    Hevc(HevcMain10Encoder),
}

#[cfg(windows)]
impl GpuEncoder {
    pub(crate) fn enable_d3d(&mut self, device: &ID3D11Device) -> bool {
        match self {
            GpuEncoder::H264(e) => e.enable_d3d(device),
            GpuEncoder::Hevc(e) => e.enable_d3d(device),
        }
    }

    pub(crate) fn name(&self) -> String {
        match self {
            GpuEncoder::H264(e) => e.name(),
            GpuEncoder::Hevc(e) => e.name(),
        }
    }

    /// 本编码器对应的线格式 kind（客户端按 kind 字节切解码器）。
    pub(crate) fn media_kind(&self) -> MediaKind {
        match self {
            GpuEncoder::H264(_) => MediaKind::H264,
            GpuEncoder::Hevc(_) => MediaKind::H265,
        }
    }

    /// Tier1：纹理直送编码（NV12 或 P010 纹理，取决于档位）。
    pub(crate) fn encode_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        w: u32,
        h: u32,
    ) -> Result<Vec<u8>> {
        match self {
            GpuEncoder::H264(e) => e.encode_texture(texture, w, h),
            GpuEncoder::Hevc(e) => e.encode_texture(texture, w, h),
        }
    }

    /// Tier2 SDR：NV12 读回 → CPU 样本编码。
    pub(crate) fn encode_nv12(&mut self, bytes: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
        match self {
            GpuEncoder::H264(e) => e.encode_nv12(bytes, w, h),
            GpuEncoder::Hevc(_) => Err(HermitixError::Media(
                "HEVC 链不接受 NV12 输入（应为 P010）".into(),
            )),
        }
    }

    /// Tier2 HDR：P010 读回 → CPU 样本编码。
    pub(crate) fn encode_p010(&mut self, bytes: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
        match self {
            GpuEncoder::H264(_) => Err(HermitixError::Media(
                "H.264 链不接受 P010 输入（应为 NV12）".into(),
            )),
            GpuEncoder::Hevc(e) => e.encode_p010(bytes, w, h),
        }
    }
}

#[cfg(windows)]
impl HostGpu {
    /// 探测并组装 GPU 管线；任一级不可用即 Err（上层回退 CPU 路径）。
    /// `adapter_index`/`output_index` 由 `start_gpu_pipe` 按 `gpu_adapter_plan`
    /// 裁决后传入——用户所选无桌面输出（虚拟显示驱动命中）时可能不是设置里的值。
    /// `hdr` = HDR 链（R1 v0.7）：DXGI 请求 R10 桌面格式 + VP 输出 P010 +
    /// HEVC Main10 编码；false = SDR（BGRA→NV12→H.264，v0.6 行为）。
    /// `protocol_v2`（R6 P2 v0.11）：FrameMeta 尾随段载体裁决（mirror 标记
    /// 只在 v2 端挂）。管线参数直传（共享句柄/停止标志），按管线惯例放行。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start(
        mut encoder: GpuEncoder,
        settings: &VideoSettings,
        adapter_index: u32,
        output_index: u32,
        switch_note: Option<String>,
        monitor_index: u32,
        hdr: bool,
        protocol_v2: bool,
    ) -> Result<Self> {
        let mut dx = DxgiCapturer::new_with_adapter_output(adapter_index, output_index, hdr)?;
        // R6 P2（v0.11）：复制模式 = 推流源恒主屏 + 帧头 mirror 标记；
        // 协议 < v2 的端不解析 FrameMeta，标记无意义——保持旧行为。
        let mirror = settings.screen_mode == ScreenMode::Mirror && protocol_v2;
        let in_size = dx.current_size();
        let out_size = target_size_for(in_size.0, in_size.1, settings);
        let texture = encoder.enable_d3d(dx.d3d_device());
        let conv = GpuConverter::new(
            dx.d3d_device(),
            dx.d3d_context(),
            in_size.0,
            in_size.1,
            out_size.0,
            out_size.1,
            hdr,
        )?;
        // HDR mastering 峰值亮度：启动时取一次供 FrameMeta 用（会话内不变）。
        let max_luminance = if hdr {
            hermitix_capture::dxgi::output_hdr_max_luminance(adapter_index, output_index)
        } else {
            None
        };
        Ok(Self {
            dx,
            conv: Some(conv),
            in_size,
            out_size,
            in_format: expected_desktop_format(hdr),
            encoder,
            texture,
            hdr,
            max_luminance,
            monitor_index,
            mirror,
            adapter_index,
            output_index,
            switch_note,
        })
    }
}

/// GPU 管线**首帧上限** ✓（D-02a ✓）：超过此时限仍未交出首帧 ✓ → 交回 CPU 兜底 ✓。
/// 取值依据：客户端首帧宽限 10 s ✓（`GUIDE_FIRST_FRAME_GRACE` 常规档 ✓）——
/// 主机必须**留足余量**在客户端放弃前交出画面 ✓，否则用户观感是「连上了却没画面」✓。
#[cfg(windows)]
pub(crate) const GPU_FIRST_FRAME_DEADLINE: Duration = Duration::from_secs(4);

/// GPU 静止桌面「保活帧」重发间隔：活跃观看端在静止期间至少每 2s
/// 收到一次当前画面（防丢包/解码器漂移；桌面一旦变化即恢复正常推流）。
#[cfg(windows)]
pub(crate) const STANDBY_REFRESH: Duration = Duration::from_secs(2);

/// 静止期保活帧触发判定（纯函数，单测覆盖）：对端活跃且满足其一——
/// ① `peer_newer`：对端活动比上次保活新（新观看端接入，需首帧）；
/// ② 距上次保活已超过 `STANDBY_REFRESH`（周期性重同步）。
/// 对端不活跃（无观看端/已 stale）时不补发——没人看就不采。
#[cfg(windows)]
pub(crate) fn standby_refresh_due(
    peer_active: bool,
    peer_newer: bool,
    since_refresh: Option<Duration>,
) -> bool {
    if !peer_active {
        return false;
    }
    peer_newer || since_refresh.is_none_or(|d| d >= STANDBY_REFRESH)
}

/// GPU Host 主循环：取 GPU 桌面纹理 → VP 转换 NV12 → MF 编码 → 加密分片发送。
/// 桌面纹理的 DXGI 生命周期约束：VP Blt 与编码必须在 release_frame 前完成
/// （resource 纹理仅在两次 ReleaseFrame 之间有效）。
/// v0.5.3 静止期保活帧：桌面完全静止时 DXGI 桌面复制无帧可吐（Ok(None)），
/// 观看端恰在此刻接入会黑屏等到画面变化——静止分支借 CPU(GDI) 补发当前
/// 画面（BitBlt 不依赖画面变化），随后继续 GPU 待机（只补发不常采）。
#[cfg(windows)]
// 线程管线参数直传（共享句柄/停止标志/设置表），拆结构体无行为收益，按管线惯例放行。
#[allow(clippy::too_many_arguments)]
pub(crate) fn host_gpu_loop(
    mut pipe: HostGpu,
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    // 共享产帧下无「单会话存活时钟」✓（会话存活判定归会话侧 ✓）→ None = 不判 ✓。
    last_seen: Option<Arc<AtomicU64>>,
    // S5：共享产帧的总线 ✓。
    bus: &Arc<crate::runtime::frame_bus::FrameBus>,

    settings: VideoSettings,
    tx: &async_channel::Sender<UiMessage>,
    video_settings: Arc<Mutex<VideoSettings>>,
    demoted: Arc<Mutex<Vec<u32>>>,
) -> Result<CaptureFlow> {
    let interval = Duration::from_millis(1000 / settings.fps.clamp(1, 240) as u64);

    // R1 P1：HDR 桌面实况按 GPU 管线实际生效的 DXGI（适配器，输出）每秒
    // 重探——自动切换后与设置值可能不同（探测失败保守按 SDR）。
    // R1 P2：编码链档位由管线裁决（pipe.hdr）决定：HDR 桌面 + 对端能力
    // 齐备 → HEVC Main10；否则 SDR 8bit。桌面 HDR 但链为 SDR 时如实注明。
    #[cfg(windows)]
    let hdr_detect: Box<dyn Fn() -> String + Send> = {
        let adapter = pipe.adapter_index;
        let output = pipe.output_index;
        let chain_hdr = pipe.hdr;
        Box::new(move || {
            hdr_line(
                hermitix_capture::dxgi::output_hdr_active(adapter, output),
                chain_hdr,
            )
        })
    };
    #[cfg(not(windows))]
    let hdr_detect: Box<dyn Fn() -> String + Send> = Box::new(|| String::new());
    // S5：产帧侧**只发布** ✓；编码器名与 HDR 实况挂总线 ✓（会话侧统计取用 ✓）。
    bus.set_producer_info(&pipe.encoder.name(), &(hdr_detect)());
    let mut last_hdr_refresh = Instant::now();
    let caps = hermitix_media::encoder_capabilities().join(" / ");
    let path = if pipe.texture {
        "GPU 纹理直送"
    } else {
        "GPU VP 转换 + NV12 回读"
    };
    let _ = tx.send_blocking(UiMessage::Status(format!(
        "加密捕获开始: {}x{}，{}，编码器 {}（显卡 #{}，能力: {}；会话环境: {}）{}",
        pipe.out_size.0,
        pipe.out_size.1,
        path,
        pipe.encoder.name(),
        pipe.adapter_index,
        caps,
        crate::winsession::session_kind(),
        pipe.switch_note
            .as_deref()
            .map(|n| format!("——{n}"))
            .unwrap_or_default()
    )));
    let mut frames_since_encode: u64 = 0;
    let mut last_encode_out = Instant::now();
    let mut last_texture_seen = Instant::now();
    let mut idle_hint_sent = false;
    // v0.5.3 静止期保活帧状态：CPU 捕获器/编码器惰性创建，桌面静止期间复用；
    // refreshed_seen 记录上次保活时见到的对端活动量（更小值 = 期间有新活动）。
    let mut standby: Option<(Capturer, Box<dyn VideoEncoder>)> = None;
    let mut standby_refreshed_seen: u64 = last_seen
        .as_ref()
        .map(|v| v.load(Ordering::Relaxed))
        .unwrap_or(0);
    let mut standby_last_refresh: Option<Instant> = None;
    // GPU 路径周期性纯色质检（v0.3.2）：Tier1 零 CPU 设计无法逐帧校验，
    // 每 2s 借一帧 staging 只读采样（frame_is_uniform），连续纯色 ≥2s 告警
    // 一次、画面恢复即复位；借帧失败/超时不影响主管线（桌面静止无帧不算）。
    let mut uniform_probe_at = Instant::now();
    let mut uniform_since: Option<std::time::Instant> = None;
    let mut uniform_alerted = false;
    // D-02a：GPU **首帧上限** ✓ —— 客户端首帧宽限只有 10 s ✓（types.rs GUIDE_FIRST_FRAME_GRACE 常规档 ✓），
    // 而 DXGI 桌面复制在「无新画面 / 远程会话 / 驱动异常」时可能**迟迟不吐首帧** ✓。
    // 不限时的话 ✓：客户端先放弃并断开 ✓ → 主机还在推流 ✓ → 用户观感=「连上了却没画面」✓。
    // ⇒ GPU 管线必须在**上限内**交出首帧 ✓，否则交回 CPU 兜底 ✓（CPU 首帧是即时的 ✓）。
    let gpu_started = Instant::now();
    let mut gpu_first_frame_done = false;
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        // D-02a：首帧超时 → 交回 CPU 兜底 ✓（不拖过客户端宽限 ✓）。
        if !gpu_first_frame_done && gpu_started.elapsed() >= GPU_FIRST_FRAME_DEADLINE {
            return Err(HermitixError::Capture(format!(
                "GPU 管线 {:.1}s 未交出首帧",
                GPU_FIRST_FRAME_DEADLINE.as_secs_f32()
            )));
        }
        if settings_changed(&video_settings, &settings) {
            let _ = tx.send_blocking(UiMessage::Status(
                "视频设置已变化，正在重建 GPU 管线（客户端保持连接）".into(),
            ));
            return Ok(CaptureFlow::Reconfigure);
        }
        // 周期性纯色质检：v0.3.4 起双链采样——
        // ① 内容链（VP→NV12→BGRA，即 Tier2 编码实际喂的像素）：权威信号；
        //    原始 BGRA 桌面纹理顺带采样，用于区分「桌面本身纯色（远端/锁屏）」
        //    与「转换链损坏（VP 源矩形空渲染等中间层缺陷）」。
        // v0.3.3 及以前只读原始 BGRA，对中间层纯色完全失明（现场：主机日志
        // 无任何告警，客户端与本机预览却全纯色——VP 空源矩形实锤，见 gpu.rs）。
        if uniform_probe_at.elapsed() >= Duration::from_secs(2) {
            uniform_probe_at = Instant::now();
            let raw = match pipe.dx.capture_bgra() {
                Ok(Some(bgra)) => {
                    let u = frame_is_uniform(&bgra);
                    pipe.dx.release_frame();
                    Some(u)
                }
                _ => {
                    pipe.dx.release_frame();
                    None // 超时无帧 = 桌面静止，不算纯色
                }
            };
            // 内容链：回读最近一次转换的输出 → BGRA（与 Tier2 编码实际喂的像素同源）。
            // HDR 链的 VP 输出是 P010（16bit 布局），NV12→BGRA 质检不适用——
            // 原文 BGRA（R10 桌面纹理，同样 4 字节/像素）采样仍照常生效。
            let chain = if pipe.hdr {
                None
            } else {
                pipe.conv.as_mut().and_then(|c| {
                    c.readback_nv12().ok().map(|(bytes, _)| {
                        let (tw, th) = pipe.out_size;
                        let y_len = (tw * th) as usize;
                        if bytes.len() >= y_len + y_len / 2 {
                            let bgra = hermitix_media::nv12::nv12_to_bgra(
                                &bytes[..y_len],
                                &bytes[y_len..y_len + y_len / 2],
                                tw,
                                th,
                            );
                            frame_is_uniform(&bgra)
                        } else {
                            true // 长度异常按坏处理
                        }
                    })
                })
            };
            // 判定以内容链为准：回读失败时退回原始 BGRA，再不行按静止不算。
            let sampled = match chain {
                Some(u) => Some(u),
                None => raw,
            };
            if sampled == Some(true) {
                let since = *uniform_since.get_or_insert_with(std::time::Instant::now);
                let uniform_ms = since.elapsed().as_millis() as u64;
                if !uniform_alerted && uniform_desktop_alert(uniform_ms) {
                    uniform_alerted = true;
                    let cause = if chain == Some(true) && raw == Some(false) {
                        "GPU 转换链（VideoProcessor→NV12）输出纯色——转换器异常（如 VP 源矩形空渲染），推给客户端的画面无效"
                    } else {
                        "所选显卡/输出可能未接到真实桌面（虚拟显示驱动常见），或桌面处于锁屏/冻屏"
                    };
                    let _ = tx.send_blocking(UiMessage::Status(format!(
                        "GPU 采集画面已持续 2 秒为纯色（显卡 #{} 输出 {}）——{cause}；请检查设置页「显卡/显示器」选择，画面本身在如实推流",
                        pipe.adapter_index, pipe.output_index
                    )));
                }
                // v0.3.3 第三层闭环：8s 仍纯色且还有未禁选候选 → 禁选当前适配器，
                // 交回外层换下一个候选（避免把无效画面一路推完整个会话）。
                if uniform_desktop_switch(uniform_ms) {
                    let alternatives = hermitix_capture::dxgi::enumerate_adapters();
                    let plan = hermitix_capture::dxgi::gpu_adapter_plan(
                        &alternatives,
                        settings.gpu_adapter,
                    );
                    let banned = demoted.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let next = plan
                        .candidates
                        .iter()
                        .copied()
                        .find(|a| !banned.contains(a) && *a != pipe.adapter_index);
                    if let Some(next_adapter) = next {
                        demoted
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(pipe.adapter_index);
                        let _ = tx.send_blocking(UiMessage::Status(format!(
                            "GPU 采集画面持续 8 秒为纯色（显卡 #{} 输出 {}）——试采证据判定该适配器未产出真实桌面（虚拟显示驱动/输出未激活常见），已禁选并自动切换到显卡 #{}",
                            pipe.adapter_index, pipe.output_index, next_adapter
                        )));
                        tracing::info!(
                            "GPU 运行期自动改选: #{} 连续 8s 纯色 → 禁选，改试 #{}",
                            pipe.adapter_index,
                            next_adapter
                        );
                        return Ok(CaptureFlow::Reconfigure);
                    }
                    // 无剩余候选：维持告警，不回灌死循环；文案提示已全部试过。
                    if !uniform_alerted {
                        uniform_alerted = true;
                        let _ = tx.send_blocking(UiMessage::Status(format!(
                            "GPU 采集画面持续为纯色（显卡 #{} 输出 {}）——全部候选适配器均已试采验证或纯色，当前会话不再自动改选；若正在进行向日葵/ToDesk 等远控，请结束远控会话后重试",
                            pipe.adapter_index, pipe.output_index
                        )));
                    }
                }
            } else {
                uniform_since = None;
                uniform_alerted = false;
            }
        }
        // 编码器卡死判定：有帧进来却编码不出才算卡死。静止桌面 DuplicateOutput
        // 本就周期性无帧（见 screen_activity 说明），frames_since_encode 不增长，
        // 不会误触回退——这是 v0.3.0 修复「看静止画面被踢到 CPU」的根因点。
        if gpu_encode_stuck(frames_since_encode, settings.fps, last_encode_out.elapsed()) {
            return Err(HermitixError::Capture(format!(
                "GPU 连续 {frames_since_encode} 帧无编码输出（编码器卡死），切换 CPU"
            )));
        }
        if let Some(seen) = &last_seen {
            if now_millis().saturating_sub(seen.load(Ordering::Relaxed)) > PEER_STALE_MS {
                let _ = tx.send_blocking(UiMessage::Status(
                    "客户端超时未活动，本会话结束——等待重连或新客户端…".into(),
                ));
                return Ok(CaptureFlow::Stop);
            }
        }
        let t0 = Instant::now();
        let tex = match pipe.dx.frame_texture() {
            Ok(Some(t)) => {
                frames_since_encode += 1;
                last_texture_seen = Instant::now();
                idle_hint_sent = false;
                t
            }
            Ok(None) => {
                // 桌面静止（正常语义，非故障）：降频轮询省 CPU，仅提示一次。
                if !idle_hint_sent && last_texture_seen.elapsed() >= Duration::from_secs(2) {
                    idle_hint_sent = true;
                    let _ = tx.send_blocking(UiMessage::Status(
                        "桌面静止，GPU 管线待机（不触发回退；画面变化即恢复推流）".into(),
                    ));
                }
                // v0.5.3 静止期保活帧：DXGI 复制在画面不变时无帧可吐，活跃
                // 观看端（尤其新接入）会黑屏等到画面变化。借 CPU(GDI BitBlt)
                // 补发当前桌面一帧，随后继续 GPU 待机——只补发不常采。
                let seen_now = last_seen
                    .as_ref()
                    .map(|v| v.load(Ordering::Relaxed))
                    .unwrap_or(0);
                let peer_active = now_millis().saturating_sub(seen_now) <= PEER_STALE_MS;
                let since_refresh = standby_last_refresh.map(|t| t.elapsed());
                if standby_refresh_due(
                    peer_active,
                    seen_now > standby_refreshed_seen,
                    since_refresh,
                ) {
                    if standby.is_none() {
                        match Capturer::new_for(settings.quality, pipe.monitor_index) {
                            Ok(cap) => {
                                // R4：保活帧编码器同样按档位选择；强制硬编不可用
                                // 时保活帧是尽力而为路径，仅记日志回落 JPEG。
                                let mut enc = match select_encoder(
                                    settings.video_encoder,
                                    settings.quality,
                                    settings.fps,
                                    settings.bitrate_kbps,
                                ) {
                                    Ok(enc) => enc,
                                    Err(e) => {
                                        tracing::warn!(
                                            "静止期保活帧：所选编码器不可用（{e}），保活帧改用 JPEG"
                                        );
                                        Box::new(hermitix_media::encoder::JpegEncoder::new(
                                            settings.quality,
                                        ))
                                    }
                                };
                                enc.set_keyframe_interval(keyframe_interval_frames(
                                    settings.keyframe_secs,
                                    settings.fps,
                                ));
                                standby = Some((cap, enc));
                            }
                            Err(e) => {
                                tracing::debug!("静止期保活帧：CPU 捕获器不可用（{e}），本周期跳过")
                            }
                        }
                    }
                    if let Some((cap, enc)) = standby.as_mut() {
                        // 新观看端接入（期间有新活动）→ 强制关键帧：H.264
                        // 解码器无 IDR 不出图，保活帧必须可当首帧用。
                        if seen_now > standby_refreshed_seen {
                            enc.request_keyframe();
                        }
                        match capture_cpu_frame(cap, &settings, None) {
                            Ok((rgba, w, h)) => match enc.encode(&rgba, w, h) {
                                Ok((kind, media)) if !media.is_empty() => {
                                    let payload = tag_payload(kind, &media);
                                    bus.publish(Arc::new(payload));
                                    standby_refreshed_seen = seen_now;
                                    standby_last_refresh = Some(Instant::now());
                                }
                                Ok(_) => {}
                                Err(e) => {
                                    tracing::debug!("静止期保活帧编码失败（{e}），下周期重试")
                                }
                            },
                            Err(e) => tracing::debug!("静止期保活帧采集失败（{e}），下周期重试"),
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            Err(e) => return Err(e),
        };
        // HDR 桌面开关切换：桌面纹理格式变了（R10G10B10A2↔BGRA），编码链
        // （HEVC/P010 vs H.264/NV12）按帧切不了——整管重建让裁决重跑
        // （关闭后回 SDR、开启后按新能力上 HDR）。桌面完全静止时 DDS 格式
        // 不变，不触发重建。
        let frame_format = desktop_texture_format(&tex);
        if frame_format != pipe.in_format {
            let _ = tx.send_blocking(UiMessage::Status(format!(
                "桌面 HDR 模式变化（{} → 编码链重协商），GPU 管线重建（客户端保持连接）",
                if pipe.hdr { "HDR" } else { "SDR" }
            )));
            pipe.dx.release_frame();
            return Ok(CaptureFlow::Reconfigure);
        }
        // 分辨率切换：转换器 CONTENT_DESC 绑定输入尺寸，必须重建（编码器自动重配）。
        let cur = pipe.dx.current_size();
        if cur != pipe.in_size || pipe.conv.is_none() {
            let out = target_size_for(cur.0, cur.1, &settings);
            {
                let c = GpuConverter::new(
                    pipe.dx.d3d_device(),
                    pipe.dx.d3d_context(),
                    cur.0,
                    cur.1,
                    out.0,
                    out.1,
                    pipe.hdr,
                )?;
                pipe.conv = Some(c);
                pipe.in_size = cur;
                pipe.out_size = out;
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "分辨率变化 → GPU 管线重建（输入 {cur:?} → 输出 {out:?}）"
                )));
            }
        }
        let (tw, th) = pipe.out_size;
        // GPU 转换：环池纹理引用（编码器持有期由 4 环池隔离）。
        let converted = pipe
            .conv
            .as_mut()
            .ok_or_else(|| HermitixError::Capture("GPU 转换器缺失".into()))?
            .convert(&tex)?;
        // 编码：Tier1 纹理直送；失败降级 Tier2 读回（CPU 样本，NV12/P010
        // 按当前编码链选读回格式）。
        let media = if pipe.texture {
            match pipe.encoder.encode_texture(converted, tw, th) {
                Ok(m) => m,
                Err(e) => {
                    let _ = tx.send_blocking(UiMessage::Status(format!(
                        "GPU 纹理编码失败，降级读回编码（{e}）"
                    )));
                    pipe.texture = false;
                    tier2_encode(&mut pipe, tw, th)?
                }
            }
        } else {
            tier2_encode(&mut pipe, tw, th)?
        };
        pipe.dx.release_frame();
        let used = t0.elapsed();
        if !media.is_empty() {
            frames_since_encode = 0;
            last_encode_out = Instant::now();
            let mut payload = tag_payload(pipe.encoder.media_kind(), &media);
            // R1 v0.7 HDR：方差 + PQ 元数据随帧同行（协商 v2 端专用尾随段；
            // HDR 链组装前提已含 protocol_v2 与 peer_caps，此处必然成立）。
            // R6 P2（v0.11）：SDR + 复制模式同样挂尾随段（mirror 标记）——
            // 统一走 needs_frame_meta 裁决（旧端/非 v2 端此段不存在）。
            if needs_frame_meta(pipe.hdr, pipe.mirror) {
                let meta = if pipe.hdr {
                    FrameMeta {
                        color_depth: ColorDepth::Hdr10,
                        color_space: ColorSpace::Bt2020Pq,
                        display_slot: 0,
                        max_luminance_nits: pipe.max_luminance,
                        mirror: pipe.mirror,
                    }
                } else {
                    FrameMeta {
                        mirror: true,
                        ..FrameMeta::default()
                    }
                };
                payload = append_frame_meta(&payload, &meta);
            }
            // 发布给所有订阅者 ✓（加密与发送归会话侧 ✓）。
            bus.publish(Arc::new(payload));
            gpu_first_frame_done = true;
            if last_hdr_refresh.elapsed() >= Duration::from_secs(1) {
                last_hdr_refresh = Instant::now();
                bus.set_producer_info(&pipe.encoder.name(), &(hdr_detect)());
            }
        }
        if used < interval {
            std::thread::sleep(interval - used);
        }
    }
    Ok(CaptureFlow::Stop)
}
