//! 客户端分发循环（twin runtime/client_frames.rs:128-601 run_client_frames 抽取版）。
//!
//! 同一 socket 收包 → 按 stream_kind 分流：
//! - 视频分片：重组解密（SecureFrameReceiver）→ unpack_payload → v2 FrameMeta 剥离
//!   → 按 MediaKind 懒建解码器（H.264 SPS 测尺寸/分辨率变化重建）→ (w,h,BGRA8)
//!   → sink.on_video_frame；frame_id 跳变计丢帧；
//! - 音频分片：重组解密 → 抖动缓冲 push（门控开时）；
//! - 输入回执（Nack）→ sink.on_input_nack；
//! - 指令回执：§10 密钥轮换处理（RekeyAck 消费 / 主机 Rekey 应答）——保留 twin 语义；
//! - 显示模式回执：v1 无 FFI 面，消费后丢弃（保持接收器簿记）。
//!
//! 抽取剥离（设计 §3/附录 E，留 twin 的部分）：UiMessage 通道、tr!/trf!（→tracing）、
//! Config（解码器档位改参数直传）、RevocationWatch（R8：v1 不含，看门狗兜底）、
//! 每秒 UI 诊断/Stats 上报（→ 统计单元）、HostTicker（主机侧专用）。
//! 看门狗（video_stall_reason）与 twin stream.rs:13-27 同语义，文案改纯字符串。

use crate::audio::AudioChannel;
use crate::input::InputSenderHandle;
use crate::rotation::{rekey_ack, RotationState, ROTATION_GRACE};
use crate::sink::{MediaSink, StatsCell};
use hermitix_audio::frame_from_bytes;
use hermitix_core::{
    strip_frame_meta, unpack_payload, AppEntry, HermitixError, HostCommand, HostCommandReport,
    MediaKind, Result, VideoDecoderChoice, PROTOCOL_VERSION,
};
use hermitix_media::{annexb, select_decoder, sps, VideoDecoder};
use hermitix_session::SessionContext;
use hermitix_transport::secure::{
    rekey::RekeyPayload,
    rotation::{derive_rotation_keys, handle_rekey_ack, handle_rekey_request, RotationStep},
    stream_kind, CommandFlow, CommandPacket, DisplayFlow, SecureAudioReceiver,
    SecureCommandReceiver, SecureCommandSender, SecureDisplayReceiver, SecureFrameReceiver,
    SecureNackReceiver, StreamKind,
};
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 分发循环读超时（毫秒）：到点回循环顶部查 stop/看门狗（twin types.rs:55 同源）。
pub(crate) const DISPATCH_TIMEOUT_MS: u64 = 200;
/// 首帧宽限（常规）：超时未见首帧拆会话（twin types.rs:59 同源）。
pub(crate) const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
/// 播放中断判定：解码停摆超过该时长拆会话（twin types.rs:61 同源）。
pub(crate) const FRAME_GAP_TIMEOUT: Duration = Duration::from_secs(12);
/// 主机桌面不可见（登录引导等）时的首帧宽限（twin types.rs:136 同源）。
pub(crate) const GUIDE_FIRST_FRAME_GRACE: Duration = Duration::from_secs(120);

/// 客户端视频看门狗（twin stream.rs:13-27 抽取版）：区分「从未出首帧」与
/// 「播放中断」，两者都有界，超限返回拆会话理由（纯字符串，无 i18n）。
pub(crate) fn video_stall_reason(
    started: Instant,
    last_decoded: Option<Instant>,
    now: Instant,
    first_frame_grace: Duration,
) -> Option<String> {
    match last_decoded {
        None if now.duration_since(started) >= first_frame_grace => Some(format!(
            "{} 秒未收到首帧，会话拆除",
            first_frame_grace.as_secs()
        )),
        Some(last) if now.duration_since(last) >= FRAME_GAP_TIMEOUT => Some(format!(
            "视频中断：{} 秒无新帧，会话拆除",
            FRAME_GAP_TIMEOUT.as_secs()
        )),
        _ => None,
    }
}

