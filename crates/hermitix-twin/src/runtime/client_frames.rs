//! runtime 的 client_frames 段（按规则 22 拆出）。

use super::*;
use crate::{tr, trf};

/// R1：HDR 桌面实况文案（探测结果 + 实际编码链档位 → 设置页「HDR 桌面」行）。
/// `hdr_chain` = 当前管线是否 HDR 链（HEVC Main10）：HDR 桌面但链为 SDR
/// （客户端未上报 HEVC 能力/协议未到 v2/用户显式选 8bit 档/本机无 HEVC
/// 编码器）时如实注明，不把「桌面 HDR」包装成「画面 HDR」。
#[cfg(windows)]
pub(crate) fn hdr_line(active: bool, hdr_chain: bool) -> String {
    if !active {
        tr!("cf.hdr_off")
    } else if hdr_chain {
        tr!("cf.hdr_on_hdr")
    } else {
        tr!("cf.hdr_on_sdr")
    }
}

/// Host 侧每秒统计上报器（GPU/CPU 路径共用）：攒帧数/字节/分片数，每秒一次
/// Stats + Status 上报（发送失败静默——UI 通道关闭时不应影响管线）。
/// `encoder` = 当前生效编码器名（R4 设置页「当前生效编码器」实况的数据源）。
/// `hdr_detect` = R1 P1 HDR 桌面探测闭包（每秒重查一次；CPU 路径按显示器
/// 索引、GPU 路径按实际生效的 DXGI（适配器，输出）注入）。
pub(crate) struct HostTicker {
    pub(crate) frames: u64,
    pub(crate) bytes: u64,
    pub(crate) chunks: u64,
    pub(crate) last: Instant,
    pub(crate) encoder: String,
    pub(crate) hdr_detect: Box<dyn Fn() -> String + Send>,
    pub(crate) producer: Option<Arc<crate::runtime::frame_bus::FrameBus>>,
}

impl HostTicker {
    pub(crate) fn new(encoder: String, hdr_detect: Box<dyn Fn() -> String + Send>) -> Self {
        Self {
            frames: 0,
            bytes: 0,
            chunks: 0,
            last: Instant::now(),
            encoder,
            hdr_detect,
            producer: None,
        }
    }

    pub(crate) fn with_producer(mut self, bus: Arc<crate::runtime::frame_bus::FrameBus>) -> Self {
        self.producer = Some(bus);
        self
    }

    pub(crate) fn tick(
        &mut self,
        payload_len: usize,
        chunk_n: u16,
        fid: u64,
        tx: &async_channel::Sender<UiMessage>,
    ) {
        self.frames += 1;
        self.bytes += payload_len as u64;
        self.chunks += chunk_n as u64;
        let now = Instant::now();
        let elapsed = now.duration_since(self.last);
        if elapsed < Duration::from_secs(1) {
            return;
        }
        let secs = elapsed.as_secs_f64().max(1e-6);
        let (encoder, hdr) = match &self.producer {
            Some(bus) => {
                let info = bus.producer_info();
                (info.encoder, info.hdr)
            }
            None => (self.encoder.clone(), (self.hdr_detect)()),
        };
        let _ = tx.send_blocking(UiMessage::Stats(StreamStats {
            host: true,
            fps: self.frames as f64 / secs,
            mbps: self.bytes as f64 * 8.0 / secs / 1e6,
            chunks: self.chunks,
            encoder,
            hdr,
            ..Default::default()
        }));
        // 诊断行走 HostTick 而非 Status：UI 只写日志面板，不刷状态行摘要。
        let _ = tx.send_blocking(UiMessage::HostTick(format!(
            "Host 加密推送 {:.1} fps（帧 #{fid}，分片 {}/s）",
            self.frames as f64 / secs,
            self.chunks
        )));
        self.last = now;
        self.frames = 0;
        self.bytes = 0;
        self.chunks = 0;
    }
}

