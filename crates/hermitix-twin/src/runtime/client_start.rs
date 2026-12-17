//! runtime 的 start_client（按规则 22 拆出；仍是 Runtime 的方法）。

use super::*;
use crate::{tr, trf};

impl crate::runtime::Runtime {
    #[allow(clippy::too_many_arguments)]
    pub fn start_client(
        &mut self,
        tx: async_channel::Sender<UiMessage>,
        host_addr: &str,
        host_port: u16,
        host_name: &str,
        pin: &str,
        audio_enabled: bool,
        device_name: &str,
        jitter_ms: u32,
    ) -> Result<()> {
        let device_name = device_name.to_string();
        self.set_audio_jitter_ms(jitter_ms);
        let jitter_frames = self.audio_jitter_frames.load(Ordering::Relaxed) as usize;
        let audio_jitter_frames = self.audio_jitter_frames.clone();
        let stop = self.stop.clone();
        let tx_recv = tx.clone();
        let host = host_addr.to_string();
        let name = host_name.to_string();
        // 配对码规范化与 UI 入口同一把尺（normalize_pin6）：非法码不进握手，
        // 由 UI 提前拦截（这里兜底，防未来别的调用点绕过 UI 校验）。
        // 主机同名 Mutual 记录（want_fast，与线程内同一判据）时空 PIN 放行：
        // fast_path 下 session 层不使用 PIN（权威判定在主机侧按长期公钥查库）。
        // 非互信且非批准模式主机仍强制 6 位；批准模式（approval_mode，移除 PIN/主机批准）下空 PIN
        // 亦放行——进主机批准、无需配对码。
        let want_fast = TrustStore::load().has_mutual_named(&name);
        let pin = if pin.trim().is_empty() && (want_fast || Config::load().approval_mode) {
            String::new()
        } else {
            normalize_pin6(pin).ok_or_else(|| HermitixError::Protocol(tr!("rt.pin_invalid")))?
        };
        // F-DIS-004：客户端侧限速登记表（按目标主机名计数）。
        //
        // **为什么客户端也要有一份**：主机侧计数按「对端 IP」——同一台主机
        // 后面若有别的客户端（换 IP）不受牵连，但**同一客户端**反复试码
        // 仍会持续打扰主机。客户端侧按目标主机名计数，让「再点一次连接」
        // 在冷却期内**根本不发握手**（省一次往返，也避免加速主机侧计数）。
        // 两份计数互不替代：主机侧防爆破（权威），客户端侧防自扰（体验）。
        let pin_guard =
            std::sync::Arc::new(std::sync::Mutex::new(hermitix_core::PinGuardRegistry::<
                String,
            >::new()));
        let input_handle = self.input_handle.clone();
        let display_handle = self.display_handle.clone();
        let command_handle = self.command_handle.clone();
        let input_target_for_client = self.input_target.clone();
        let audio_volume = self.audio_volume.clone();
        let audio_on = self.audio_on.clone();
        audio_on.store(audio_enabled, Ordering::Relaxed);
        // R-8：发现地址缓存句柄（UI 每次 mDNS 轮询后发布）——**在线程外克隆**，
        // 否则闭包会 move 掉 `self`（后续还要用 runtime）。
        let discovered_hosts = self.discovered_hosts.clone();
        let revoked_peers = self.revoked_peers.clone();
        let h = std::thread::Builder::new()
            .name("client-recv".into())
            .spawn(move || {
                // 与 GTK 主线程（帧上传 + 输入发送）竞争时保帧到达节奏。
                raise_thread_priority(ThreadPriority::Media);
                // 初始连接自动重试（≤3 次，退避 1.5s×次数）：网络抖动容错。
                // 确定性错误（配对码不一致/参数非法/指纹变更）不重试——重试不会变好。
                // 已观看（Phase::Watching）会话断线后自动重连（下方会话循环）：
                // 客户端退避重新握手，主机侧 8s 存活判定结束旧会话后回到
                // 握手目标（含端口）：连接状态展示与重连目标共用一份，避免
                // connect_once 内部闭包作用域遮挡。host_port=0 → 协议默认端口。
                let port = session_peer_port(host_port);
                // R-8：目标地址**可随发现结果更新**——主机换 IP/端口后自动找回
                // （设计场景 1/2/7）。原先这里是 `let`（终身不变），重连只会
                // 死磕旧地址。现在每次握手前按主机名查发现缓存，取最新地址。
                // 用 RefCell 共享：闭包内更新、外层读（状态行/重连阶段展示）。
                let hs_target = std::cell::RefCell::new(format!("{}:{}", host, port));
                let connect_once = |tx: &async_channel::Sender<UiMessage>| -> Result<(
                    UdpSocket,
                    SessionContext,
                    HostSessionState,
                    u8,
                )> {
                    // 同机回环目标（同机双实例 / 集成测试 / 本机自连）不能用
                    // bind_preferred 抢主机同端口：抢到后 HELLO 环回给自己，
                    // 首选端口（NAT 对称性收益），回环一律临时端口。
                    let socket = if is_loopback_host(&host) {
                        UdpSocket::bind("0.0.0.0:0").map_err(|e| {
                            HermitixError::Network(trf!("cs.bind_fail", &[("e", &e.to_string())]))
                        })?
                    } else {
                        bind_preferred("0.0.0.0", bind_port())?
                    };
                    tune_udp_buffers(&socket);
                    // 始终申请快速通道（TRUST_REQ）：免 PIN 与否由主机权威判定（按长期公钥查信任库）——
                    // 主机认则走快速通道、不认自动回落 PIN（trust_fast_denied_falls_back 实证安全）。want_fast
                    // 仅余下方 PinMismatch 区分「互信被撤/码错」用，不再把住快速通道请求。
                    let want_fast = TrustStore::load().has_mutual_named(&name);
                    // 配置只读一次：加密策略与客户端 HDR 请求同出一份快照，
                    // 避免同一握手里两次读盘拿到互相矛盾的值。
                    let cfg = Config::load();
                    // B1 阶段2b 客户端等待态①：HOLD 帧（主机批准挂起）到达即落状态行——
                    // 握手在握手线程内阻塞等继续帧，UI 无从知晓挂起开始，故由钩子精确通知。
                    let tx_hook = tx.clone();
                    let initiator =
                        HandshakeInitiator::with_identity(DeviceIdentity::load_or_create()?, &pin)?
                            .with_trust_fast(true)
                            // R1 HDR（v0.7 P2-C）：本机具备 HEVC Main10 同步解码
                            // （P010 输出 + PQ→SDR 呈现链）才上报能力位——主机五条件
                            // 发送门据此开 HDR 链；无解码器不上报，主机维持全 H.264
                            // SDR 链，行为与 v0.6 一致。旧主机忽略该尾字节。
                            // 哪几位。主机据此协商；本端强制档只报那一位，主机若
                            // 强制另一种会明确拒绝，而不是静默换算法。
                            .with_cipher_choice(cfg.cipher_choice)
                            // B1 阶段2b 客户端等待态①：HOLD 到达 → 「等待主机批准」状态行
                            // （窗口秒数来自帧；批准/拒绝/超时随后由握手结局覆盖）。
                            .with_hold_hook(Arc::new(move |secs| {
                                let _ = tx_hook.send_blocking(UiMessage::Status(trf!(
                                    "rt.approval_waiting_hold",
                                    &[("s", &secs.to_string())]
                                )));
                            }))
                            .with_client_caps(if hermitix_media::hevc_decode_available() {
                                HELLO_CAP_FLAG_HEVC
                            } else {
                                0
                            })
                            // R5（HDR 策略）：客户端请求的 HDR 模式随媒体字节下发——
                            // 「想不想要 HDR 流」与「能不能解 HEVC」分位承载。
                            // 主机按双方策略求交：客户端选「强制 SDR」时主机不再发
                            // HDR10（此前该设置完全不参与运行期裁决=死配置）。
                            .with_hdr_request(cfg.client_display.profile.hdr);
                    // R-8：每次握手前解析目标地址——发现缓存里有该主机的最新
                    // 地址就用它（主机换 IP/端口后自动找回）；没有则沿用旧地址
                    // （主机下线时继续退避重试，不得因缺数据而乱连）。
                    let target =
                        { client_target_from_cache(&discovered_hosts, &name, &hs_target.borrow()) };
                    if target != *hs_target.borrow() {
                        tracing::info!(
                            host = %name,
                            old = %hs_target.borrow(),
                            new = %target,
                            "R-8：主机地址已更新，按发现结果重连"
                        );
                        let _ = tx.send_blocking(UiMessage::Status(trf!(
                            "rt.host_addr_updated",
                            &[
                                ("name", &name),
                                ("old", &hs_target.borrow()),
                                ("new", &target)
                            ]
                        )));
                        hs_target.replace(target.clone());
                    }
                    let _ = tx.send_blocking(UiMessage::Phase(Phase::Connecting {
                        target: target.clone(),
                    }));
                    // F-DIS-004：冷却期内**不发起新握手**——直接失败并如实
                    // 告知剩余秒数（主机侧也会独立限速，两边都拦）。
                    if let Some(remaining) = pin_guard
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .lock_remaining(&name, std::time::Instant::now())
                    {
                        return Err(HermitixError::PinLocked {
                            retry_after_secs: remaining.as_secs().max(1) as u32,
                        });
                    }
                    let handshake_result = {
                        // ③b：「待主机批准」→ 退避重试（approval_mode 关时休眠：此错永不出现）。
                        // 设备已进主机待批准清单，主机批准后本次握手即走互信快速通道（③c 始终请求）。
                        // stop/超时（60×2s≈120s）→ 带错放弃。B1 阶段2b：每次重试落「等待主机批准」
                        // 状态行（客户端等待态展示；挂起协议的精确通知见上方 HOLD 钩子）。
                        let mut approval_attempts = 0u32;
                        loop {
                            let result = initiator.handshake_full(&socket, &target, &device_name);
                            let pending = matches!(
                                &result,
                                Err(HermitixError::Protocol(m)) if m.contains("待主机批准")
                            );
                            if !pending || stop.load(Ordering::Relaxed) || approval_attempts >= 60 {
                                break result;
                            }
                            approval_attempts += 1;
                            let _ = tx.send_blocking(UiMessage::Status(trf!(
                                "rt.approval_waiting",
                                &[("n", &approval_attempts.to_string())]
                            )));
                            std::thread::sleep(std::time::Duration::from_secs(2));
                        }
                    };
                    let outcome = match handshake_result {
                        Ok(o) => o,
                        // 申请了快速通道却被主机拒绝、随后 PIN 也不匹配：对端
                        // 撤销互信或配对码已轮换——给「重新配对」的明确指引，
                        // 而非歧义的「配对码不匹配」。
                        Err(HermitixError::PinMismatch) if want_fast => {
                            return Err(HermitixError::TrustRevoked(tr!("rt.trust_revoked_hint")));
                        }
                        // F-DIS-004：码错 → 登记一次失败；达到阈值即进入冷却。
                        // 主机回报「已锁定」时以其剩余秒数为准（权威），本地对齐。
                        Err(HermitixError::PinMismatch) => {
                            let outcome = pin_guard
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .record_failure(&name, std::time::Instant::now());
                            if let hermitix_core::PinAttemptOutcome::Locked { retry_after_secs } =
                                outcome
                            {
                                return Err(HermitixError::PinLocked {
                                    retry_after_secs: retry_after_secs.min(u64::from(u32::MAX))
                                        as u32,
                                });
                            }
                            return Err(HermitixError::PinMismatch);
                        }
                        Err(HermitixError::PinLocked { retry_after_secs }) => {
                            // 主机已锁定本来源 → 本地同步同一窗口，避免立刻再发。
                            pin_guard
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .lock_for(
                                    &name,
                                    std::time::Instant::now(),
                                    std::time::Duration::from_secs(u64::from(retry_after_secs)),
                                );
                            return Err(HermitixError::PinLocked { retry_after_secs });
                        }
                        Err(e) => return Err(e),
                    };
                    let (ctx, host_state) = (outcome.ctx, outcome.host_state);
                    // F-DIS-004：配对成功 → 清零该目标的失败计数（凭据正确）。
                    pin_guard
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .record_success(&name);
                    let host_input_caps = outcome.host_input_caps;
                    // 主机桌面不可见（RDP 占用/锁屏安全桌面/未知）时立即上报，
                    // UI 弹 M4-B 引导卡片——先于任何纯色帧判定（首帧要等数秒）。
                    let _ = tx.send_blocking(UiMessage::HostState(host_state));
                    // 按键映射 P4：主机输入能力位（ACK 尾字节）同步上报，
                    // UI 据此预置组合工具条（Win 系组合置灰 + 入口拒绝）。
                    let _ = tx.send_blocking(UiMessage::HostInputCaps(host_input_caps));

                    // New 首配 → mark_mutual；Trusted+快速通道 → touch_verified；
                    // Trusted+PIN 复核 → mark_mutual（幂等）。
                    let mut store = TrustStore::load();
                    let fp = TrustStore::fingerprint(&ctx.peer_pubkey);
                    // （撤销标记只压制「自动重连/重配」，不压制用户主动发起的新连接。）
                    revoked_peers
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&fp);
                    match store.check(&ctx.peer_pubkey) {
                        TrustCheck::New => {
                            store.mark_mutual(&ctx.peer_pubkey, &name)?;
                            // New 只说明「这把公钥不在库里」，不区分「全新设备」
                            // 与「老设备换了钥匙」。若设备名曾在库内，就把这两种
                            // 可能都告诉用户，让其自行判断——名称可仿冒，
                            // 所以**只提示、不阻断**（安全判定在主机侧按公钥）。
                            //
                            // 提示放在 mark_mutual 之后：账已落，用户看到的是
                            // 「已建立互信 + 但请注意」而不是被拒绝。
                            if let Some(sig) = store.key_changed_signal(&name, &ctx.peer_pubkey) {
                                let _ = tx.send_blocking(UiMessage::Status(sig));
                            }
                            let _ = tx.send_blocking(UiMessage::Status(trf!(
                                "rt.first_connect_mutual",
                                &[("name", &name)]
                            )));
                        }
                        TrustCheck::Trusted if outcome.fast_path => {
                            store.touch_verified(&ctx.peer_pubkey)?;
                            let _ = tx.send_blocking(UiMessage::Status(trf!(
                                "rt.mutual_direct_ok",
                                &[("name", &name)]
                            )));
                        }
                        TrustCheck::Trusted => {
                            store.mark_mutual(&ctx.peer_pubkey, &name)?;
                            let _ = tx.send_blocking(UiMessage::Status(trf!(
                                "rt.trusted_pair_ok",
                                &[("name", &name), ("fp", &fp[..8])]
                            )));
                        }
                    }
                    Ok((socket, ctx, host_state, host_input_caps))
                };

                let mut attempt = 0u32;
                let established = loop {
                    attempt += 1;
                    match connect_once(&tx_recv) {
                        Ok(v) => break Ok(v),
                        Err(e) => {
                            let retryable = matches!(&e, HermitixError::Network(_))
                                && attempt < 3
                                && !stop.load(Ordering::Relaxed);
                            if !retryable {
                                break Err(e);
                            }
                            let _ = tx_recv.send_blocking(UiMessage::Status(trf!(
                                "rt.connect_retry",
                                &[
                                    ("attempt", &attempt.to_string()),
                                    ("e", &e.describe_with_code())
                                ]
                            )));
                            std::thread::sleep(Duration::from_millis(1500 * u64::from(attempt)));
                        }
                    }
                };

                // 单次会话体（循环复用）：握手产物 → 输入/音频/keepalive → 视频分发。
                // `ever_watched` 在 Phase::Watching 后置 true，用于区分
                // 「黑屏中失败」与「已观看后断线」的重连语义。
                let run_session =
                    |established: Result<(UdpSocket, SessionContext, HostSessionState, u8)>,
                     ever_watched: &mut bool|
                     -> Result<()> {
                        let (socket, ctx, host_state, _host_input_caps) = established?;
                        let rotation_packets = std::sync::Arc::new(AtomicU64::new(0));
                        let rotation_jumps = std::sync::Arc::new(AtomicU64::new(0));
                        let peer_pubkey = ctx.peer_pubkey;
                        // 锁屏/未知）时，用户需在引导卡内完成凭证登录后画面才恢复
                        // ——首帧宽限放宽（有界），避免登录完成前会话就被拆掉。
                        let host_guidance = host_state.needs_guidance();
                        let _ = tx_recv.send_blocking(UiMessage::Secured(trf!(
                            "rt.secured_host",
                            &[("host", &host), ("sid", &hex4(ctx.session_id))]
                        )));
                        // 引导卡片本身由 connect_once 发出的 HostState 驱动。
                        if host_state.needs_guidance() {
                            // reason() 是 session crate 契约串（R-4，tests_a 钉死）——原样透传不键化。
                            let _ = tx_recv.send_blocking(UiMessage::Status(trf!(
                                "rt.host_session_state",
                                &[("r", host_state.reason())]
                            )));
                        }

                        // 输入发送器（目标 = host 的会话端口，与视频同一端口，共享同一 socket）。
                        let sock = Arc::new(socket);
                        let sender = SecureInputSender::shared(sock.clone(), ctx.clone());
                        *input_handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(sender);
                        // M4-E：显示模式切换发送器（Client → Host，input_key 域）。
                        // 观看页选择「复制/仅第二屏幕/扩展/仅电脑屏幕」时经此加密发出。
                        *display_handle.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(SecureDisplaySender::shared(
                                sock.clone(),
                                ctx.clone(),
                                DisplayFlow::Mode,
                            ));
                        // R3：主机指令发送器（Client → Host，input_key 域）。
                        *command_handle.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(SecureCommandSender::shared(
                                sock.clone(),
                                ctx.clone(),
                                CommandFlow::Command,
                            ));
                        // 输入/凭证/指令/回执通道的对端地址 = 本次握手的
                        // 真实端口（静态主机可自定义端口，F-DIS-003）——
                        // 不得回退默认端口：那会让自定义端口主机的输入、keepalive
                        // 画面正常但键鼠失效、数秒后断、登录永远等不到回执）。
                        *input_target_for_client
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = format!("{}:{}", host, port);
                        let _ = tx_recv.send_blocking(UiMessage::Status(trf!(
                            "rt.input_ready_target",
                            &[("host", &host), ("port", &port.to_string())]
                        )));

                        // 音频播放线程（常驻；开关由 audio_on 热门控，关闭期间写静音保时钟连续）。
                        let mut audio_handles = Vec::new();
                        let mut keepalive_handles = Vec::new();
                        let session_done = Arc::new(AtomicBool::new(false));
                        let jitter = Arc::new(Mutex::new(AudioJitterBuffer::with_limits(
                            jitter_frames,
                            jitter_frames * 4,
                        )));
                        let audio_on_flag = audio_on.clone();
                        {
                            let stop_a = stop.clone();
                            let jitter_a = jitter.clone();
                            let vol_a = audio_volume.clone();
                            let tx_a = tx_recv.clone();
                            let flag_a = audio_on_flag.clone();
                            let done_a = session_done.clone();
                            let jitter_frames_a = audio_jitter_frames.clone();
                            let at = std::thread::Builder::new()
                                .name("client-audio".into())
                                .spawn(move || {
                                    if let Err(e) = run_client_audio(
                                        stop_a,
                                        done_a,
                                        jitter_a,
                                        vol_a,
                                        &tx_a,
                                        flag_a,
                                        jitter_frames_a,
                                    ) {
                                        let _ = tx_a.send_blocking(UiMessage::AudioStatus(trf!(
                                            "cs.audio_exit",
                                            &[("e", &e.to_string())]
                                        )));
                                    }
                                })
                                .map_err(|e| HermitixError::Network(e.to_string()))?;
                            audio_handles.push(at);
                        }
                        let _ = tx_recv.send_blocking(UiMessage::Phase(Phase::Watching));
                        *ever_watched = true;

                        // keepalive 心跳线程：每 2s 经同一加密输入通道发 Keepalive，
                        // 供主机做对端存活检测（超过 8s 无认证输入包 → 会话结束、回到 accept）。
                        {
                            let stop_k = stop.clone();
                            let done_k = session_done.clone();
                            let ih = input_handle.clone();
                            let target_k = input_target_for_client.clone();
                            let rotation_packets = rotation_packets.clone();
                            let rotation_jumps = rotation_jumps.clone();
                            let ch = command_handle.clone();
                            let tx_k = tx_recv.clone();
                            let key_started_at = Instant::now();
                            let kt = std::thread::Builder::new()
                                .name("client-keepalive".into())
                                .spawn(move || loop {
                                    if stop_k.load(Ordering::Relaxed)
                                        || done_k.load(Ordering::Relaxed)
                                    {
                                        break;
                                    }
                                    std::thread::sleep(Duration::from_millis(2000));
                                    if stop_k.load(Ordering::Relaxed)
                                        || done_k.load(Ordering::Relaxed)
                                    {
                                        break;
                                    }
                                    let target =
                                        target_k.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                    let triggers =
                                        hermitix_transport::secure::rotation::RotationTriggers {
                                            age: key_started_at.elapsed(),
                                            packets: rotation_packets.load(Ordering::Relaxed),
                                            manual: false,
                                            epoch_jump: rotation_jumps.load(Ordering::Relaxed) > 0,
                                        };
                                    if hermitix_transport::secure::rotation::should_rotate(
                                        &triggers,
                                    )
                                    .is_some()
                                        && !crate::runtime::initiated_rotation_present()
                                    {
                                        match crate::runtime::request_rotation(&ch, &target) {
                                            Ok(()) => {
                                                let _ = tx_k.send_blocking(UiMessage::Status(tr!(
                                                    "rt.key_rotation_triggered"
                                                )));
                                            }
                                            Err(e) => {
                                                tracing::warn!("§10：自动触发密钥轮换失败: {e}");
                                            }
                                        }
                                    }
                                    if let Ok(mut guard) = ih.lock() {
                                        if let Some(sender) = guard.as_mut() {
                                            let _ = sender.send(
                                                &hermitix_core::InputEvent::Keepalive,
                                                &target,
                                            );
                                        } else {
                                            break;
                                        }
                                    }
                                })
                                .map_err(|e| HermitixError::Network(e.to_string()))?;
                            keepalive_handles.push(kt);
                        }

                        let rotation_packets_loop = rotation_packets.clone();
                        let rotation_jumps_loop = rotation_jumps.clone();
                        let r = run_client_frames(
                            stop.clone(),
                            sock,
                            ctx,
                            &tx_recv,
                            Some((jitter, audio_on_flag)),
                            // R4：解码器档位随会话启动读取一次（会话内改设置下次连接生效）。
                            Config::load().video_decoder,
                            host_guidance,
                            Some(RevocationWatch::new(revoked_peers.clone(), &peer_pubkey)),
                            rotation_packets_loop,
                            rotation_jumps_loop,
                            input_handle.clone(),
                            display_handle.clone(),
                            Some(command_handle.clone()),
                            Some(format!("{host}:{port}")),
                        );
                        session_done.store(true, Ordering::Relaxed);
                        for at in audio_handles {
                            let _ = at.join();
                        }
                        for kt in keepalive_handles {
                            let _ = kt.join();
                        }
                        r
                    };

                // 会话循环：初次连接成功后进入。已观看（Phase::Watching）的会话
                // 因网络中断结束时自动重新握手续看——退避 1s 起翻倍、8s 封顶，
                // 仅手动断开（stop）或确定性错误（配对码/指纹/协议）能终止。
                // 首帧都未看到时的失败保持一次性语义：直接上报 Failed，不在
                // 黑屏观看页反复重连（初期连接本身已有 ≤3 次重试）。
                let mut first_connect = Some(established);
                let mut ever_watched = false;
                let mut reconnect_attempt = 0u32;
                let outcome = loop {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let connect_result = match first_connect.take() {
                        Some(r) => r,
                        None => {
                            reconnect_attempt += 1;
                            let backoff = reconnect_backoff(reconnect_attempt);
                            let _ = tx_recv.send_blocking(UiMessage::Phase(Phase::Reconnecting {
                                target: hs_target.borrow().clone(),
                                attempt: reconnect_attempt,
                            }));
                            // 分段睡眠：手动断开（stop）后最多 100ms 内退出。
                            let mut slept = Duration::ZERO;
                            while slept < backoff && !stop.load(Ordering::Relaxed) {
                                let step = Duration::from_millis(100).min(backoff - slept);
                                std::thread::sleep(step);
                                slept += step;
                            }
                            connect_once(&tx_recv)
                        }
                    };
                    let result = match connect_result {
                        Ok(v) => {
                            // 重连成功即复位退避序列：下一次断线从 1s 重新起算，
                            // 不继承上次重连的退避进度（否则长期会话后每次断线
                            // 都顶格 8s 起步，恢复体验差）。
                            reconnect_attempt = 0;
                            v
                        }
                        Err(e) => {
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                            if is_permanent_error(&e) || !ever_watched {
                                // 确定性错误 / 首帧前失败：不自动重连。
                                break Err(e);
                            }
                            let _ = tx_recv.send_blocking(UiMessage::Status(trf!(
                                "rt.reconnect_retry",
                                &[
                                    ("e", &e.describe_with_code()),
                                    (
                                        "s",
                                        &reconnect_backoff(reconnect_attempt).as_secs().to_string()
                                    )
                                ]
                            )));
                            continue;
                        }
                    };
                    let close_socket = result.0.try_clone().ok();
                    let close_ctx = result.1.clone();
                    let r = run_session(Ok(result), &mut ever_watched);
                    if stop.load(Ordering::Relaxed) {
                        let address = input_target_for_client
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        if let Some(sock) = close_socket.as_ref() {
                            // 该理由串对端仅嵌入 status.client_left 模板展示（无机器解析，
                            // 非协议契约串）：与 io.disp_switched 等同族跨端展示串，键化
                            // （zh 逐字节不变，en 英文）。
                            notify_host_session_close(
                                sock,
                                &close_ctx,
                                &address,
                                &tr!("rt.session_close_reason"),
                            );
                        }
                    }
                    // 会话线程已结束：立即释放输入句柄（keepalive 线程据此退出），
                    // 每轮重连都会重建输入发送器/音频线程/抖动缓冲。
                    *input_handle.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    // M4-E：显示模式句柄同步释放；重连后重建（主机回报新拓扑）。
                    *display_handle.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    // R3：主机指令句柄同步释放；重连后重建。
                    *command_handle.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    if let Err(ref e) = r {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        if is_permanent_error(e) {
                            break r;
                        }
                    }
                    if !ever_watched {
                        // 一次都没看到画面：保持原语义，直接失败。
                        break r;
                    }
                    // 已观看会话断线：回到循环顶部自动重连。
                };
                if let Err(e) = outcome {
                    let (kind, msg) = classify_failure(&e);
                    let _ = tx_recv.send_blocking(UiMessage::Failed(kind, msg));
                }
            })
            .map_err(|e| HermitixError::Network(e.to_string()))?;

        self.handles.push(h);
        Ok(())
    }
}
