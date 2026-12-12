//! runtime 的pipe段（按规则 22 从 runtime.rs 拆出）。

use super::*;
use crate::{tr, trf}; // R-198 ✓ 显卡切换说明走词条 ✓

pub(crate) fn tune_udp_buffers(socket: &UdpSocket) {
    const BUFFER_SIZE: usize = 4 * 1024 * 1024;
    let socket = socket2::SockRef::from(socket);
    if let Err(e) = socket.set_recv_buffer_size(BUFFER_SIZE) {
        tracing::warn!("设置 UDP 接收缓冲失败: {e}");
    }
    if let Err(e) = socket.set_send_buffer_size(BUFFER_SIZE) {
        tracing::warn!("设置 UDP 发送缓冲失败: {e}");
    }
}

/// 单端口绑定：优先固定端口（对外可发现/可连），被占用则回退临时端口。
/// 回环演示中 Client 与 Host 同机，Host 已占 48010，Client 自动走临时端口。
pub(crate) fn bind_preferred(ip: &str, port: u16) -> Result<UdpSocket> {
    UdpSocket::bind(format!("{ip}:{port}"))
        .or_else(|_| UdpSocket::bind(format!("{ip}:0")))
        .map_err(|e| HermitixError::Network(format!("绑定 {ip}:{port} 失败: {e}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureFlow {
    /// 停止或本客户端会话结束。
    Stop,
    /// 设置快照变化，只重建采集/编码，不拆除输入、音频和网络会话。
    Reconfigure,
}

pub(crate) fn settings_changed(
    shared: &Arc<Mutex<VideoSettings>>,
    applied: &VideoSettings,
) -> bool {
    shared
        .lock()
        .map(|current| *current != *applied)
        .unwrap_or(true)
}

/// GOP 关键帧间隔（秒）→ 帧数：0 秒 = 每帧 IDR（1 帧），否则 秒 × fps。
/// 供 H.264 编码器按秒配置在任意帧率下都得到约 N 秒的 GOP。
pub fn keyframe_interval_frames(keyframe_secs: u32, fps: u32) -> u64 {
    if keyframe_secs == 0 {
        1
    } else {
        (keyframe_secs as u64)
            .saturating_mul(fps.max(1) as u64)
            .max(1)
    }
}

/// GPU 失败分类（异常回退治理的核心）：区分「环境性失败」（会话/驱动层面，
/// 可自动恢复）与「永久失败」（配置/硬件层面，需人工介入）。
///
/// 依据：windows HRESULT Display 文本（形如「拒绝访问。(0x80070005)」）+
/// 本项目自身的错误包装文案。分类纯函数，单测全量覆盖。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuFailure {
    /// RDP/锁屏/安全桌面/驱动重置(TDR)——CPU 兜底 + 后台定时重试 GPU。
    Environmental(String),
    /// 枚举失败/设备不支持/其他——CPU 兜底，本会话不自动重试。
    Permanent(String),
}

/// 把一条采集错误分类为环境性/永久失败。
pub fn classify_gpu_failure(err: &HermitixError) -> GpuFailure {
    let msg = err.to_string();
    // RDP / 锁屏 / 安全桌面(UAC)：桌面复制与截屏同时被拒的典型特征（现场同源）。
    if msg.contains("拒绝访问") || msg.contains("0x80070005") {
        return GpuFailure::Environmental(
            "RDP 远程会话/锁屏/安全桌面(UAC)下桌面复制被拒——回到本地控制台会话即恢复".into(),
        );
    }
    // 显卡驱动 TDR 重置/设备移除：驱动恢复后本会话仍可重建管线。
    if msg.contains("设备移除")
        || msg.contains("0x887A0005")
        || msg.contains("正在重置")
        || msg.contains("设备重置")
        || msg.contains("0x887A0007")
    {
        return GpuFailure::Environmental(
            "显卡驱动重置(TDR)/设备移除——驱动恢复后自动切回 GPU".into(),
        );
    }
    // DXGI DuplicateOutput 初始化「灾难性故障」(0x8000FFFF)：远程会话现场实测
    // （RDP 下适配器不可桌面复制即此形态）。同为环境性：回本地控制台即恢复。
    if msg.contains("灾难性故障") || msg.contains("0x8000FFFF") || msg.contains("0x8000ffff") {
        return GpuFailure::Environmental(
            "DXGI 桌面复制在远程会话/驱动异常下初始化失败——回到本地控制台会话即恢复".into(),
        );
    }
    // 其余（枚举适配器/D3D11 设备创建失败、未知错误）视为永久。
    GpuFailure::Permanent("非环境性失败——请检查设置页「显卡」选择与驱动，或改用 CPU 后端".into())
}

/// 失败 → (状态栏文案, 是否后台自动重试 GPU)。
pub(crate) fn describe_gpu_failure(e: &HermitixError) -> (String, bool) {
    match classify_gpu_failure(e) {
        GpuFailure::Environmental(why) => (
            format!(
                "GPU 环境性失败（{e}；{why}；当前会话：{}）——CPU 推流中，后台自动重试 GPU",
                crate::winsession::session_kind()
            ),
            true,
        ),
        GpuFailure::Permanent(why) => (
            format!(
                "GPU 管线不可用（{e}；{why}）——回退 CPU 路径；本会话不自动重试（保存设置或重启可重试）"
            ),
            false,
        ),
    }
}

/// GPU 管线初始化工厂（run_host_capture 与 CPU 路径的重试探测共用）。
/// v0.3.3 适配器裁决（`gpu_adapter_plan`）：用户所选（须有桌面输出且非
/// 虚拟显示驱动嫌疑）→ 主屏所属真实显卡 → 其余候选按序改试。修复现场
/// 「GPU 捕获命中虚拟显示适配器（向日葵 IDD 等）导致本机预览/推流均为
/// 纯色」：命中无桌面输出**或名称命中虚拟显示驱动**的适配器时自动改走
/// 主屏显卡并播报，而不是把无效帧原样推给客户端。
/// v0.3.3 试采验证（确保选中"正确"的 GPU，而非只靠启发式）：
/// 每个候选适配器组装管线后先做短序列试采（见 `verify_gpu_adapter`），
/// 试采全纯色的适配器即验证失败、不再推流，改试下一个候选；`demoted`
/// 为本会话内已验证失败的适配器禁选表（启动试采失败 + 运行期 8s 连续
/// 纯色改选时写入）。全部候选失败返回 Err，由上层 classify_gpu_failure
/// 分类处置（最终回退 CPU）。
#[cfg(windows)]
pub(crate) fn start_gpu_pipe(
    settings: &VideoSettings,
    demoted: &[u32],
    effective_monitor: u32,
    // R1 v0.7 / R5：HDR 管线裁决输入（对端 HEVC 能力、协议 v2、客户端 HDR 请求）。
    gates: HdrGates,
) -> Result<HostGpu> {
    let adapters = hermitix_capture::dxgi::enumerate_adapters();
    let plan = hermitix_capture::dxgi::gpu_adapter_plan(&adapters, settings.gpu_adapter);
    if let (Some(from), Some(reason)) = (plan.switched_from, plan.switch_reason.as_deref()) {
        let to = plan.candidates.first().copied().unwrap_or(0);
        tracing::info!(
            "GPU 适配器自动切换: 设置所选 #{from} → #{to}（{reason}）——虚拟显示驱动命中是推流纯色的常见根因"
        );
    }
    if !demoted.is_empty() {
        tracing::info!("GPU 适配器禁选表（本会话已验证失败，不再尝试）: {demoted:?}");
    }
    let mut last_err: Option<HermitixError> = None;
    // 禁选过滤：禁选表命中即跳过（启发式之外的第二道闸——试采证据）。
    let candidates: Vec<u32> = plan
        .candidates
        .iter()
        .copied()
        .filter(|a| !demoted.contains(a))
        .collect();
    for (position, adapter) in candidates.iter().enumerate() {
        // 输出索引：仅用户显式所选且未切换时沿用设置里的显示器索引（附 0 兜底）；
        // 自动切换/改试的适配器无法保证该索引语义，用 0（其主输出）。
        let outputs: Vec<u32> = if position == 0 && plan.switched_from.is_none() {
            // R6 P1：用解析后的推流源（effective_monitor，随显示模式解析）。
            let mut v = vec![effective_monitor, 0];
            v.dedup();
            v
        } else {
            vec![0]
        };
        let switch_note = (*adapter != settings.gpu_adapter).then(|| {
            let note_owned = plan
                .switch_reason
                .clone()
                .unwrap_or_else(|| tr!("gpu.init_fail"));
            let note = note_owned.as_str();
            let demotion_note = if demoted.contains(adapter) {
                trf!("gpu.demoted", &[("a", &adapter.to_string())])
            } else {
                String::new()
            };
            trf!(
                "gpu.switched",
                &[
                    ("want", &settings.gpu_adapter.to_string()),
                    ("why", note),
                    ("dem", &demotion_note),
                    ("got", &adapter.to_string())
                ]
            )
        });
        for output_index in outputs {
            match try_gpu_pipe(
                settings,
                *adapter,
                output_index,
                switch_note.clone(),
                effective_monitor,
                gates,
            ) {
                Ok(pipe) => return Ok(pipe),
                Err(e) => {
                    tracing::debug!(
                        "GPU 管线初始化失败: 适配器 {adapter} 输出 {output_index}: {e}"
                    );
                    last_err = Some(e);
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| {
        if demoted.is_empty() {
            HermitixError::Capture("GPU 适配器候选列表为空（enumerate_adapters 无结果）".into())
        } else {
            HermitixError::Capture(format!(
                "GPU 适配器候选全部被禁选（本会话试采验证失败: {demoted:?}）或初始化失败"
            ))
        }
    }))
}

/// 启动试采结论（纯判定，单测覆盖——不依赖真实 DXGI 环境）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuProbeVerdict {
    /// 至少一帧非纯色：该适配器桌面复制可用，验证通过。
    Pass,
    /// 全部试采无帧（桌面完全静止）：中性——静止证明不了坏，放行上线，
    /// 由运行期周期质检兜底（纯色持续再改选）。
    Neutral,
    /// 全部试采帧均为纯色（无错误码失效形态）：该适配器验证失败。
    Uniform,
}

/// 试采序列判定（纯函数）：任一帧非纯色 → Pass；出现任一纯色帧（哪怕其余
/// 无帧）→ Uniform（纯色即坏，静止只是"无新帧"而非坏帧）；全部无帧 → Neutral。
pub fn probe_verdict(samples: &[Option<bool>]) -> GpuProbeVerdict {
    if samples.is_empty() {
        return GpuProbeVerdict::Neutral;
    }
    if samples.contains(&Some(false)) {
        return GpuProbeVerdict::Pass;
    }
    if samples.contains(&Some(true)) {
        return GpuProbeVerdict::Uniform;
    }
    GpuProbeVerdict::Neutral
}

/// 启动试采验证：管线组装后即时短序列试采，确保"选中的 GPU 真的产出真实
/// 桌面画面"，而不是只靠适配器属性启发式。6 帧 × (≤100ms 帧超时) ≈ 0.6s 封顶。
#[cfg(windows)]
pub(crate) fn verify_gpu_adapter(dx: &mut DxgiCapturer) -> GpuProbeVerdict {
    const PROBE_FRAMES: usize = 6;
    let mut samples: Vec<Option<bool>> = Vec::with_capacity(PROBE_FRAMES);
    for _ in 0..PROBE_FRAMES {
        let sample = match dx.capture_bgra() {
            Ok(Some(bgra)) => Some(frame_is_uniform(&bgra)),
            Ok(None) => None, // 桌面静止（无新帧）
            Err(_) => None,   // 瞬时失败不判定坏（周期质检兜底）
        };
        samples.push(sample);
        dx.release_frame();
        // 拿到非纯色帧即可提前收场（无需等满 6 帧）。
        if sample == Some(false) {
            break;
        }
    }
    probe_verdict(&samples)
}

/// HDR 管线裁决（纯函数，单测覆盖——判定逻辑不依赖真实 DXGI/MFT 环境）。
///
/// 裁决口径唯一落在 `hermitix_core::resolve_hdr_decision`（R5）：
/// 主机策略（`host_display.profile.hdr`）× 客户端请求（HELLO 携带）
/// × 源/能力事实 → 启用或「回落 SDR + 原因」。
///
/// 旧实现只查五个能力事实，**完全不看 `HdrMode`**——用户选「强制 SDR」
/// 仍会发出 HDR10/HEVC 链（死配置）。本函数保留旧签名语义为薄封装，
/// 生产路径改用 [`hdr_pipeline_decision`] 拿完整原因。
///
/// FrameMeta 尾随段附加裁决（纯函数，单测覆盖——R6 P2 v0.11）：HDR 链
/// （色彩元数据）或复制模式（mirror 标记）任一开启即附加；两者皆无时载荷
/// 保持纯 `tag_payload` 形态（旧端零感知、默认场景零开销）。
pub fn needs_frame_meta(hdr: bool, mirror: bool) -> bool {
    hdr || mirror
}

/// HDR 链路裁决（生产入口）：返回启用与否 + 回落原因。
///
/// `client_request` = 客户端请求的 HDR 模式（握手媒体字节 bit1-2 解出）；
/// `None` = 线上请求位无法识别 → 保守不发 HDR（不静默当成 Auto）。
pub fn hdr_pipeline_decision(
    host_mode: HdrMode,
    client_request: Option<HdrMode>,
    desktop_hdr: bool,
    peer_supports_hevc: bool,
    protocol_v2: bool,
    encoder_choice: VideoEncoderChoice,
    hevc_available: bool,
) -> HdrDecision {
    resolve_hdr_decision(
        host_mode,
        client_request,
        desktop_hdr,
        peer_supports_hevc,
        protocol_v2,
        encoder_choice,
        hevc_available,
    )
}

/// 构建 H.264 SDR 编码器实例（失败重试需要全新实例）。
#[cfg(windows)]
pub(crate) fn build_h264_encoder(settings: &VideoSettings) -> Result<H264Encoder> {
    let mut encoder = H264Encoder::new(settings.quality)?;
    encoder.set_fps(settings.fps);
    encoder.set_bitrate_kbps(settings.bitrate_kbps);
    encoder.set_keyframe_interval(keyframe_interval_frames(
        settings.keyframe_secs,
        settings.fps,
    ));
    Ok(encoder)
}

/// 构建 HEVC Main10 HDR 编码器实例（R1 v0.7，异步 MFT 驱动）。
#[cfg(windows)]
pub(crate) fn build_hevc_encoder(settings: &VideoSettings) -> Result<HevcMain10Encoder> {
    let mut encoder = HevcMain10Encoder::new(settings.quality)?;
    encoder.set_fps(settings.fps);
    encoder.set_bitrate_kbps(settings.bitrate_kbps);
    encoder.set_keyframe_interval(keyframe_interval_frames(
        settings.keyframe_secs,
        settings.fps,
    ));
    Ok(encoder)
}

/// 单次 GPU 管线组装尝试（自建编码器——失败重试需要全新实例）。
/// R1 v0.7：HDR 桌面 + 对端能力齐备时优先 HEVC Main10 链；HDR 链任何一级
/// 失败（编码器不可用/VP 不支持 P010/试采帧格式不符）都自动回落 SDR
/// H.264 链重试一次，再失败才判定该适配器不可用（交回上层换候选/CPU）。
#[cfg(windows)]
pub(crate) fn try_gpu_pipe(
    settings: &VideoSettings,
    adapter_index: u32,
    output_index: u32,
    switch_note: Option<String>,
    effective_monitor: u32,
    gates: HdrGates,
) -> Result<HostGpu> {
    // R5：裁决口径 = 主机策略 × 客户端请求 × 源/能力事实；缺一即回落 SDR。
    let decision = hdr_pipeline_decision(
        settings.hdr_mode,
        gates.client_hdr_request,
        hermitix_capture::dxgi::output_hdr_active(adapter_index, output_index),
        gates.peer_supports_hevc,
        gates.protocol_v2,
        settings.video_encoder,
        hermitix_media::mf::hevc_main10_available(),
    );
    let hdr = decision.is_enabled();
    if !hdr {
        if let Some(reason) = decision.reason() {
            tracing::info!(
                "HDR 链路未启用（{}），本会话走 SDR H.264 链（显卡 #{adapter_index} 输出 {output_index}）",
                reason.label()
            );
        }
    }
    if hdr {
        // Ok(None) = HDR 协商未落实到 R10 帧（桌面实际非 HDR），已记日志；
        // Err = HDR 链初始化失败，同样回落——都不阻断 SDR 重试。
        if let Ok(Some(pipe)) = build_and_verify_pipe(
            settings,
            adapter_index,
            output_index,
            switch_note.clone(),
            effective_monitor,
            true,
            gates.protocol_v2,
        ) {
            return Ok(pipe);
        }
        tracing::warn!(
            "HDR 管线（HEVC Main10）不可用，本会话回落 SDR H.264 链（显卡 #{adapter_index} 输出 {output_index}）"
        );
    }
    build_and_verify_pipe(
        settings,
        adapter_index,
        output_index,
        switch_note,
        effective_monitor,
        false,
        gates.protocol_v2,
    )
    .map(|pipe| pipe.expect("SDR 路径不会触发 HDR 格式回落"))
}

/// 组装 + 启动试采验证；`use_hdr` 时验证帧格式确为 R10G10B10A2，
/// 否则 Ok(None) 让上层回落 SDR（防「探测说 HDR 但帧是 BGRA」的重建循环）。
#[cfg(windows)]
pub(crate) fn build_and_verify_pipe(
    settings: &VideoSettings,
    adapter_index: u32,
    output_index: u32,
    switch_note: Option<String>,
    effective_monitor: u32,
    use_hdr: bool,
    protocol_v2: bool,
) -> Result<Option<HostGpu>> {
    let encoder = if use_hdr {
        GpuEncoder::Hevc(build_hevc_encoder(settings)?)
    } else {
        GpuEncoder::H264(build_h264_encoder(settings)?)
    };
    let mut pipe = HostGpu::start(
        encoder,
        settings,
        adapter_index,
        output_index,
        switch_note,
        effective_monitor,
        use_hdr,
        protocol_v2,
    )?;
    // v0.3.3 启动试采验证：全纯色即该适配器无效（虚拟显示驱动/输出未激活的
    // 典型形态），直接判失败让上层改试下一候选——不把无效帧推给客户端。
    match verify_gpu_adapter(&mut pipe.dx) {
        GpuProbeVerdict::Pass | GpuProbeVerdict::Neutral => {}
        GpuProbeVerdict::Uniform => {
            return Err(HermitixError::Capture(format!(
                "显卡 #{adapter_index} 输出 {output_index} 启动试采连续为纯色画面（疑似虚拟显示驱动或该输出未接到真实桌面），已验证失败"
            )))
        }
    }
    if use_hdr && pipe.dx.last_frame_format_known() && !pipe.dx.last_frame_is_hdr() {
        tracing::warn!(
            "HDR 管线协商未取得 R10G10B10A2 帧（桌面实际不在 HDR 模式），回落 SDR H.264 链"
        );
        return Ok(None);
    }
    Ok(Some(pipe))
}

/// 编码器卡死判定（纯函数，单测覆盖）：
/// 采集到帧却持续编码不出才算卡死；静止桌面无帧输入（0 帧计数）不算。
/// 阈值 = 3 个帧间隔 × fps 且不低于 90 帧，同时距上次编码输出至少 3 秒。
pub fn gpu_encode_stuck(frames_since_encode: u64, fps: u32, since_output: Duration) -> bool {
    let frame_threshold = (fps as u64 * 3).max(90);
    frames_since_encode >= frame_threshold && since_output >= Duration::from_secs(3)
}

/// 帧是否为「纯色」：稀疏采样（4096 字节步长）至多出现 2 种字节值即判纯色。
/// 用途：识别「不报错但无效」的采集形态——远程会话（RDP 客户端最小化/冻屏）下
/// 合成器只输出纯色，DXGI/GDI 都会如实拿到纯色帧并成功编码推出（现场症状：
/// 推流画面纯色背景、无任何错误日志）。CPU 路径每帧自带完整像素，检测零成本。
/// 注意：真实桌面（哪怕纯色壁纸）通常带光标/部件，采样值会超过 2 种。
pub fn frame_is_uniform(buf: &[u8]) -> bool {
    if buf.is_empty() {
        return false;
    }
    let first = buf[0];
    let mut second: Option<u8> = None;
    let mut i = 1024usize;
    while i < buf.len() {
        let v = buf[i];
        if v != first {
            match second {
                None => second = Some(v),
                Some(s) if s != v => return false,
                _ => {}
            }
        }
        i += 4096;
    }
    true
}

/// 连续纯色多久才值得告警（毫秒）。瞬时纯色（切换瞬间）不告警；
/// 真正纯色的桌面也只提示不阻断——画面如实推流。
pub const UNIFORM_DESKTOP_ALERT_MS: u64 = 2000;

/// 纯色桌面告警策略（纯函数，单测覆盖）：连续纯色达到阈值返回 true。
pub fn uniform_desktop_alert(uniform_ms: u64) -> bool {
    uniform_ms >= UNIFORM_DESKTOP_ALERT_MS
}

/// 连续纯色多久才触发"自动改选适配器"（毫秒，v0.3.3）：2s 告警之后，
/// 若纯色持续到 8s 且仍存在未试候选，则禁选当前适配器并切换下一个。
/// 阈值取得比告警大一档，避免桌面瞬时变化造成适配器震荡。
pub const UNIFORM_DESKTOP_SWITCH_MS: u64 = 8000;

/// 运行期纯色自动改选策略（纯函数，单测覆盖）：连续纯色达到阈值返回 true。
pub fn uniform_desktop_switch(uniform_ms: u64) -> bool {
    uniform_ms >= UNIFORM_DESKTOP_SWITCH_MS
}

/// R6 P1：显示模式 → 有效采集显示器索引（应用内语义，不改系统显示拓扑）。
/// PrimaryOnly 恒主屏（忽略采集显示器选择）；SecondaryOnly 用所选屏
/// （0 = 未选副屏，回退主屏并提示）。以独立参数下传，不改写 settings——
/// settings_changed 仍按用户原始配置判定 Reconfigure。
/// 捕获循环与输入注入循环共用同一裁决（v0.7.1：输入侧据此解析采集矩形）。
pub(crate) fn resolve_effective_monitor(
    settings: &VideoSettings,
    tx: &async_channel::Sender<UiMessage>,
) -> u32 {
    match settings.screen_mode {
        ScreenMode::PrimaryOnly => {
            if settings.monitor_index != 0 {
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "显示模式为「仅电脑屏幕」：恒推主显示器（忽略采集显示器选择 #{k}）",
                    k = settings.monitor_index
                )));
            }
            0
        }
        ScreenMode::SecondaryOnly => {
            if settings.monitor_index == 0 {
                let _ = tx.send_blocking(UiMessage::Status(
                    "显示模式为「仅第二屏」：采集显示器当前为主屏，本会话按主屏推流——推副屏请到设置页选择".into(),
                ));
            }
            settings.monitor_index
        }
        // R6 P2（v0.11）复制：采集恒为主屏（与仅电脑屏幕同源），差别在
        // FrameMeta 标记 mirror 语义 + 客户端铺满映射（见 needs_frame_meta）。
        ScreenMode::Mirror => {
            let _ = tx.send_blocking(UiMessage::Status(
                "显示模式为「复制」：镜像主显示器内容推流（客户端画面铺满）".into(),
            ));
            0
        }
    }
}

