//! runtime 的host_cpu段（按规则 22 从 runtime.rs 拆出）。

use super::*;

#[allow(clippy::too_many_arguments)]
pub(crate) fn host_cpu_loop(
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    last_seen: Arc<AtomicU64>,
    socket: Arc<UdpSocket>,
    target: &str,
    settings: VideoSettings,
    ctx: SessionContext,
    tx: &async_channel::Sender<UiMessage>,
    video_settings: Arc<Mutex<VideoSettings>>,
    // GPU 环境性失败后的重试许可：true 时按 2s→30s 指数退避在后台探测 GPU，
    // 探测成功即返回 Reconfigure 切回 GPU 管线（外层 run_host_capture 重建）。
    gpu_retry: bool,
    // R6 P1：按显示模式解析出的推流源显示器索引（不改写 settings，
    // settings_changed 仍按用户原始配置判定 Reconfigure）。
    effective_monitor: u32,
) -> Result<CaptureFlow> {
    // R1 v0.7 / R5：GPU 后台重试探测需带握手裁决位（对端 HEVC 能力 + 协议版本
    // + 客户端 HDR 请求），在 ctx 移入发送器前取出（SessionContext 非 Copy）。
    #[allow(unused_variables)]
    let retry_gates = HdrGates::from_ctx(&ctx);
    let mut capturer = Capturer::new_for(settings.quality, effective_monitor)?;
    // v0.18.0（双驱动一键切换）+ v0.17.0（锁屏捕获核心）：
    // 先按用户配置的后端偏好 resolve 出**实际可用**的后端，再决定是否
    // 建 VDD 帧通道。resolve() 只做廉价探测（命名映射读魔数 / CCD 枚举），
    // 没有可用后端时整块直接 None，此后本管线与接入前完全一致。
    #[cfg(windows)]
    let mut vdd: Option<crate::vdd_channel::VddChannel> = {
        use crate::vdd_backend::{resolve, VddBackendKind};
        let preferred = VddBackendKind::parse(&Config::load().vdd_backend);
        let (chosen, probes) = resolve(preferred);
        match chosen {
            Some(kind) if kind.supports_lock_screen() => {
                // 只有支持锁屏读帧的后端才建通道——MttVDD 走 DXGI 桌面复制，
                // 建了也读不到锁屏帧（它没有命名共享纹理）。
                let probed = crate::vdd_channel::VddChannel::probe();
                if let Some(monitor) = probed {
                    let n = probes
                        .iter()
                        .find(|p| p.kind == kind)
                        .map(|p| p.display_count)
                        .unwrap_or(0);
                    tracing::info!("VDD 后端 {kind:?} 在线（monitor {monitor}，{n} 块虚拟屏）：锁屏/RDP 下直接读驱动共享纹理");
                    let _ = tx.send_blocking(UiMessage::Status(format!(
                        "VDD 后端 {} 在线：锁屏画面将由驱动直接提供（monitor {monitor}）",
                        kind.label()
                    )));
                    // 设计 §六.2：VDD 在线即启动运行期拓扑监听（拓扑漂移自动重应用、
                    // 通道消失有 8s 重试窗口、超时给出可操作提示）。
                    crate::watch_wire::spawn_vdd_topology_watch(tx.clone());
                    Some(crate::vdd_channel::VddChannel::new())
                } else {
                    None
                }
            }
            Some(kind) => {
                // 后端可用但不支持锁屏读帧（MttVDD）——如实告知，不假装能锁屏。
                tracing::info!(
                    "VDD 后端 {kind:?} 可用，但不支持锁屏画面捕获；锁屏期间走普通采集路径"
                );
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "{}：不支持锁屏画面捕获（DXGI 无法复制安全桌面）",
                    kind.label()
                )));
                None
            }
            None => None,
        }
    };
    // R6 P2（v0.11）：复制模式本管线标记（mirror 帧头语义；管线级——
    // 设置变更走 Reconfigure 重建本循环，与 effective_monitor 同生命周期）。
    let mirror_on = settings.screen_mode == ScreenMode::Mirror
        && ctx.protocol_version >= consts::PROTOCOL_VERSION;
    if mirror_on {
        let _ = tx.send_blocking(UiMessage::Status(
            "复制模式已开启：客户端将收到镜像标记并铺满画面".into(),
        ));
    }
    // R4：按档位选择编码器；强制硬编不可用 → 提示一次并回落 JPEG（失败回退矩阵）。
    let mut encoder = match select_encoder(
        settings.video_encoder,
        settings.quality,
        settings.fps,
        settings.bitrate_kbps,
    ) {
        Ok(enc) => enc,
        Err(e) => {
            let _ = tx.send_blocking(UiMessage::Status(format!(
                "所选编码器不可用（{e}），本会话回落 JPEG 兼容编码"
            )));
            Box::new(hermitix_media::encoder::JpegEncoder::new(settings.quality))
        }
    };
    encoder.set_keyframe_interval(keyframe_interval_frames(
        settings.keyframe_secs,
        settings.fps,
    ));
    let mut encoder_started = Instant::now();
    let mut encoder_has_output = false;
    let session_id = ctx.session_id;
    let mut sender = SecureFrameSender::shared(socket, ctx);
    // 协议 §10：轮换切换 —— 本线程持有的发送端消费「待应用轮换」✓。
    if crate::runtime::apply_pending_to(&mut sender, session_id) {
        tracing::info!("§10：视频发送端已切换到新纪元 {}", sender.epoch());
    }
    let interval = Duration::from_millis(1000 / settings.fps.clamp(1, 240) as u64);
    // R1 P1：HDR 桌面实况按显示器索引每秒重探（与 Capturer::new_for 同一
    // 索引语义；探测失败保守按 SDR，不影响推流）。
    #[cfg(windows)]
    let hdr_detect: Box<dyn Fn() -> String + Send> = {
        let monitor = effective_monitor;
        Box::new(move || hdr_line(hermitix_capture::dxgi::monitor_hdr_active(monitor), false))
    };
    #[cfg(not(windows))]
    let hdr_detect: Box<dyn Fn() -> String + Send> = Box::new(|| String::new());
    let mut ticker = HostTicker::new(encoder.name(), hdr_detect);
    let caps = hermitix_media::encoder_capabilities().join(" / ");
    let _ = tx.send_blocking(UiMessage::Status(format!(
        "加密捕获开始: {}x{}，编码器 {}（能力: {}；会话环境: {}）",
        capturer.size().0,
        capturer.size().1,
        encoder.name(),
        caps,
        crate::winsession::session_kind()
    )));
    // 纯色桌面识别（远程会话「无错误失效」形态）：连续纯色 ≥2s 才提示一次，
    // 画面恢复即复位；仅提示不阻断（画面如实推流，主机侧可查日志区域确认）。
    let mut uniform_since: Option<std::time::Instant> = None;
    let mut uniform_alerted = false;
    // GPU 后台重试探测：仅在环境性失败进入本路径时激活；指数退避 2s→30s 封顶，
    // 探测 = 完整初始化一遍 GPU 管线（成功即 Reconfigure 切回，失败管道丢弃，
    // 下次继续——初始化成本 <100ms，对推流循环无感）。
    let mut gpu_probe_due = Instant::now() + Duration::from_secs(2);
    let mut gpu_probe_gap = Duration::from_secs(2);
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        if settings_changed(&video_settings, &settings) {
            let _ = tx.send_blocking(UiMessage::Status(
                "视频设置已变化，正在重建采集/编码管线（客户端保持连接）".into(),
            ));
            return Ok(CaptureFlow::Reconfigure);
        }
        if now_millis().saturating_sub(last_seen.load(Ordering::Relaxed)) > PEER_STALE_MS {
            let _ = tx.send_blocking(UiMessage::Status(
                "客户端超时未活动，本会话结束——等待重连或新客户端…".into(),
            ));
            return Ok(CaptureFlow::Stop);
        }
        if gpu_retry && Instant::now() >= gpu_probe_due {
            #[cfg(windows)]
            let gpu_back = start_gpu_pipe(&settings, &[], 0, retry_gates).is_ok();
            #[cfg(not(windows))]
            let gpu_back = false;
            if gpu_back {
                let _ = tx.send_blocking(UiMessage::Status(
                    "GPU 环境已恢复（会话/驱动回到可用状态），切回 GPU 管线".into(),
                ));
                return Ok(CaptureFlow::Reconfigure);
            }
            gpu_probe_gap = (gpu_probe_gap * 2).min(Duration::from_secs(30));
            gpu_probe_due = Instant::now() + gpu_probe_gap;
        }
        let t0 = Instant::now();
        let (rgba, w, h) = capture_cpu_frame(&mut capturer, &settings, vdd.as_mut())?;
        // 纯色帧识别（远程会话「无错误失效」形态）：连续纯色 ≥2s 才提示一次，
        // 画面恢复即复位；仅提示不阻断（画面如实推流）。
        //
        // v0.29.0：**按采集源给不同排查方向**。此前的文案只描述 GDI 路径的成因
        // （客户端最小化/冻屏、屏幕关闭、RDP 合成器）。但采集源配成 VDD 时，
        // 持续纯色更可能是「驱动侧没持续出帧」——照 GDI 文案去排查会白费。
        //（本环境实测到的锁屏期偶发单帧纯黑正是 VDD 来源，见交接文档 §27.5。）
        //
        // vdd_active 语义 = 「采集源配置为 VDD」。即便某帧实际走了 GDI 兜底，
        // 这条建议依然成立：VDD 不出帧正是落到 GDI 的原因。
        let vdd_active = vdd.is_some();
        if frame_is_uniform(&rgba) {
            let since = *uniform_since.get_or_insert_with(Instant::now);
            if !uniform_alerted && uniform_desktop_alert(since.elapsed().as_millis() as u64) {
                uniform_alerted = true;
                let hint = if vdd_active {
                    "采集源为虚拟显示器（VDD）：持续纯色多为驱动侧没有持续出帧，"
                } else {
                    "采集源为物理显示器（GDI）：多为远程客户端最小化/冻屏、屏幕关闭或 RDP 合成器只输出纯色，"
                };
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "主机桌面已持续 2 秒为纯色画面（当前会话：{}；{}）——画面如实推流，恢复主机桌面显示即正常"
                    ,
                    crate::winsession::session_kind(),
                    hint
                )));
                // 单帧纯色不告警（2s 阈值天然过滤），但留痕：锁屏期间偶发单帧纯黑
                // 在日志里能看到，否则事后无从判断是否发生过。
                tracing::debug!(
                    uniform = true,
                    vdd_active = vdd_active,
                    "纯色帧持续中（VDD 路径下偶发单帧纯黑属已知现象）"
                );
            }
        } else {
            // 从纯色恢复：若刚报过警，记一条 debug 便于事后区分
            // 「抖了一下」与「真的黑过一阵」。
            if uniform_alerted {
                tracing::debug!(vdd_active = vdd_active, "纯色帧已恢复为非纯色");
            }
            uniform_since = None;
            uniform_alerted = false;
        }
        let mut encoded = encoder.encode(&rgba, w, h);
        let stalled = matches!(&encoded, Ok((_, media)) if media.is_empty())
            && !encoder_has_output
            && encoder_started.elapsed() >= Duration::from_secs(2);
        if encoded.is_err() || stalled {
            let reason = match &encoded {
                Err(e) => format!("编码失败：{e}"),
                Ok(_) => "连续 2 秒未产出视频帧".into(),
            };
            let _ = tx.send_blocking(UiMessage::Status(format!(
                "{} 不可用（{reason}），自动切换 JPEG 兼容编码",
                encoder.name()
            )));
            encoder = Box::new(hermitix_media::encoder::JpegEncoder::new(settings.quality));
            encoder_started = Instant::now();
            encoder_has_output = false;
            encoded = encoder.encode(&rgba, w, h);
        }
        let (kind, media) = encoded?;
        let used = t0.elapsed();
        if !media.is_empty() {
            encoder_has_output = true;
            // R6 P2（v0.11）：复制模式给 SDR 帧也挂 FrameMeta（mirror 标记）——
            // 旧端/非 v2 端不受影响（纯 tag_payload 形态不变）。
            let mut payload = tag_payload(kind, &media);
            if mirror_on {
                payload = append_frame_meta(
                    &payload,
                    &FrameMeta {
                        mirror: true,
                        ..FrameMeta::default()
                    },
                );
            }
            let (fid, chunk_n) = match sender.send_frame(&payload, target) {
                Ok(v) => v,
                Err(e) => {
                    let _ = tx.send_blocking(UiMessage::Error(format!(
                        "发送视频分片失败（目标 {target}）：{e}——本会话结束，客户端将自动重连或报错"
                    )));
                    return Err(e);
                }
            };
            ticker.tick(payload.len(), chunk_n, fid, tx);
        }
        if used < interval {
            std::thread::sleep(interval - used);
        }
    }
    Ok(CaptureFlow::Stop)
}
