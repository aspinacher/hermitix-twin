//! 主机侧**单个会话**的完整生命周期（D-01 修复 · 步骤 S3）。
//!
//! ## 为什么独立成模块
//!
//!
//! ## 已知代价（后续项）
//!

use super::*;
use crate::runtime::router::SessionRouter;
use crate::trf;

pub(crate) struct HostSessionParams {
    pub(crate) stop_cap: Arc<AtomicBool>,
    pub(crate) socket: Arc<UdpSocket>,
    pub(crate) router: Arc<SessionRouter>,
    pub(crate) producer_pool: Arc<crate::runtime::producer_pool::ProducerPool>,

    pub(crate) host_clients: Arc<Mutex<BTreeMap<String, HostClientInfo>>>,
    pub(crate) revoked_peers: Arc<Mutex<HashSet<String>>>,
    pub(crate) tx_cap: async_channel::Sender<UiMessage>,
    pub(crate) video_settings: Arc<Mutex<VideoSettings>>,
    pub(crate) audio_on: Arc<AtomicBool>,
    pub(crate) ctx: SessionContext,
    pub(crate) peer: String,
    pub(crate) peer_addr: std::net::SocketAddr,
    pub(crate) client_fp: String,
    pub(crate) session_rx: std::sync::mpsc::Receiver<Vec<u8>>,
}