/// 分发线程参数（单调用点 lib.rs::start；聚合结构体避免参数爆炸）。
pub(crate) struct DispatchParams {
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) socket: Arc<UdpSocket>,
    pub(crate) ctx: SessionContext,
    pub(crate) sink: Arc<dyn MediaSink>,
    pub(crate) audio: AudioChannel,
    pub(crate) audio_on: Arc<AtomicBool>,
    pub(crate) decoder_choice: VideoDecoderChoice,
    /// 首帧宽限：常规 FIRST_FRAME_TIMEOUT / 引导 GUIDE_FIRST_FRAME_GRACE。
    pub(crate) first_frame_grace: Duration,
    pub(crate) rotation: Arc<RotationState>,
    pub(crate) rotation_packets: Arc<AtomicU64>,
    pub(crate) rotation_jumps: Arc<AtomicU64>,
    pub(crate) command_handle: Arc<Mutex<Option<SecureCommandSender>>>,
    /// ②b：list_apps 回接待取槽（分发线程填，[`MediaSession::list_apps`] 取）；
    /// 仅带 payload 的回执进入——其余指令回执维持「消费即弃」旧口径。
    pub(crate) pending_app_list: Arc<Mutex<Option<HostCommandReport>>>,
    /// ②c：start_app 回接待取槽（分发线程填，[`MediaSession::start_app`] 取）。
    /// 与 pending_app_list 的区分：payload 形状——数组 = ②b 目录，对象 = ②c
    /// 采集目标 echo（见 handle_command_result 分流注释）。
    pub(crate) pending_capture_target: Arc<Mutex<Option<HostCommandReport>>>,
    /// §10 应答/确认的回送目标（host "ip:port"）。
    pub(crate) rekey_target: String,
    pub(crate) input_handle: InputSenderHandle,
    /// 活纪元（R4：epoch() 读此值，非握手快照）。
    pub(crate) epoch_live: Arc<AtomicU32>,
    pub(crate) stats: Arc<StatsCell>,
}

/// §10 切换目标组：av 域接收器五个 + 输入域发送器两个 + 活纪元。
/// 同一切换点全量 switch_to（与主机侧 io.rs:394-403 对称）。
struct SwitchTargets<'a> {
    video: &'a mut SecureFrameReceiver,
    audio: &'a mut Option<SecureAudioReceiver>,
    nack: &'a mut SecureNackReceiver,
    display: &'a mut SecureDisplayReceiver,
    command_result: &'a mut SecureCommandReceiver,
    input: &'a InputSenderHandle,
    command: &'a Arc<Mutex<Option<SecureCommandSender>>>,
    epoch_live: &'a AtomicU32,
}

/// 执行全量密钥/纪元切换（协议 §10）。输入域发送器一并切换是抽取版修正
/// （twin 客户端漏切，多轮轮换即失效——见 rotation.rs 头注）。
fn apply_switch(t: &mut SwitchTargets, epoch: u32, keys: &hermitix_crypto::SessionKeys) {
    let grace = ROTATION_GRACE;
    t.video.switch_to(epoch, keys.av, grace);
    if let Some(a) = t.audio.as_mut() {
        a.switch_to(epoch, keys.av, grace);
    }
    t.nack.switch_to(epoch, keys.av, grace);
    t.display.switch_to(epoch, keys.av, grace);
    t.command_result.switch_to(epoch, keys.av, grace);
    if let Ok(mut g) = t.input.lock() {
        if let Some(s) = g.as_mut() {
            s.switch_to(epoch, keys.input, grace);
        }
    }
    if let Ok(mut g) = t.command.lock() {
        if let Some(s) = g.as_mut() {
            s.switch_to(epoch, keys.input, grace);
        }
    }
    t.epoch_live.store(epoch, Ordering::Release);
}