/// 环境性采集失败的重试判定（纯函数，单测覆盖）：`Capture` 类错误（截屏
/// 被拒：主机停在登录界面/会话 0/桌面被远程会话占用）在宽限内可重试——
/// 凭证登录与桌面交还的恢复窗口内拆会话 = 用户观感「登录到一半连接断了」；
/// 网络/协议类错误不重试（重试不会变好），宽限外同样终断。宽限与客户端
/// `needs_guidance` 首帧宽限同源（GUIDE_FIRST_FRAME_GRACE = CAPTURE_GRACE）。
pub(crate) fn capture_failure_retryable(err: &HermitixError, elapsed: Duration) -> bool {
    matches!(err, HermitixError::Capture(_)) && elapsed < CAPTURE_GRACE
}

/// Host 捕获循环：CPU 是可靠基线；设置页选择 GPU 时启用三级 GPU 链。
/// GPU 失败不再是一次性降级：环境性失败（RDP/锁屏/驱动重置）保持 CPU 推流并
/// 后台按 2s→30s 指数退避自动重试 GPU，恢复即切回；永久失败只降级不重试。
/// 设置变化在当前会话内重建，不向客户端发送断流，也不要求重启应用。
// 线程管线参数直传（共享句柄/停止标志/设置表），拆结构体无行为收益，按管线惯例放行。
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_host_capture(
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    // 共享产帧下无「单会话存活时钟」✓（会话存活判定归会话侧 ✓）→ None = 不判 ✓。
    last_seen: Option<Arc<AtomicU64>>,
    // S5：共享产帧总线 ✓（产帧侧发布 ✓ / 会话侧订阅并按各自密钥发送 ✓）。
    bus: &Arc<crate::runtime::frame_bus::FrameBus>,
    // 客户端能力门 ✓（主机级产帧按能力分桶 ✓）。
    gates: HdrGates,
    tx: &async_channel::Sender<UiMessage>,
    video_settings: Arc<Mutex<VideoSettings>>,
) -> Result<()> {
    // 采集宽限起点（本会话建立时刻）：环境性截屏失败（登录界面/会话 0/
    // 桌面被远控占用）在 CAPTURE_GRACE 内不拆会话，见下方 match 分支。
    let capture_entered = Instant::now();
    // GPU 适配器禁选表（v0.3.3）：本会话内经试采验证失败/运行期 8s 纯色
    // 改选写入；start_gpu_pipe 过滤候选时剔除。仅本会话内存有效——
    // 环境变化（RDP 回本地控制台、驱动重装）后新会话重新裁决。
    #[cfg(windows)]
    let demoted: Arc<Mutex<Vec<u32>>> = Arc::new(Mutex::new(Vec::new()));
    // v0.7.1 画面卡顿修复：采集/编码线程高于正常优先——帧节拍器不能被
    // 同进程其他线程（音频/输入/登录校验）反压拖出节奏抖动。
    raise_thread_priority(ThreadPriority::Media);
    loop {
        let settings = video_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        // R6 P1：显示模式决定推流源（resolve_effective_monitor 与输入注入
        // 循环共用同一裁决——副屏采集时鼠标注入落点才对得上采集画面）。
        let effective_monitor = resolve_effective_monitor(&settings, tx);
        // GPU 环境性失败时置真：CPU 路径据此开启后台重试探测。
        let mut gpu_retry = false;
        #[cfg(windows)]
        // R4：JpegSw 档 = GDI 采集 + JPEG 软编全软链——GPU 管线（DXGI+VP+MF H.264）
        // 不适用，即使用户选择了 GPU 后端也改走 CPU，并提示一次（管线重建时重申）。
        if settings.capture_backend == CaptureBackend::Gpu
            && settings.video_encoder == VideoEncoderChoice::JpegSw
        {
            let _ = tx.send_blocking(UiMessage::Status(
                "编码器为「强制 JPEG 软编」：GPU 管线（DXGI + H.264 硬编）不适用，本会话走 CPU(GDI) 采集——需要 GPU 管线请把编码器改回「自动」或「强制 H.264 硬编」".into(),
            ));
        }
        #[cfg(windows)]
        if settings.capture_backend == CaptureBackend::Gpu
            && settings.video_encoder != VideoEncoderChoice::JpegSw
        {
            // R1 v0.7 HDR 管线裁决输入（来自握手上下文，整个会话不变）：
            // 对端 HEVC 能力位 + 协议版本协商 v2。客户端 v0.6 及以下不上报
            // 能力位 → 全链路 H.264 SDR，行为与 v0.6 完全一致。
            // 能力门由调用方传入 ✓（主机级产帧按能力分桶 ✓）。
            if let (Some(HdrMode::Hdr), Some(reason)) = (
                gates.client_hdr_request,
                hdr_pipeline_decision(
                    settings.hdr_mode,
                    gates.client_hdr_request,
                    false,
                    gates.peer_supports_hevc,
                    gates.protocol_v2,
                    settings.video_encoder,
                    hermitix_media::mf::hevc_main10_available(),
                )
                .reason(),
            ) {
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "客户端请求 HDR 流，但本会话按 SDR 推流（{}）——源桌面非 HDR 时无法提供 HDR10",
                    reason.label()
                )));
            }
            // 远程会话（RDP 等）下 DXGI Desktop Duplication 不可用：现场实测两种形态
            // ——初始化即失败（0x8000FFFF 灾难性故障），或初始化成功但持续输出
            // 纯色帧（远程客户端最小化/冻屏时合成器只给纯色，且**不报错**）。
            // 两种形态都会把无效画面推给客户端（症状：推流画面纯色背景）。
            // 处置：远程会话一律走 CPU(GDI)——GDI BitBlt 拿的是会话桌面位图，
            // 客户端恢复显示后画面即恢复；回到本地控制台会话再自动/手动回 GPU。
            if crate::winsession::is_remote_session() {
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "检测到远程会话（{}）：DXGI 桌面复制在 RDP 下不可用（初始化失败或输出纯色无效帧），本次主机改用 CPU(GDI) 采集——回到本地控制台会话后再保存设置即可恢复 GPU 管线",
                    crate::winsession::session_kind()
                )));
                tracing::info!(
                    "远程会话：GPU(DXGI) 采集不可用，主机改用 CPU(GDI) —— {}",
                    crate::winsession::session_kind()
                );
            } else {
                let demoted_snapshot = demoted.lock().unwrap_or_else(|e| e.into_inner()).clone();
                match start_gpu_pipe(&settings, &demoted_snapshot, effective_monitor, gates) {
                    Ok(pipe) => {
                        match host_gpu_loop(
                            pipe,
                            stop.clone(),
                            session_stop.clone(),
                            last_seen.clone(),
                            bus,
                            settings.clone(),
                            tx,
                            video_settings.clone(),
                            demoted.clone(),
                        ) {
                            Ok(CaptureFlow::Reconfigure) => continue,
                            Ok(CaptureFlow::Stop) => return Ok(()),
                            Err(e) => {
                                // 运行期管线中断：环境性 → CPU 兜底 + 自动重试。
                                let (msg, retry) = describe_gpu_failure(&e);
                                let _ = tx.send_blocking(UiMessage::Status(msg));
                                gpu_retry = retry;
                            }
                        }
                    }
                    Err(e) => {
                        // 初始化即失败：环境性 → CPU 兜底 + 自动重试。
                        let (msg, retry) = describe_gpu_failure(&e);
                        let _ = tx.send_blocking(UiMessage::Status(msg));
                        gpu_retry = retry;
                    }
                }
            }
        }
        match host_cpu_loop(
            stop.clone(),
            session_stop.clone(),
            last_seen.clone(),
            bus,
            settings,
            gates,
            tx,
            video_settings.clone(),
            gpu_retry,
            effective_monitor,
        ) {
            Ok(flow) => match flow {
                CaptureFlow::Reconfigure => continue,
                CaptureFlow::Stop => return Ok(()),
            },
            // 环境性采集失败（截屏被拒：主机停在登录界面/会话 0/桌面被远程
            // 会话占用）在宽限内**不拆会话**：凭证登录与桌面交还的恢复窗口
            // 内拆会话 = 用户观感「登录到一半连接断了」（RDP 登录中主机的凭证
            // 登录报障复现路径第二段——host 侧对应 v0.7.1 客户端看门狗宽限）。
            // 桌面恢复（tscon 交还控制台/UAC 确认/本机解锁）后本循环重建采集
            // 管线即自然续推；宽限有界（与客户端 needs_guidance 首帧宽限同源），
            // 超限照旧终断。网络/协议类错误不宽限——重试不会变好。
            Err(e) if capture_failure_retryable(&e, capture_entered.elapsed()) => {
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "主机暂时无法截屏（{e}）——将在 {} 秒内保持连接等待桌面恢复（桌面交还/会话恢复后自动继续推流）",
                    CAPTURE_GRACE.as_secs()
                )));
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            Err(e) => return Err(e),
        }
    }
}