pub(crate) fn run_host_session(p: HostSessionParams) -> Result<()> {
    let HostSessionParams {
        stop_cap,
        socket,
        router,
        producer_pool,

        host_clients,
        revoked_peers,
        tx_cap,
        video_settings,
        audio_on,
        ctx,
        peer,
        peer_addr,
        client_fp,
        session_rx,
    } = p;
    // 每会话生命周期：session_stop 只结束本会话线程组；
    // last_seen 由输入线程随当前对端的认证包刷新（含 keepalive）。
    let session_stop = Arc::new(AtomicBool::new(false));
    let last_seen = Arc::new(AtomicU64::new(now_millis()));

    // **立即**结束本会话（不等 8s 存活超时）。设计 §9：撤销后
    // 「立即删除会话密钥」。主机侧撤销入口（设备页列客户端）尚未
    // 接 UI，机制先就位（客户端侧删除主机记录走同一条路径）。
    {
        let rev = revoked_peers.clone();
        let fp = hermitix_session::TrustStore::fingerprint(&ctx.peer_pubkey);
        let sess = session_stop.clone();
        let st = stop_cap.clone();
        let tx_rev = tx_cap.clone();
        std::thread::Builder::new()
            .name("host-revoke-watch".into())
            .spawn(move || {
                while !st.load(Ordering::Relaxed) && !sess.load(Ordering::Relaxed) {
                    let revoked = rev.lock().unwrap_or_else(|e| e.into_inner()).contains(&fp);
                    if revoked {
                        let _ = tx_rev.send_blocking(UiMessage::Status(
                            "对端互信已撤销——正在断开当前会话".into(),
                        ));
                        sess.store(true, Ordering::Relaxed);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            })
            .map_err(|e| HermitixError::Network(e.to_string()))?;
    }

    // 输入注入子线程（同一 socket 同一 ctx；顺带维护对端存活时钟）。
    // 循环同一裁决 resolve_effective_monitor），副屏采集时鼠标
    // 落点与推流画面一致。枚举失败 → None（注入退回主显示器）。
    // 因此要给该线程一份独立 Arc 引用（原 video_settings 仍归外层持有）。
    let video_settings_in = video_settings.clone();
    let inject_rect = {
        let settings = video_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let eff = resolve_effective_monitor(&settings, &tx_cap);
        hermitix_capture::monitor_rect(eff)
    };
    let ctx_in = ctx.clone();
    let stop_in = stop_cap.clone();
    let sess_in = session_stop.clone();
    let seen_in = last_seen.clone();
    let tx_in = tx_cap.clone();
    let sock_in = socket.clone();
    let peer_in = peer.clone();
    let sess_done = session_stop.clone();
    let it = std::thread::Builder::new()
        .name("host-input".into())
        .spawn(move || {
            let result = run_host_input(
                stop_in,
                sess_in,
                seen_in,
                sock_in,
                session_rx,
                ctx_in,
                &peer_in,
                &tx_in,
                inject_rect,
                video_settings_in,
            );
            // 输入通道异常也意味着本会话不可用，主动结束捕获/音频，避免空推 8 秒。
            sess_done.store(true, Ordering::Relaxed);
            if let Err(e) = result {
                let _ = tx_in.send_blocking(UiMessage::Error(trf!(
                    "hs.inject_exit",
                    &[("e", &e.to_string())]
                )));
            }
        })
        .map_err(|e| HermitixError::Network(e.to_string()))?;

    // 音频采集子线程（常驻；开关由 Runtime.audio_on 热门控）。
    let ctx_a = ctx.clone();
    let stop_a = stop_cap.clone();
    let sess_a = session_stop.clone();
    let tx_a = tx_cap.clone();
    let sock_a = socket.clone();
    let peer_a = peer.clone();
    let flag_a = audio_on.clone();
    let at = std::thread::Builder::new()
        .name("host-audio".into())
        .spawn(move || {
            if let Err(e) = run_host_audio(stop_a, sess_a, sock_a, &peer_a, ctx_a, &tx_a, flag_a) {
                let _ = tx_a.send_blocking(UiMessage::AudioStatus(trf!(
                    "status.audio_capture_exit",
                    &[("e", &e.to_string())]
                )));
            }
        })
        .map_err(|e| HermitixError::Network(e.to_string()))?;

    let gates = HdrGates::from_ctx(&ctx);
    let frame_bus = producer_pool.join(gates, |bus, stop| {
        let session_stop = Arc::new(AtomicBool::new(false));
        let tx_cap = tx_cap.clone();
        let settings = video_settings.clone();
        std::thread::Builder::new()
            .name("host-capture".into())
            .spawn(move || {
                let mut attempt: u32 = 0;
                while !stop.load(Ordering::Relaxed) {
                    let outcome = crate::runtime::pipe::run_host_capture(
                        stop.clone(),
                        session_stop.clone(),
                        None,
                        &bus,
                        gates,
                        &tx_cap,
                        settings.clone(),
                    );
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let reason = match outcome {
                        Ok(()) => "产帧管线正常结束".to_string(),
                        Err(e) => e.to_string(),
                    };
                    let backoff = crate::runtime::router::pump_backoff(attempt);
                    let pipe_msg = trf!(
                        "hs.pipe_exit_restart",
                        &[
                            ("r", &reason.to_string()),
                            ("ms", &backoff.as_millis().to_string())
                        ]
                    );
                    tracing::error!("{pipe_msg} —— {} ms 后重启 ✓", backoff.as_millis());
                    attempt = attempt.saturating_add(1);
                    std::thread::sleep(backoff);
                }
            })
            .expect("启动产帧线程失败")
    });
    let (frame_sub_id, frame_rx) = frame_bus.subscribe();

    tracing::info!(
        buckets = producer_pool.bucket_count(),
        subscribers = frame_bus.subscriber_count(),
        "已加入主机级产帧池并订阅帧总线（S5.2b ✓）"
    );
    tracing::info!(
        subscribers = frame_bus.subscriber_count(),
        "已订阅共享产帧总线（S5 产帧/发送解耦 ✓）"
    );
    let sender_ctx = ctx.clone();
    let sess_stop_send = session_stop.clone();
    let stop_send = stop_cap.clone();
    let tx_send = tx_cap.clone();
    let sock_send = socket.clone();
    let peer_send = peer.clone();
    let bus_send = frame_bus.clone();
    let ft = std::thread::Builder::new()
        .name("host-video-send".into())
        .spawn(move || {
            let sender_session_id = sender_ctx.session_id;
            let mut sender = SecureFrameSender::shared(sock_send, sender_ctx);
            if crate::runtime::apply_pending_to(&mut sender, sender_session_id) {
                tracing::info!("§10：视频发送端已切换到新纪元 {}", sender.epoch());
            }
            let mut ticker = HostTicker::new(String::new(), Box::new(String::new))
                .with_producer(bus_send.clone());
            while !stop_send.load(Ordering::Relaxed)
                && !sess_stop_send.load(Ordering::Relaxed)
            {
                let frame = match frame_rx.recv_timeout(Duration::from_millis(DISPATCH_TIMEOUT_MS)) {
                    Ok(f) => f,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                };
                tracing::debug!(len = frame.len(), "发送线程取到帧 ✓");
                match sender.send_frame(&frame, &peer_send) {
                    Ok((fid, chunk_n)) => {
                        ticker.tick(frame.len(), chunk_n, fid, &tx_send);
                    }
                    Err(e) => {
                        let _ = tx_send.send_blocking(UiMessage::Error(format!(
                            "发送视频分片失败（目标 {peer_send}）：{e}——本会话结束，客户端将自动重连或报错"
                        )));
                        sess_stop_send.store(true, Ordering::Relaxed);
                        break;
                    }
                }
            }
        })
        .map_err(|e| HermitixError::Network(e.to_string()))?;

    let r: Result<()> = loop {
        if stop_cap.load(Ordering::Relaxed) || session_stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        if now_millis().saturating_sub(last_seen.load(Ordering::Relaxed)) > PEER_STALE_MS {
            let _ = tx_cap.send_blocking(UiMessage::Status(
                "客户端超时未活动，本会话结束——等待重连或新客户端…".into(),
            ));
            break Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    tracing::info!(
        published_frames = frame_bus.published_frames(),
        global_published = crate::runtime::frame_bus::global_published_frames(),
        pool_published = producer_pool.published_frames_total(),
        subscribers = frame_bus.subscriber_count(),
        "会话结束：共享产帧统计 ✓"
    );
    // 无论正常超时还是捕获/网络错误，都先唤醒本 session 的输入与音频线程；
    // 否则 join 会永久等待，主机无法回到 accept。
    session_stop.store(true, Ordering::Relaxed);
    frame_bus.unsubscribe(frame_sub_id);
    producer_pool.leave(gates);
    tracing::info!(
        dropped_frames = frame_bus.dropped_frames(),
        "已退订共享产帧总线（S5 ✓）"
    );
    router.unregister(peer_addr);
    let stale = router.clear_pending_for(peer_addr);
    tracing::info!(
        sessions = router.session_count(),
        stale_pending = stale,
        dropped_packets = router.dropped_packets(),
        "会话结束，已注销路由 ✓"
    );
    let _ = it.join();
    let _ = at.join();
    let _ = ft.join();

    if stop_cap.load(Ordering::Relaxed) {
        return Ok(());
    }
    if host_clients_unregister(&host_clients, &client_fp) {
        let _ = tx_cap.send_blocking(UiMessage::HostClients(host_clients_snapshot(&host_clients)));
    }
    if let Err(e) = r {
        let _ = tx_cap.send_blocking(UiMessage::Error(format!(
            "会话异常结束（{e}）——等待下一个客户端连接…"
        )));
    } else {
        let _ = tx_cap.send_blocking(UiMessage::Status(
            "客户端断开，会话结束——等待下一个客户端连接…".into(),
        ));
    }
    let _ = tx_cap.send_blocking(UiMessage::Phase(Phase::HostWaiting));
    Ok(())
}