/// 分发主循环（线程体；返回 Err = 会话终断，lib.rs 据此上报 on_session_lost）。
pub(crate) fn run_dispatch(p: DispatchParams) -> Result<()> {
    let DispatchParams {
        stop,
        socket,
        ctx,
        sink,
        audio,
        audio_on,
        decoder_choice,
        first_frame_grace,
        rotation,
        rotation_packets,
        rotation_jumps,
        command_handle,
        rekey_target,
        input_handle,
        epoch_live,
        stats,
        pending_app_list,
        pending_capture_target,
    } = p;
    let mut receiver = SecureFrameReceiver::detached(ctx.clone());
    let mut audio_rx = Some(SecureAudioReceiver::detached(ctx.clone()));
    // M4-E：显示模式回执接收（Host → Client，av_key 域）；v1 无 FFI 面，仅消费。
    let mut display_result_rx = SecureDisplayReceiver::detached(ctx.clone(), DisplayFlow::Result);
    // R3：主机指令回执接收（Host → Client，av_key 域）：§10 轮换走此通道。
    let mut command_result_rx = SecureCommandReceiver::detached(ctx.clone(), CommandFlow::Result);
    // v0.6：输入回执 Nack 接收（Host → Client，av_key 域）。
    let mut nack_rx = SecureNackReceiver::detached(ctx.clone());
    // 解码器槽按 MediaKind 懒建并跨帧复用（H.264 需维持参考帧/SPS 状态）。
    let mut jpeg_dec: Option<Box<dyn VideoDecoder>> = None;
    let mut h264_dec: Option<Box<dyn VideoDecoder>> = None;
    let mut hevc_dec: Option<Box<dyn VideoDecoder>> = None;
    let mut h264_size: Option<(u32, u32)> = None;
    socket
        .set_read_timeout(Some(Duration::from_millis(DISPATCH_TIMEOUT_MS)))
        .map_err(|e| HermitixError::Network(e.to_string()))?;
    let mut buf = vec![0u8; 65535];
    let mut prev_fid: Option<u64> = None;
    let started = Instant::now();
    let mut last_decoded: Option<Instant> = None;
    let mut encrypted_packets = 0u64;
    while !stop.load(Ordering::Relaxed) {
        // 轮换触发数据源（keepalive 线程消费）：收包计数 + 纪元跳变计数。
        encrypted_packets = encrypted_packets.wrapping_add(1);
        rotation_packets.store(encrypted_packets, Ordering::Relaxed);
        rotation_jumps.store(receiver.epoch_jump_count(), Ordering::Relaxed);
        let now = Instant::now();
        if let Some(reason) = video_stall_reason(started, last_decoded, now, first_frame_grace) {
            let diag = receiver.stats();
            return Err(HermitixError::Network(format!(
                "{reason}（接收统计: completed={} assembling={} incomplete_dropped={} auth_failed={}）",
                diag.completed, diag.assembling, diag.incomplete_dropped, diag.auth_failed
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
                return Err(HermitixError::Network(format!("接收失败: {e}")));
            }
        };
        match stream_kind(&buf[..n]) {
            StreamKind::Video => {
                stats.bump_video_packets();
                if let Some((fid, payload)) = receiver.feed_packet(&buf[..n]) {
                    let (kind, data) = match unpack_payload(&payload) {
                        Some(v) => v,
                        None => {
                            sink.on_video_error(
                                HermitixError::Decode("视频载荷缺 MediaKind 标签".into()).code(),
                                "视频载荷缺 MediaKind 标签",
                            );
                            continue;
                        }
                    };
                    // 协议 v2：剥离尾随 FrameMeta（幂等——无合法尾随段原样可用）。
                    // mirror/HDR 的 UI 语义留 twin；v1 面只关心解码载荷本身。
                    let data = if ctx.protocol_version >= PROTOCOL_VERSION {
                        match strip_frame_meta(data) {
                            Some((stripped, _meta)) => stripped,
                            None => data,
                        }
                    } else {
                        data
                    };
                    // H.264：SPS 测分辨率；变化则弃旧解码器创新实例
                    // （MF MFT 热改类型可能持续 NEED_MORE_INPUT，twin 同策略）。
                    if kind == MediaKind::H264 {
                        let annexb_data = annexb::lp_to_annexb(data);
                        if let Some(size) = sps::frame_size(&annexb_data) {
                            if let Some(old) = h264_size {
                                if old != size {
                                    h264_dec = None;
                                    tracing::info!(
                                        "H.264 分辨率变化 {old:?} → {size:?}，重建解码器"
                                    );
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
                        // JPEG 载荷恒软解；档位只约束 H.264/HEVC 路径。
                        *slot = Some(select_decoder(decoder_choice, kind));
                    }
                    if let Some(dec) = slot.as_mut() {
                        match dec.decode(data) {
                            Ok(Some((w, h, bgra))) => {
                                last_decoded = Some(Instant::now());
                                // frame_id 跳变 = 丢帧（分片丢失/解密失败/超时清除）。
                                let lost_delta = match prev_fid {
                                    Some(p) if fid > p + 1 => fid - p - 1,
                                    _ => 0,
                                };
                                prev_fid = Some(fid);
                                stats.record_frame(payload.len(), lost_delta);
                                // 可能在此刻才被置位——不把画面推给已停的管线。
                                if stop.load(Ordering::Relaxed) {
                                    return Ok(());
                                }
                                sink.on_video_frame(fid, w, h, &bgra);
                            }
                            Ok(None) => {
                                stats.bump_decode_waiting();
                            }
                            Err(e) => {
                                stats.bump_decode_errors();
                                // 非致命：丢帧不拆会话，逐条上报（解码域 0x4xxx）。
                                sink.on_video_error(e.code(), &e.to_string());
                            }
                        }
                    }
                }
            }
            StreamKind::Audio => {
                // 音频分流：解密 → 抖动缓冲（seq = 音频帧号，晚到/空洞由缓冲处理）。
                if let Some(rx) = audio_rx.as_mut() {
                    if let Some((seq, plain)) = rx.feed_packet(&buf[..n]) {
                        // 音频关闭期间不填缓冲（水位停滞），开启后从新帧继续。
                        if audio_on.load(Ordering::Relaxed) {
                            audio.note_first_seq(seq);
                            if let Ok(mut jb) = audio.jitter.lock() {
                                jb.push(seq, frame_from_bytes(&plain));
                            }
                        }
                    }
                }
            }
            StreamKind::DisplayResult => {
                // v1 无显示回执 FFI 面：消费即弃（接收器簿记保持推进）。
                let _ = display_result_rx.feed_packet(&buf[..n]);
            }
            StreamKind::InputResult => {
                if let Some(nack) = nack_rx.feed_packet(&buf[..n]) {
                    sink.on_input_nack(nack.seq, &nack.reason, nack.code);
                }
            }
            StreamKind::CommandResult => {
                handle_command_result(
                    &buf[..n],
                    &ctx,
                    &rotation,
                    &rotation_jumps,
                    &command_handle,
                    &pending_app_list,
                    &pending_capture_target,
                    &rekey_target,
                    &mut SwitchTargets {
                        video: &mut receiver,
                        audio: &mut audio_rx,
                        nack: &mut nack_rx,
                        display: &mut display_result_rx,
                        command_result: &mut command_result_rx,
                        input: &input_handle,
                        command: &command_handle,
                        epoch_live: &epoch_live,
                    },
                );
            }
            // Input/Display/Handshake/Unknown：客户端不应收到（主机不下行这些流），忽略。
            _ => {}
        }
    }
    Ok(())
}

/// 指令回执分流：§10 RekeyAck 消费（本端发起的确认）/ 主机 Rekey 请求应答。
/// twin client_frames.rs:252-404 同构；切换动作统一走 apply_switch。
/// 指令回执接收器经 targets.command_result 借用（避免双重可变借用）。
#[allow(clippy::too_many_arguments)]
fn handle_command_result(
    pkt: &[u8],
    ctx: &SessionContext,
    rotation: &RotationState,
    rotation_jumps: &Arc<AtomicU64>,
    command_handle: &Arc<Mutex<Option<SecureCommandSender>>>,
    pending_app_list: &Arc<Mutex<Option<HostCommandReport>>>,
    pending_capture_target: &Arc<Mutex<Option<HostCommandReport>>>,
    rekey_target: &str,
    targets: &mut SwitchTargets,
) {
    let Some(packet) = targets.command_result.feed_packet(pkt) else {
        return;
    };
    match packet {
        CommandPacket::Report(report) => {
            // ②b/②c：带 payload 的回执入待取槽唤醒阻塞方——按 payload 形状分流：
            // 数组 = ②b 目录（list_apps），对象 = ②c 采集目标 echo（start_app）。
            // 两槽独立，互不抢槽；其余回执（重启/切屏等，无 payload）维持
            // 「消费即弃」——不抢槽，既有流程零回归。形状判别只在指令回执
            // （低频）发生，解析成本可忽略。
            if let Some(payload) = &report.payload {
                let slot = if serde_json::from_str::<Vec<AppEntry>>(payload).is_ok() {
                    pending_app_list
                } else {
                    pending_capture_target
                };
                if let Ok(mut guard) = slot.lock() {
                    *guard = Some(report);
                }
            }
        }
        CommandPacket::RekeyAck(ack) => {
            let step = handle_rekey_ack(targets_epoch(targets), &ack);
            match step {
                RotationStep::Switch { epoch, .. } => {
                    let initiated = match rotation.take() {
                        Some(i) => i,
                        None => {
                            tracing::warn!("§10：收到轮换确认但没有对应的已发起记录");
                            return;
                        }
                    };
                    if !RotationState::matches(&initiated, &step) {
                        tracing::warn!("§10：轮换确认与已发起记录不一致（拒绝切换）");
                        return;
                    }
                    let keys =
                        match derive_rotation_keys(ctx.session_id, &initiated.own, ack.new_pub) {
                            Ok(keys) => keys,
                            Err(e) => {
                                tracing::warn!("§10：轮换密钥派生失败: {e}");
                                return;
                            }
                        };
                    apply_switch(targets, epoch, &keys);
                    // D2 发现 i 修复（P1c 条目 10）：轮换完成即重置跳变计数 + 立即回写
                    // 镜像——keepalive 触发（keepalive.rs:62）读 rotation_jumps 镜像；分发
                    // 循环每 200ms 从 receiver 重存，立即回写消除陈旧窗（粘性计数 → churn）。
                    targets.video.reset_epoch_jump_count();
                    rotation_jumps.store(targets.video.epoch_jump_count(), Ordering::Relaxed);
                    tracing::info!(
                        "§10：客户端已切换会话密钥（纪元 {} → {}，切换点 seq {}）",
                        ctx.epoch,
                        epoch,
                        initiated.switch_at_seq
                    );
                }
                RotationStep::Reject { reason } => {
                    tracing::warn!("§10：轮换确认被拒（{reason}）");
                }
                RotationStep::Respond { .. } => {
                    tracing::warn!("§10：客户端侧不应收到轮换请求（协议方向错配）");
                }
            }
        }
        CommandPacket::Command(cmd) => match cmd {
            HostCommand::Rekey { payload_hex } => {
                let payload = match RekeyPayload::from_hex(payload_hex.as_str()) {
                    Some(payload) => payload,
                    None => {
                        tracing::warn!("§10：主机轮换请求载荷格式非法");
                        return;
                    }
                };
                let step = handle_rekey_request(targets_epoch(targets), &payload);
                match step {
                    RotationStep::Respond {
                        epoch,
                        switch_at_seq,
                    } => {
                        let own = match hermitix_crypto::IdentityKeypair::generate() {
                            Ok(kp) => kp,
                            Err(e) => {
                                tracing::warn!("§10：生成轮换临时身份失败: {e}");
                                return;
                            }
                        };
                        let keys = match derive_rotation_keys(ctx.session_id, &own, payload.new_pub)
                        {
                            Ok(keys) => keys,
                            Err(e) => {
                                tracing::warn!("§10：轮换密钥派生失败: {e}");
                                return;
                            }
                        };
                        let ack = rekey_ack(&own, switch_at_seq);
                        // 先回确认再切换：回送失败则不切换（与 twin 同语义——
                        // 半切换状态比不切换更危险）。
                        let mut acked = false;
                        let mut guard = command_handle.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(sender) = guard.as_mut() {
                            match sender.send_rekey_ack_to_host(&ack, rekey_target) {
                                Ok(()) => acked = true,
                                Err(e) => tracing::warn!("§10：轮换确认发送失败: {e}"),
                            }
                        }
                        drop(guard);
                        if !acked {
                            tracing::warn!("§10：无法回送轮换确认（命令通道不可用）——不切换");
                            return;
                        }
                        apply_switch(targets, epoch, &keys);
                        // D2 发现 i 修复（P1c 条目 10）：轮换完成即重置跳变计数 + 立即回写
                        // 镜像——keepalive 触发（keepalive.rs:62）读 rotation_jumps 镜像；分发
                        // 循环每 200ms 从 receiver 重存，立即回写消除陈旧窗（粘性计数 → churn）。
                        targets.video.reset_epoch_jump_count();
                        rotation_jumps.store(targets.video.epoch_jump_count(), Ordering::Relaxed);
                        tracing::info!(
                            "§10：客户端已响应主机轮换请求（纪元 {} → {}，切换点 seq {}）",
                            ctx.epoch,
                            epoch,
                            switch_at_seq
                        );
                    }
                    RotationStep::Reject { reason } => {
                        tracing::warn!("§10：主机轮换请求被拒（{reason}）");
                    }
                    RotationStep::Switch { .. } => {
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
    }
}

/// 活纪元读取（§10 的 current_epoch 口径）：接收器活值，非握手快照（R4）。
fn targets_epoch(t: &SwitchTargets) -> u32 {
    t.epoch_live.load(Ordering::Acquire)
}
