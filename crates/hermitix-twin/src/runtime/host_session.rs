//! 主机侧**单个会话**的完整生命周期（D-01 修复 · 步骤 S3）。
//!
//! ## 为什么独立成模块
//!
//! 原来这段逻辑直接写在主机的 accept 循环里 ✓ → 推流期间 accept **被阻塞** ✓
//! → 第二个客户端的 HELLO 无人取 ✓（D-01 的核心症状 ✓）。
//! S3 把「会话」整体挪进**独立线程** ✓ → 握手与推流解耦 ✓ → accept 循环
//! 立即回到等待 ✓ → 新客户端随时可接入 ✓（协议 §12 的 4 路观看 / 单控制者 ✓
//! 才有落点 ✓）。
//!
//! ## 已知代价（后续项）
//!
//! 每个会话各自采集与编码画面 ✓ → 多路观看时 CPU/带宽成倍 ✗。
//! 成熟做法是**采集一次、多路分发** ✓（待后续重构 ✓，本轮先保证正确性 ✓）。

use super::*;
use crate::runtime::router::SessionRouter;
use crate::trf; // R-180 ✓ 状态消息走词条 ✓

/// 一个主机会话所需的全部上下文 ✓。
///
/// 为什么用结构体：参数有 13 个 ✓ —— 直传会让调用点不可读 ✓（与管线惯例的
/// 「少参数直传」不冲突 ✓：这里已经超出可读阈值 ✓）。
pub(crate) struct HostSessionParams {
    pub(crate) stop_cap: Arc<AtomicBool>,
    pub(crate) socket: Arc<UdpSocket>,
    pub(crate) router: Arc<SessionRouter>,
    /// S5.2b：主机级产帧池 ✓（按客户端能力分桶 ✓ → 同桶会话共享同一份编码 ✓）。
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

/// 跑完一个会话：输入线程 + 音频线程 + 采集 + 收尾 ✓。
///
/// 整段在**独立线程**里跑 ✓ → 主机的 accept 循环不被推流阻塞 ✓（S3 ✓）。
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

    // R-11：会话期撤销监视——对端互信被撤销（记录已删）→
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
    // v0.7.1 鼠标漂移修复：采集矩形按当前显示模式解析（与捕获
    // 循环同一裁决 resolve_effective_monitor），副屏采集时鼠标
    // 落点与推流画面一致。枚举失败 → None（注入退回主显示器）。
    // v0.14.0（R1）：切屏指令在输入线程里改共享 VideoSettings，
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

    // S5：会话订阅共享产帧总线 ✓ → 收到同一份编码结果 ✓ →
    // **用本会话的密钥**加密并发送 ✓（密文与其它观看者不同 ✓ —— 安全边界 ✓）。
    // S5.2b：加入**主机级产帧池** ✓（按客户端能力分桶 ✓）→ 同桶会话共享同一条总线 ✓
    // → 采集与编码只发生一次 ✓（协议 §12「共享同一编码帧 ✓」✓）。
    let gates = HdrGates::from_ctx(&ctx);
    let frame_bus = producer_pool.join(gates, |bus, stop| {
        // 产帧线程：主机级 ✓（不再随会话起停 ✓ —— 由「桶内还有没有订阅者」决定 ✓）。
        // 停止条件 = 桶空 ✓（主机停 → 会话结束 → 离开桶 ✓ → 产帧随之停 ✓）。
        let session_stop = Arc::new(AtomicBool::new(false));
        let tx_cap = tx_cap.clone();
        let settings = video_settings.clone();
        std::thread::Builder::new()
            .name("host-capture".into())
            .spawn(move || {
                // 产帧线程**监督器** ✓：产帧管线意外退出时 ✓ → 退避后**重启** ✓。
                // 为什么必须重启 ✓：共享产帧是**每桶一条** ✓ → 它一死 ✓，池里
                // `bucket.producer` 仍握着已结束的句柄 ✓ → `is_none()` 恒假 ✓ →
                // **该桶永久无产帧** ✓（会话还在 ✓ → 客户端全黑屏 ✓）。
                // 处置与收包泵同款 ✓（退避上限 2 s ✓ → 防错误风暴 ✓）。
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
            // 协议 §10：轮换切换 —— 发送端消费「待应用轮换」✓（本会话的纪元 ✓）。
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

    // S5.2b：采集已在**主机级产帧池**里跑 ✓ → 本会话只负责订阅 ✓ / 加密发送 ✓ / 收尾 ✓。
    // 会话存活判定归本会话 ✓（共享产帧不再看单会话时钟 ✓）。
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
    // S5：退订共享总线 ✓（会话结束后不再给它发帧 ✓）。
    frame_bus.unsubscribe(frame_sub_id);
    // S5.2b：离开产帧桶 ✓（末个会话离开 → 该桶产帧线程停止 ✓）。
    producer_pool.leave(gates);
    tracing::info!(
        dropped_frames = frame_bus.dropped_frames(),
        "已退订共享产帧总线（S5 ✓）"
    );
    // S2：注销会话路由 ✓（此后该来源的包不再投递给已死会话 ✓）
    // 并清掉该来源残留的待握手包 ✓（如中断的校验往返 ✓）。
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
    // R-14：会话结束 → 注销「已连接客户端」并同步 UI。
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