/// 客户端首帧/播放中断诊断：明确区分网络收包、重组认证和解码器输出。
pub(crate) fn client_video_diagnostic(
    video_packets: u64,
    decode_inputs: u64,
    decode_waiting: u64,
    decode_errors: u64,
    rx: hermitix_transport::secure::FrameReceiveStats,
) -> String {
    trf!(
        "cf.video_diag",
        &[
            ("vp", &video_packets.to_string()),
            ("cd", &rx.completed.to_string()),
            ("as", &rx.assembling.to_string()),
            ("id", &rx.incomplete_dropped.to_string()),
            ("af", &rx.auth_failed.to_string()),
            ("di", &decode_inputs.to_string()),
            ("dw", &decode_waiting.to_string()),
            ("de", &decode_errors.to_string()),
        ]
    )
}

/// Client 分发循环：同一 socket 收包 → 按 stream_kind 分流：
/// 视频分片重组解密 → 按 MediaKind 解码 → BGRA8 → UI；音频分片 → 抖动缓冲。
/// `jitter` 为 Some 时启用音频通道（分发与视频共用同一 UDP 端口）。
/// 解码器按 MediaKind 懒创建并跨帧复用（H.264 解码器需维持参考帧/SPS 状态）。
/// 线程管线参数直传：拆参数结构体会拉长全部调用点且无行为收益，按管线惯例放行。
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_client_frames(
    stop: Arc<AtomicBool>,
    socket: Arc<UdpSocket>,
    ctx: SessionContext,
    tx: &async_channel::Sender<UiMessage>,
    jitter: Option<(Arc<Mutex<AudioJitterBuffer>>, Arc<AtomicBool>)>,
    decoder_choice: VideoDecoderChoice,
    // 用户在引导卡内完成登录前首帧不会来，首帧宽限放宽（有界）。
    host_guidance: bool,
    revocation: Option<RevocationWatch>,
    rotation_packets: Arc<AtomicU64>,
    rotation_jumps: Arc<AtomicU64>,
    // D2 修复（P1c）：客户端输入域三发送器句柄——§10 切换时点与 av 域接收器
    // 对称切换（hermitix-client dispatch.rs apply_switch 模式）。
    input_handle: InputHandle,
    display_handle: DisplayHandle,
    command_handle: Option<CommandHandle>,
    rekey_target: Option<String>,
) -> Result<()> {
    let mut receiver = SecureFrameReceiver::detached(ctx.clone());
    let mut audio_rx = jitter
        .as_ref()
        .map(|_| SecureAudioReceiver::detached(ctx.clone()));
    // M4-E：显示模式回执接收（Host → Client，av_key 域）。
    let mut display_result_rx = SecureDisplayReceiver::detached(ctx.clone(), DisplayFlow::Result);
    // R3：主机指令回执接收（Host → Client，av_key 域）。
    let mut command_result_rx = SecureCommandReceiver::detached(ctx.clone(), CommandFlow::Result);
    // v0.6 按键映射（修 A6）：输入回执 Nack 接收（Host → Client，av_key 域）。
    let mut nack_rx = SecureNackReceiver::detached(ctx.clone());
    let mut jpeg_dec: Option<Box<dyn VideoDecoder>> = None;
    let mut h264_dec: Option<Box<dyn VideoDecoder>> = None;
    // R1 HDR（v0.7）：HEVC 解码槽（客户端回放切片接入真解码器；此前
    // media 层 select_decoder 对 H265 返回显式「不支持」，异常场景报错）。
    let mut hevc_dec: Option<Box<dyn VideoDecoder>> = None;
    let mut h264_size: Option<(u32, u32)> = None;
    // R6 P2（v0.11）：上次上报的镜像标记（变化才发 UiMessage::MirrorView）。
    let mut last_mirror_view = false;
    socket
        .set_read_timeout(Some(Duration::from_millis(DISPATCH_TIMEOUT_MS)))
        .map_err(|e| HermitixError::Network(e.to_string()))?;
    let _ = tx.send_blocking(UiMessage::Status(tr!("cf.client_listening")));
    let mut buf = vec![0u8; 65535];
    let mut last_stat = Instant::now();
    let mut frames = 0u64;
    let mut lost = 0u64;
    let mut bytes = 0u64;
    let mut prev_fid: Option<u64> = None;
    let mut audio_frames = 0u64;
    let mut decoder_named = false;
    // R1 HDR（v0.7 P2-C）：首帧 HDR 状态行只报一次（后续由观看页统计行实况呈现）。
    let mut hdr_reported = false;
    let started = Instant::now();
    let mut last_decoded: Option<Instant> = None;
    let first_frame_grace = if host_guidance {
        GUIDE_FIRST_FRAME_GRACE
    } else {
        FIRST_FRAME_TIMEOUT
    };
    let mut last_diag = Instant::now();
    let mut video_packets = 0u64;
    let mut encrypted_packets = 0u64;
    let mut decode_inputs = 0u64;
    let mut decode_waiting = 0u64;
    let mut decode_errors = 0u64;
    while !stop.load(Ordering::Relaxed) {
        encrypted_packets = encrypted_packets.wrapping_add(1);
        rotation_packets.store(encrypted_packets, Ordering::Relaxed);
        rotation_jumps.store(receiver.epoch_jump_count(), Ordering::Relaxed);
        // 上层按永久错误处理 → **不自动重连/重配**（撤销若被自动重连抵消 = 没撤销）。
        if let Some(watch) = revocation.as_ref() {
            if watch.is_revoked() {
                let _ = tx.send_blocking(UiMessage::Status(tr!("cf.trust_revoked_status")));
                // 失败理由经 classify_failure → on_failed → set_connect_error 上屏；
                // 与 client_start 的 rt.trust_revoked_hint 同族口径。
                return Err(HermitixError::TrustRevoked(tr!("cf.trust_revoked_detail")));
            }
        }
        let now = Instant::now();
        let diagnostic = client_video_diagnostic(
            video_packets,
            decode_inputs,
            decode_waiting,
            decode_errors,
            receiver.stats(),
        );
        if last_diag.elapsed() >= Duration::from_secs(2) {
            let _ = tx.send_blocking(UiMessage::Status(diagnostic.clone()));
            last_diag = now;
        }
        if let Some(reason) = video_stall_reason(started, last_decoded, now, first_frame_grace) {
            return Err(HermitixError::Network(trf!(
                "cf.stall_wrap",
                &[("r", &reason), ("d", &diagnostic)]
            )));
        }
        let (n, _) = match socket.recv_from(&mut buf) {
            Ok(v) => v,
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(e) => {
                return Err(HermitixError::Network(trf!(
                    "cf.recv_fail",
                    &[("e", &e.to_string())]
                )))
            }
        };
        let packet_kind = stream_kind(&buf[..n]);
        if packet_kind == StreamKind::Video {
            video_packets += 1;
        }
        // 音频分流：解密 → 抖动缓冲（seq = 音频帧号，晚到/空洞由缓冲处理）。
        // M4-E 显示模式回执分流：主机执行结论 → UI 观看页显示模式区。
        if packet_kind == StreamKind::DisplayResult {
            if let Some(DisplayPacket::Report(report)) = display_result_rx.feed_packet(&buf[..n]) {
                let _ = tx.send_blocking(UiMessage::DisplayReport(report));
            }
            continue;
        }
        // R3 主机指令回执分流：受理/失败结论 → UI 观看页与日志面板。
        if packet_kind == StreamKind::CommandResult {
            match command_result_rx.feed_packet(&buf[..n]) {
                Some(CommandPacket::Report(report)) => {
                    let _ = tx.send_blocking(UiMessage::HostCommandReport(report));
                }
                Some(CommandPacket::RekeyAck(ack)) => {
                    // D2 修复（活纪元）：确认的新纪元必须按接收器活值算（R4 口径，
                    // hermitix-client dispatch.rs targets_epoch 同构）——握手快照
                    // ctx.epoch 会让第二轮起的确认与发起记录失配（拒绝切换）。
                    // 首轮行为与旧代码一致（活值 = 握手纪元）。
                    let step = hermitix_transport::secure::rotation::handle_rekey_ack(
                        receiver.epoch(),
                        &ack,
                    );
                    match step {
                        hermitix_transport::secure::rotation::RotationStep::Switch {
                            epoch,
                            switch_at_seq,
                        } => {
                            let initiated = match crate::runtime::take_initiated_rotation() {
                                Some(i) => i,
                                None => {
                                    tracing::warn!("§10：收到轮换确认但没有对应的已发起记录");
                                    continue;
                                }
                            };
                            if !crate::runtime::initiated_matches(&initiated, epoch, switch_at_seq)
                            {
                                tracing::warn!("§10：轮换确认与已发起记录不一致（拒绝切换）");
                                let _ =
                                    tx.send_blocking(UiMessage::Status(tr!("cf.rekey_mismatch")));
                                continue;
                            }
                            let keys =
                                match hermitix_transport::secure::rotation::derive_rotation_keys(
                                    ctx.session_id,
                                    &initiated.own,
                                    ack.new_pub,
                                ) {
                                    Ok(keys) => keys,
                                    Err(e) => {
                                        tracing::warn!("§10：轮换密钥派生失败: {e}");
                                        continue;
                                    }
                                };
                            let grace = hermitix_crypto::KEY_ROTATION_GRACE;
                            receiver.switch_to(epoch, keys.av, grace);
                            command_result_rx.switch_to(epoch, keys.av, grace);
                            nack_rx.switch_to(epoch, keys.av, grace);
                            display_result_rx.switch_to(epoch, keys.av, grace);
                            if let Some(audio) = audio_rx.as_mut() {
                                audio.switch_to(epoch, keys.av, grace);
                            }
                            // D2 修复：输入域发送器同一切换点对称切换（hermitix-client
                            // dispatch.rs apply_switch 模式）：input/display/command ←
                            // 新纪元 + input 域新钥。留在旧钥 = KEY_ROTATION_GRACE 后
                            // 主机拒收输入/指令/显示切换包（多轮静默失效）。
                            crate::runtime::switch_input_senders(
                                &input_handle,
                                &display_handle,
                                command_handle.as_ref(),
                                epoch,
                                keys.input,
                                grace,
                            );
                            crate::runtime::set_pending_rotation(crate::runtime::PendingRotation {
                                session_id: ctx.session_id,
                                new_epoch: epoch,
                                new_input_key: keys.input,
                                new_av_key: keys.av,
                                grace,
                                switch_at_seq,
                            });
                            tracing::info!(
                                "§10：客户端已切换会话密钥（纪元 {} → {}，切换点 seq {}）",
                                ctx.epoch,
                                epoch,
                                switch_at_seq,
                            );
                            let _ = tx.send_blocking(UiMessage::Status(tr!("status.key_rotated")));
                            // D2 发现 i 修复（P1c 条目 10）：轮换完成即重置跳变计数 +
                            // 立即回写镜像——keepalive 触发（client_start.rs:431）读
                            // rotation_jumps 镜像（分发循环每拍从 receiver 重存，但立即回写
                            // 消除陈旧窗）；粘性计数会让 keepalive 每拍重复发起（churn）。
                            receiver.reset_epoch_jump_count();
                            rotation_jumps.store(receiver.epoch_jump_count(), Ordering::Relaxed);
                        }
                        hermitix_transport::secure::rotation::RotationStep::Reject { reason } => {
                            tracing::warn!("§10：轮换确认被拒（{reason}）");
                            let _ = tx.send_blocking(UiMessage::Status(trf!(
                                "cf.rekey_rejected",
                                &[("r", &reason.to_string())]
                            )));
                        }
                        hermitix_transport::secure::rotation::RotationStep::Respond { .. } => {
                            tracing::warn!("§10：客户端侧不应收到轮换请求（协议方向错配）");
                        }
                    }
                }
                Some(CommandPacket::Command(cmd)) => match cmd {
                    HostCommand::Rekey { payload_hex } => {
                        let payload =
                            match hermitix_transport::secure::rekey::RekeyPayload::from_hex(
                                payload_hex.as_str(),
                            ) {
                                Some(payload) => payload,
                                None => {
                                    tracing::warn!("§10：主机轮换请求载荷格式非法");
                                    continue;
                                }
                            };
                        // D2 修复（活纪元）：递增性校验按接收器活值——握手快照会让
                        // 第二轮起的旧请求放行/新纪元请求被拒。首轮行为与旧代码一致。
                        let step = hermitix_transport::secure::rotation::handle_rekey_request(
                            receiver.epoch(),
                            &payload,
                        );
                        match step {
                            hermitix_transport::secure::rotation::RotationStep::Respond {
                                epoch,
                                switch_at_seq,
                            } => {
                                let own = match hermitix_crypto::IdentityKeypair::generate() {
                                    Ok(kp) => kp,
                                    Err(e) => {
                                        tracing::warn!("§10：生成轮换临时身份失败: {e}");
                                        continue;
                                    }
                                };
                                let keys =
                                    match hermitix_transport::secure::rotation::derive_rotation_keys(
                                        ctx.session_id,
                                        &own,
                                        payload.new_pub,
                                    ) {
                                        Ok(keys) => keys,
                                        Err(e) => {
                                            tracing::warn!("§10：轮换密钥派生失败: {e}");
                                            continue;
                                        }
                                    };
                                let ack = hermitix_core::RekeyAck {
                                    new_pub: own.public_bytes(),
                                    switch_at_seq,
                                };
                                let mut acked = false;
                                if let (Some(ch), Some(target)) = (&command_handle, &rekey_target) {
                                    let mut guard = ch.lock().unwrap_or_else(|e| e.into_inner());
                                    if let Some(sender) = guard.as_mut() {
                                        match sender.send_rekey_ack_to_host(&ack, target) {
                                            Ok(()) => acked = true,
                                            Err(e) => tracing::warn!("§10：轮换确认发送失败: {e}"),
                                        }
                                    }
                                }
                                if !acked {
                                    tracing::warn!(
                                        "§10：无法回送轮换确认（命令通道不可用）——不切换 ✓"
                                    );
                                    continue;
                                }
                                let grace = hermitix_crypto::KEY_ROTATION_GRACE;
                                receiver.switch_to(epoch, keys.av, grace);
                                command_result_rx.switch_to(epoch, keys.av, grace);
                                nack_rx.switch_to(epoch, keys.av, grace);
                                display_result_rx.switch_to(epoch, keys.av, grace);
                                if let Some(audio) = audio_rx.as_mut() {
                                    audio.switch_to(epoch, keys.av, grace);
                                }
                                // D2 修复：输入域发送器同一切换点对称切换（RekeyAck
                                // 分支同款；确认已经旧钥发出——ack 成功才切换，时序忠实）。
                                crate::runtime::switch_input_senders(
                                    &input_handle,
                                    &display_handle,
                                    command_handle.as_ref(),
                                    epoch,
                                    keys.input,
                                    grace,
                                );
                                crate::runtime::set_pending_rotation(
                                    crate::runtime::PendingRotation {
                                        session_id: ctx.session_id,
                                        new_epoch: epoch,
                                        new_input_key: keys.input,
                                        new_av_key: keys.av,
                                        grace,
                                        switch_at_seq,
                                    },
                                );
                                tracing::info!(
                                    "§10：客户端已响应主机轮换请求（纪元 {} → {}，切换点 seq {}）",
                                    ctx.epoch,
                                    epoch,
                                    switch_at_seq,
                                );
                                // D2 发现 i 修复（P1c 条目 10）：轮换完成即重置跳变计数 +
                                // 立即回写镜像——keepalive 触发（client_start.rs:431）读
                                // rotation_jumps 镜像；粘性计数会让 keepalive 每拍重复发起（churn）。
                                receiver.reset_epoch_jump_count();
                                rotation_jumps
                                    .store(receiver.epoch_jump_count(), Ordering::Relaxed);
                            }
                            hermitix_transport::secure::rotation::RotationStep::Reject {
                                reason,
                            } => {
                                tracing::warn!("§10：主机轮换请求被拒（{reason}）");
                            }
                            hermitix_transport::secure::rotation::RotationStep::Switch {
                                ..
                            } => {
                                tracing::warn!("§10：客户端侧不应收到轮换确认（协议方向错配）");
                            }
                        }
                    }
                    HostCommand::RekeyAck { .. } => {
                        tracing::warn!("§10：指令方向收到轮换确认（协议方向错配）");
                    }
                    _ => {
                        tracing::warn!("§10：收到未支持的指令载荷（由会话控制流程处理）");
                    }
                },
                None => {}
            }
            continue;
        }
        // v0.6 按键映射（修 A6）：输入回执 Nack 分流——主机注入失败
        // （未知键名/不支持组合）→ UI 非模态提示；seq 不匹配自检 ping
        // 的映射条目时仅进日志，不打扰用户。
        if packet_kind == StreamKind::InputResult {
            if let Some(nack) = nack_rx.feed_packet(&buf[..n]) {
                let _ = tx.send_blocking(UiMessage::InputNack(nack));
            }
            continue;
        }
        if let Some(audio_rx) = audio_rx.as_mut() {
            if packet_kind == StreamKind::Audio {
                if let Some((seq, plain)) = audio_rx.feed_packet(&buf[..n]) {
                    audio_frames += 1;
                    if let Some((jb, gate)) = jitter.as_ref() {
                        // 音频关闭期间不填缓冲（水位停滞），开启后从新帧继续。
                        if gate.load(Ordering::Relaxed) {
                            if let Ok(mut jb) = jb.lock() {
                                jb.push(seq, frame_from_bytes(&plain));
                            }
                        }
                    }
                    if audio_frames.is_multiple_of(100) {
                        let level = jitter
                            .as_ref()
                            .and_then(|(j, _)| j.lock().ok().map(|g| g.level_ms()))
                            .unwrap_or(0);
                        let _ = tx.send_blocking(UiMessage::AudioLevel(level));
                    }
                }
                continue;
            }
        }
        if let Some((fid, payload)) = receiver.feed_packet(&buf[..n]) {
            bytes += payload.len() as u64;
            let (kind, data) = match unpack_payload(&payload) {
                Some(v) => v,
                None => {
                    let _ = tx.send_blocking(UiMessage::Error(tr!("cf.payload_invalid")));
                    continue;
                }
            };
            // R1 HDR（v0.7 P2-C）：协议 v2 下剥离尾随 FrameMeta（幂等安全——
            // 无合法尾随段（旧端/帧类型不符）时 strip 返回 None，载荷原样可用；
            // 主机仅对 pipe.hdr 帧附加，SDR 帧不挂载）。位深/色彩空间决定
            // HDR 实况：HDR 帧走 HEVC Main10 同步解码 + P010→BGRA
            // PQ→SDR Reinhard(203nit) 色调映射（media 层 p010 管线）。
            let (data, hdr_now, mirror_now) = if ctx.protocol_version >= consts::PROTOCOL_VERSION {
                match strip_frame_meta(data) {
                    Some((stripped, meta)) => (
                        stripped,
                        matches!(meta.color_depth, ColorDepth::Hdr10)
                            || matches!(meta.color_space, ColorSpace::Bt2020Pq),
                        meta.mirror,
                    ),
                    None => (data, false, false),
                }
            } else {
                (data, false, false)
            };
            // R6 P2（v0.11）：镜像标记变化才报 UI（每帧必报会把消息泵打爆）；
            // 主机切模式后首帧即触发，断线重连以新会话首帧重新同步。
            if mirror_now != last_mirror_view {
                last_mirror_view = mirror_now;
                let _ = tx.send_blocking(UiMessage::MirrorView(mirror_now));
            }
            if kind == MediaKind::H264 {
                let annexb = hermitix_media::annexb::lp_to_annexb(data);
                if let Some(size) = hermitix_media::sps::frame_size(&annexb) {
                    if let Some(old) = h264_size {
                        if old != size {
                            // MS H.264 MFT 热改输入/输出类型后可能持续 NEED_MORE_INPUT。
                            // 先释放旧 MFT，再创建新实例；socket、握手和输入线程均保持。
                            h264_dec = None;
                            let _ = tx.send_blocking(UiMessage::Status(trf!(
                                "cf.h264_resolution_change",
                                &[("old", &format!("{old:?}")), ("size", &format!("{size:?}"))]
                            )));
                        }
                    }
                    h264_size = Some(size);
                }
            }
            let slot = match kind {
                MediaKind::Jpeg => &mut jpeg_dec,
                MediaKind::H264 => &mut h264_dec,
                MediaKind::H265 => &mut hevc_dec,
            };
            if slot.is_none() {
                // R4：按配置档位选择解码器（JPEG 载荷恒软解；档位只约束 H.264 路径）。
                *slot = Some(select_decoder(decoder_choice, kind));
            }
            if let Some(dec) = slot.as_mut() {
                // 首帧时上报解码器（编码器指示，统计面板常驻信息）。
                if !decoder_named {
                    decoder_named = true;
                    let _ = tx.send_blocking(UiMessage::Status(trf!(
                        "cf.client_receiving",
                        &[("d", &dec.name())]
                    )));
                }
                decode_inputs += 1;
                match dec.decode(data) {
                    Ok(Some((w, h, bgra))) => {
                        last_decoded = Some(Instant::now());
                        // R1 HDR（v0.7 P2-C）：首帧 HDR 解码成功才报「已接入」
                        // ——能力位与帧元数据只是声明，画面真到呈现端才算数。
                        if hdr_now && !hdr_reported {
                            hdr_reported = true;
                            let _ = tx.send_blocking(UiMessage::Status(tr!("cf.hdr_connected")));
                        }
                        // frame_id 跳变 = 丢帧（分片丢失/解密失败/超时清除）。
                        if let Some(p) = prev_fid {
                            if fid > p + 1 {
                                lost += fid - p - 1;
                            }
                        }
                        prev_fid = Some(fid);
                        frames += 1;
                        if last_stat.elapsed() >= Duration::from_secs(1) {
                            let secs = last_stat.elapsed().as_secs_f64();
                            let (audio_ms, underruns) = jitter
                                .as_ref()
                                .and_then(|(j, _)| j.lock().ok())
                                .map(|g| {
                                    let s = g.stats();
                                    (g.level_ms(), s.underruns)
                                })
                                .unwrap_or((0, 0));
                            let _ = tx.send_blocking(UiMessage::Stats(StreamStats {
                                host: false,
                                fps: frames as f64 / secs,
                                mbps: bytes as f64 * 8.0 / secs / 1e6,
                                chunks: 0,
                                lost,
                                audio_ms,
                                underruns,
                                encoder: String::new(),
                                // R1 HDR（v0.7 P2-C）：HDR 帧在链实时标注（观看页
                                // 统计行尾追加；SDR 帧留空——「空」即 SDR 现状）。
                                hdr: if hdr_now {
                                    "HDR 10bit（PQ→SDR）".into()
                                } else {
                                    String::new()
                                },
                            }));
                            last_stat = Instant::now();
                            frames = 0;
                            lost = 0;
                            bytes = 0;
                        }
                        // 可能在此刻才被置位——不再把画面推给已停的 UI 通道。
                        // 否则 stop() 返回后通道里会残留一帧「合法在途帧」，
                        // 被停机语义误判为持续产出。
                        if stop.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        let _ = tx.send_blocking(UiMessage::Frame(fid, bgra, w, h));
                    }
                    Ok(None) => {
                        decode_waiting += 1;
                    }
                    Err(e) => {
                        decode_errors += 1;
                        let _ = tx.send_blocking(UiMessage::Error(trf!(
                            "cf.decode_failed",
                            &[("k", kind.label()), ("e", &e.to_string())]
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}
