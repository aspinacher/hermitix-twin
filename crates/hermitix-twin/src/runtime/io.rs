//! runtime 的 io 段（按规则 22 拆出）。

use super::*;
use crate::{tr, trf}; // R-180 ✓ 状态消息走词条 ✓

/// Host 输入分发循环：同一 socket 收包 → 输入事件解密 → 注入系统。
/// 线程管线参数直传：拆参数结构体会拉长全部调用点且无行为收益，按管线惯例放行。
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_host_input(
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    last_seen: Arc<AtomicU64>,
    socket: Arc<UdpSocket>,
    // S2：本会话的收包队列 ✓（由收包泵按源地址投递 ✓ —— 本线程**不再读 socket** ✓）。
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    ctx: SessionContext,
    peer: &str,
    tx: &async_channel::Sender<UiMessage>,
    // v0.7.1 鼠标漂移修复：采集显示器矩形（虚拟桌面坐标）。None = 未解析
    // （枚举失败等）→ 注入退回主显示器路径（单主屏等价）。
    monitor_rect: Option<(i32, i32, u32, u32)>,
    // v0.14.0（R1）：客户端请求切换采集屏时改这里（会话内重配）。
    video_settings: Arc<Mutex<VideoSettings>>,
) -> Result<()> {
    // v0.7.1 鼠标卡顿修复：输入线程最高优先——主机采集/编码吃满 CPU 时，
    // 调度抖动不再表现为鼠标迟滞（本线程绝大多数时间阻塞在收包上）。
    raise_thread_priority(ThreadPriority::Input);

    let mut receiver = SecureInputReceiver::detached(ctx.clone());
    // M4-E：显示模式切换通道（Client → Host 请求 / Host → Client 回执）。
    let mut disp_rx = SecureDisplayReceiver::detached(ctx.clone(), DisplayFlow::Mode);
    let mut disp_result_tx =
        SecureDisplaySender::shared(socket.clone(), ctx.clone(), DisplayFlow::Result);
    // R3 一键重启通道（Client → Host 指令 / Host → Client 回执），
    // 回执发送器入 Arc<Mutex>（与凭证回执同范式：先回执后执行期间循环仍要收发）。
    let mut cmd_rx = SecureCommandReceiver::detached(ctx.clone(), CommandFlow::Command);
    let cmd_result_tx = Arc::new(std::sync::Mutex::new(SecureCommandSender::shared(
        socket.clone(),
        ctx.clone(),
        CommandFlow::Result,
    )));
    let mut injector = Injector::new()?;
    // R-13（协议 §12）：主机侧权限闸门——按对端指纹查信任库权限位，
    // 无 INPUT 位则**不注入系统**并回 Nack（只读设备仍可看画面、仍需保活）。
    let permission_gate = PermissionGate::new(&ctx.peer_pubkey);
    // 虚拟鼠标 HID 后端（v0.40.0）：FPS 串流场景 raw input 游戏只认 HID 相对
    // 增量，SendInput 注入会被忽略/出现加速度畸变。设备在则优先走它，
    // 不在则回退 SendInput 并**明确告知**——绝不静默降级（vmouse client
    // 的第 5 条设计约束：不能让用户以为 FPS 鼠标正常）。
    // 「虚拟鼠标已失效」只提醒一次的节流阀（否则 driver 被拔后每个事件刷一条）。
    let vmouse_warned = std::sync::atomic::AtomicBool::new(false);
    let vmouse = match crate::vmouse_bridge::VmouseBridge::open() {
        Ok(b) => {
            let _ = tx.send_blocking(UiMessage::Status(format!(
                "鼠标注入：{}（已启用）",
                crate::vmouse_bridge::MouseBackend::VirtualHid.label()
            )));
            Some(b)
        }
        Err(reason) => {
            // 只告知一次，且说清怎么恢复——不每次鼠标事件都刷。
            let _ = tx.send_blocking(UiMessage::Status(trf!(
                "io.mouse_inject",
                &[
                    ("t", &crate::vmouse_bridge::MouseBackend::SendInput.label()),
                    ("r", &reason.to_string())
                ]
            )));
            tracing::warn!(%reason, "虚拟鼠标不可用，回退 SendInput");
            None
        }
    };
    if vmouse.is_none() {
        tracing::info!("输入注入后端：SendInput（虚拟鼠标未启用）");
    }
    // v0.7.1：归一化坐标按采集显示器矩形注入（多显示器/副屏采集落点修正）。
    injector.set_capture_rect(monitor_rect);
    if let Some((x, y, w, h)) = monitor_rect {
        let _ = tx.send_blocking(UiMessage::Status(format!(
            "输入映射基准：采集显示器矩形 ({x}, {y}) {w}×{h}"
        )));
    }
    // S2：读超时由队列等待承担 ✓（socket 的读权归收包泵 ✓ —— 本线程不再读 socket ✓）。
    let _ = tx.send_blocking(UiMessage::Status(tr!("status.input_ready")));
    // M4-E：会话建立即回报当前显示模式与显示器清单（客户端下拉初始值）。
    let init_report = crate::display::current_display_report();
    let _ = tx.send_blocking(UiMessage::DisplayReport(init_report.clone()));
    if let Err(e) = disp_result_tx.send_report(&init_report, peer) {
        let _ = tx.send_blocking(UiMessage::Error(trf!(
            "io.snap_report_fail",
            &[("e", &e.to_string())]
        )));
    }
    // S2：包由收包泵按源地址投递 ✓（队列里只有本会话的包 ✓）。
    // R-13：拒收计数与 Nack 节流时钟（首个拒收立即回执，之后每秒最多一条）。
    // 协议 §10：主机侧轮换触发统计 ✓（密钥年龄 ✓ / 加密包数 ✓ / epoch 跳变 ✓）。
    let key_started_at = std::time::Instant::now();
    let mut encrypted_packets: u64 = 0;
    let mut denied_input_events: u64 = 0;
    let mut last_denied_nack = std::time::Instant::now() - Duration::from_secs(1);
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        // 取本会话的下一个包 ✓（超时=继续轮询 ✓；通道断开=会话结束 ✓）。
        let payload = match rx.recv_timeout(Duration::from_millis(DISPATCH_TIMEOUT_MS)) {
            Ok(p) => p,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let n = payload.len();
        let buf = payload.as_slice();
        // 协议 §10：主机侧**轮换触发判定** ✓（四个条件任一 ✓）。
        // 口径 ✓：加密包数取本会话**收到**的加密包数 ✓（客户端侧取发出数 ✓ ——
        // 同一把密钥下加密过的包数 ✓，方向不同但同源 ✓）；密钥年龄自本会话建立起算 ✓；
        // epoch 跳变取接收端计数 ✓（对端跳着换 ✓ → 触发核对 ✓）。
        encrypted_packets = encrypted_packets.wrapping_add(1);
        let triggers = hermitix_transport::secure::rotation::RotationTriggers {
            age: key_started_at.elapsed(),
            packets: encrypted_packets,
            manual: false,
            epoch_jump: receiver.epoch_jump_count() > 0,
        };
        if hermitix_transport::secure::rotation::should_rotate(&triggers).is_some()
            && !crate::runtime::initiated_rotation_present()
        {
            match crate::runtime::request_rotation_from_host(&cmd_result_tx, peer) {
                Ok(()) => {
                    let _ = tx.send_blocking(UiMessage::Status(
                        "已按协议触发会话密钥轮换，等待对端确认…".into(),
                    ));
                }
                Err(e) => {
                    tracing::warn!("§10：主机自动触发密钥轮换失败: {e}");
                }
            }
        }
        // M4-E：显示模式切换请求（优先于输入包判定；错误方向/认证失败在 feed 内拒绝）。
        if let Some(pkt) = disp_rx.feed_packet(&buf[..n]) {
            last_seen.store(now_millis(), Ordering::Relaxed);
            if let DisplayPacket::Mode(mode) = pkt {
                // R-16（§12 ADMIN 位）：显示拓扑切换会改主机桌面布局 → 属「改配置」类
                // 动作，无 ADMIN 位 → 拒绝执行并回执说明原因（不静默、不执行）。
                if !permission_gate.allows_admin() {
                    let detail = format!(
                        "该设备未获授管理权限（当前权限：{}），显示模式切换已被拒绝",
                        permission_gate.current().describe_zh()
                    );
                    let report = DisplayReport {
                        mode,
                        applied: false,
                        detail: detail.clone(),
                        displays: Vec::new(),
                    };
                    let _ = tx.send_blocking(UiMessage::Status(detail));
                    let _ = tx.send_blocking(UiMessage::DisplayReport(report.clone()));
                    if let Err(e) = disp_result_tx.send_report(&report, peer) {
                        let _ = tx
                            .send_blocking(UiMessage::Error(format!("显示模式回执发送失败: {e}")));
                    }
                    continue;
                }
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "收到显示模式切换请求：{} —— 执行中…",
                    mode.label()
                )));
                let report = crate::display::apply_display_mode(mode);
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "显示模式切换{}：{}",
                    if report.applied {
                        "成功"
                    } else {
                        "未应用"
                    },
                    report.detail
                )));
                // 主机侧留痕 + 回执客户端。
                let _ = tx.send_blocking(UiMessage::DisplayReport(report.clone()));
                if let Err(e) = disp_result_tx.send_report(&report, peer) {
                    let _ =
                        tx.send_blocking(UiMessage::Error(format!("显示模式回执发送失败: {e}")));
                }
            }
            continue; // 显示模式包不算输入事件
        }
        // R3 一键重启指令（优先于输入包判定；错误方向/认证失败在 feed 内拒绝）。
        if let Some(pkt) = cmd_rx.feed_packet(&buf[..n]) {
            last_seen.store(now_millis(), Ordering::Relaxed);
            // R-16（§12 ADMIN 位）：主机指令属「改配置/管理」类动作（重启、切采集屏），
            // 无 ADMIN 位 → 拒绝执行并回执说明原因（绝不执行后再解释）。
            if !permission_gate.allows_admin() {
                let detail = format!(
                    "该设备未获授管理权限（当前权限：{}），主机指令已被拒绝",
                    permission_gate.current().describe_zh()
                );
                let report = HostCommandReport::with_code(
                    HostCommandOutcome::Unsupported,
                    detail.clone(),
                    hermitix_core::error_codes::PERMISSION_DENIED,
                );
                {
                    let mut sender = cmd_result_tx
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if let Err(e) = sender.send_report(&report, peer) {
                        tracing::warn!("R-16：权限拒绝回执发送失败: {e}");
                    }
                }
                let _ = tx.send_blocking(UiMessage::Status(detail));
                continue;
            }
            // R-17：按指令种类分别处理——此前这里匹配的是「任意指令」，于是
            // 「切换采集显示器」也走进重启路径：先回执「被控端正在重启」（假消息，
            // 用户以为对方在重启自己），随后又回一条「不支持」。
            match pkt.command() {
                // 客户端**主动结束**会话 ✓ → 立即释放本会话 ✓（不等 8 s 存活超时 ✓）。
                // 返回后输入线程退出 ✓ → sess_done ✓ → 会话整体收尾 ✓（路由注销 ✓ /
                // 设备页「已连接」撤掉 ✓ / 线程与队列回收 ✓）。
                Some(HostCommand::SessionClose { reason }) => {
                    tracing::info!(peer = %peer, "客户端主动结束会话：{reason}");
                    let _ = tx.send_blocking(UiMessage::Status(trf!(
                        "status.client_left",
                        &[("r", reason)]
                    )));
                    return Ok(());
                }
                // 协议 §10：客户端回的**轮换确认** ✓（主机发起 ✓ → 角色对称 ✓）。
                // 主机收到确认 ✓ → 派生新密钥 ✓ → 登记待应用 ✓（各端自行切换 ✓）。
                Some(HostCommand::RekeyAck { ack }) => {
                    let step =
                        hermitix_transport::secure::rotation::handle_rekey_ack(ctx.epoch, ack);
                    match step {
                        hermitix_transport::secure::rotation::RotationStep::Switch {
                            epoch,
                            switch_at_seq,
                        } => {
                            let initiated = match crate::runtime::take_initiated_rotation() {
                                Some(i) => i,
                                None => {
                                    tracing::warn!("§10：收到轮换确认但主机没有对应的已发起记录");
                                    continue;
                                }
                            };
                            if !crate::runtime::initiated_matches(&initiated, epoch, switch_at_seq)
                            {
                                tracing::warn!("§10：轮换确认与主机已发起记录不一致（拒绝切换）");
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
                            crate::runtime::set_pending_rotation(crate::runtime::PendingRotation {
                                session_id: ctx.session_id,
                                new_epoch: epoch,
                                new_input_key: keys.input,
                                new_av_key: keys.av,
                                grace: hermitix_crypto::KEY_ROTATION_GRACE,
                                switch_at_seq,
                            });
                            tracing::info!(
                                "§10：主机已切换会话密钥（纪元 {} → {}，切换点 seq {}）",
                                ctx.epoch,
                                epoch,
                                switch_at_seq,
                            );
                        }
                        hermitix_transport::secure::rotation::RotationStep::Reject { reason } => {
                            tracing::warn!("§10：轮换确认被拒（{reason}）");
                        }
                        hermitix_transport::secure::rotation::RotationStep::Respond { .. } => {
                            tracing::warn!("§10：主机侧不应收到轮换请求（协议方向错配）");
                        }
                    }
                }
                Some(HostCommand::Reboot) => {
                    tracing::info!(peer = %peer, "R3：收到一键重启指令");
                    let _ = tx.send_blocking(UiMessage::Status(
                        "收到主机重启指令——先回执后执行（会话将断开，客户端自动重连）".into(),
                    ));
                    // 回执先行：重启一旦执行进程即退出，再无发送机会。
                    let accepted = HostCommandReport::new(
                        HostCommandOutcome::Accepted,
                        "被控端正在重启（几秒后断开，将自动重连）",
                    );
                    {
                        let mut sender = cmd_result_tx
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if let Err(e) = sender.send_report(&accepted, peer) {
                            tracing::warn!("R3：重启回执发送失败: {e}");
                        }
                    }
                    // 执行（阻塞在系统调用内；成功即不返回）。
                    let report = crate::hostcmd::execute(HostCommand::Reboot);
                    // 走到这里 = 重启失败，把失败原因回给客户端。
                    let _ = tx.send_blocking(UiMessage::HostCommandReport(report.clone()));
                    let mut sender = cmd_result_tx
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let _ = sender.send_report(&report, peer);
                }
                // v0.14.0（R1 客户端多屏选择）：切换采集显示器。这是**会话内重配**，
                // 走既有的 settings_changed → CaptureFlow::Reconfigure 路径，
                // 不拆除输入/音频/网络会话。
                // 协议 §10：REKEY 请求 → 校验 → 生成新 ephemeral → 派生新密钥 → 回确认。
                Some(HostCommand::Rekey { payload_hex }) => {
                    let step = match hermitix_transport::secure::rekey::RekeyPayload::from_hex(
                        payload_hex.as_str(),
                    ) {
                        Some(payload) => {
                            hermitix_transport::secure::rotation::handle_rekey_request(
                                ctx.epoch, &payload,
                            )
                        }
                        None => hermitix_transport::secure::rotation::RotationStep::Reject {
                            reason: tr!("io.rekey_bad_payload"),
                        },
                    };
                    match step {
                        hermitix_transport::secure::rotation::RotationStep::Respond {
                            epoch,
                            switch_at_seq,
                        } => {
                            // 响应方也生成一对新 ephemeral ✓（双方各自持有新私钥 ✓）。
                            let own = match hermitix_crypto::IdentityKeypair::generate() {
                                Ok(kp) => kp,
                                Err(e) => {
                                    tracing::warn!("§10：生成轮换临时身份失败: {e}");
                                    continue;
                                }
                            };
                            let peer_new_pub =
                                match hermitix_transport::secure::rekey::RekeyPayload::from_hex(
                                    payload_hex.as_str(),
                                ) {
                                    Some(payload) => payload.new_pub,
                                    None => {
                                        tracing::warn!("§10：轮换请求载荷解析失败");
                                        continue;
                                    }
                                };
                            let keys =
                                match hermitix_transport::secure::rotation::derive_rotation_keys(
                                    ctx.session_id,
                                    &own,
                                    peer_new_pub,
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
                            {
                                let mut sender = cmd_result_tx
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                if let Err(e) = sender.send_rekey_ack(&ack, peer) {
                                    tracing::warn!("§10：轮换确认发送失败: {e}");
                                }
                            }
                            // 登记待应用轮换 ✓（视频/音频端在各自线程切换 ✓）。
                            crate::runtime::set_pending_rotation(crate::runtime::PendingRotation {
                                session_id: ctx.session_id,
                                new_epoch: epoch,
                                new_input_key: keys.input,
                                new_av_key: keys.av,
                                grace: hermitix_crypto::KEY_ROTATION_GRACE,
                                switch_at_seq,
                            });
                            // 本线程持有的收发端立即切换 ✓（输入/指令/显示/回执 ✓）；
                            // 视频与音频端在各自线程，由「待应用轮换」承接 ✓。
                            let pending = match crate::runtime::pending_rotation(ctx.session_id) {
                                Some(p) => p,
                                None => {
                                    tracing::warn!("§10：轮换登记后读不到待应用项");
                                    continue;
                                }
                            };
                            let grace = pending.grace;
                            tracing::info!(
                                "§10：会话密钥切换（纪元 {} → {}，切换点 seq {}）",
                                ctx.epoch,
                                pending.new_epoch,
                                pending.switch_at_seq,
                            );
                            receiver.switch_to(pending.new_epoch, pending.new_input_key, grace);
                            cmd_rx.switch_to(pending.new_epoch, pending.new_input_key, grace);
                            {
                                let mut sender = cmd_result_tx
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                sender.switch_to(pending.new_epoch, pending.new_av_key, grace);
                            }
                            disp_rx.switch_to(pending.new_epoch, pending.new_input_key, grace);
                            disp_result_tx.switch_to(pending.new_epoch, pending.new_av_key, grace);
                            let _ = tx.send_blocking(UiMessage::Status(
                                "已确认密钥轮换请求，会话密钥已切换".into(),
                            ));
                        }
                        hermitix_transport::secure::rotation::RotationStep::Reject { reason } => {
                            tracing::warn!("§10：拒绝轮换请求（{reason}）");
                            let _ = tx.send_blocking(UiMessage::Status(trf!(
                                "io.rekey_rejected",
                                &[("r", &reason.to_string())]
                            )));
                        }
                        hermitix_transport::secure::rotation::RotationStep::Switch { .. } => {
                            tracing::warn!("§10：主机侧不应收到轮换确认（协议方向错配）");
                        }
                    }
                }
                Some(&HostCommand::SetCaptureMonitor { index }) => {
                    // enumerate_monitors 返回 Result：枚举失败时本机屏数未知，
                    // 保守拒绝（不猜屏数），并如实告知。
                    // R-17：切屏也要**回执客户端**——此前只发 UI 状态，客户端收不到
                    // 「切没切成」的结论，只能盯着画面变化去猜。
                    let report = match hermitix_capture::enumerate_monitors() {
                        Ok(monitors) if (index as usize) < monitors.len() => {
                            // v0.14.0（R1）：改共享 VideoSettings，采集循环经
                            // settings_changed 走 CaptureFlow::Reconfigure——
                            // 会话内重配，不拆除输入/音频/网络。
                            {
                                let mut settings = video_settings
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .clone();
                                settings.monitor_index = index;
                                *video_settings
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = settings;
                            }
                            tracing::info!("R1：客户端请求采集显示器 → {index}");
                            let _ = tx.send_blocking(UiMessage::Status(format!(
                                "已按客户端请求切换采集显示器：{index}"
                            )));
                            HostCommandReport::new(
                                HostCommandOutcome::Accepted,
                                trf!("io.disp_switched", &[("i", &index.to_string())]),
                            )
                        }
                        Ok(monitors) => {
                            let msg = format!(
                                "客户端请求的显示器 {index} 不存在（本机共 {} 块），已忽略",
                                monitors.len()
                            );
                            tracing::warn!("R1：{msg}");
                            let _ = tx.send_blocking(UiMessage::Status(msg.clone()));
                            HostCommandReport::with_code(
                                HostCommandOutcome::Unsupported,
                                msg,
                                hermitix_core::error_codes::generic(
                                    hermitix_core::error_codes::DOMAIN_SYS,
                                ),
                            )
                        }
                        Err(e) => {
                            let msg = trf!("io.enum_fail_ignored", &[("e", &e.to_string())]);
                            tracing::warn!("R1：{msg}");
                            let _ = tx.send_blocking(UiMessage::Status(msg.clone()));
                            HostCommandReport::with_code(
                                HostCommandOutcome::Unsupported,
                                msg,
                                hermitix_core::error_codes::generic(
                                    hermitix_core::error_codes::DOMAIN_SYS,
                                ),
                            )
                        }
                    };
                    {
                        let mut sender = cmd_result_tx
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if let Err(e) = sender.send_report(&report, peer) {
                            tracing::warn!("R17：采集屏切换回执发送失败: {e}");
                        }
                    }
                    let _ = tx.send_blocking(UiMessage::HostCommandReport(report));
                }
                None => {}
            }
            continue; // 指令包不算输入事件
        }
        if let Some(event) = receiver.feed_packet(&buf[..n]) {
            last_seen.store(now_millis(), Ordering::Relaxed);
            // R-13（协议 §12 授权位）：无 INPUT 权限 → 拒收输入（不注入系统），
            // 并回 Nack 告知客户端（权威反馈走 Nack 通道，设计 §4.7）。
            // 保活（Keepalive）不受此约束——只读设备仍需保活，否则会被误判超时踢掉。
            if requires_input_permission(&event) && !permission_gate.allows_input() {
                // 缓存可能已过期（用户刚授权）→ 强制重读一次再定夺：
                // 「授权变更立即生效（不必重连）」不能被 250ms 的缓存窗口拖住。
                if permission_gate.refresh().allows_input() {
                    // 授权已生效 → 放行，继续下面的注入路径。
                } else {
                    denied_input_events += 1;
                    // 节流：首条立即回，之后每秒最多一条（客户端立刻知情，又不至于刷屏）。
                    if last_denied_nack.elapsed() >= Duration::from_secs(1) {
                        last_denied_nack = std::time::Instant::now();
                        let reason = format!(
                            "该设备未获授输入权限（当前权限：{}），已拒收输入事件",
                            permission_gate.current().describe_zh()
                        );
                        if let Some(seq) = receiver.last_packet_seq() {
                            let mut sender = SecureNackSender::shared(socket.clone(), ctx.clone());
                            if let Err(ne) = sender.send_nack_with_code(
                                seq,
                                hermitix_core::error_codes::PERMISSION_DENIED,
                                &reason,
                                peer,
                            ) {
                                let _ = tx.send_blocking(UiMessage::Error(format!(
                                    "输入回执发送失败: {ne}"
                                )));
                            }
                        }
                        tracing::warn!(
                            "R-13：设备 {} 无 INPUT 权限，已拒收 {denied_input_events} 个输入事件",
                            permission_gate.fingerprint()
                        );
                    }
                    continue;
                }
            }
            // 协议 §12 默认单控制者：控制权在别的活跃设备手里则拒收并回 Nack；
            // 当前控制器空闲满 60s 则自动让出控制权（此时放行）。
            if requires_input_permission(&event) {
                let decision = {
                    let mut state = control_arbitration::shared()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    decide_control(
                        &mut state,
                        permission_gate.fingerprint(),
                        std::time::Instant::now(),
                    )
                };
                if let ControlDecision::Deny { controller } = decision {
                    // 协议 §12：主人 5 s 内确认才切换 → 发起接管请求并通知 UI。
                    let request = {
                        let mut state = control_arbitration::shared()
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        control_arbitration::request_takeover(
                            &mut state,
                            permission_gate.fingerprint(),
                            std::time::Instant::now(),
                        )
                    };
                    if let Some(request) = request {
                        let _ = tx.send_blocking(UiMessage::TakeoverRequest {
                            fingerprint: request.fingerprint.clone(),
                        });
                    }
                    denied_input_events += 1;
                    if last_denied_nack.elapsed() >= Duration::from_secs(1) {
                        last_denied_nack = std::time::Instant::now();
                        let reason = format!(
                            "主机正由另一台设备控制（协议 §12 默认单控制者；控制权指纹 {controller}）；已请求主人确认接管，5 秒内未确认则拒绝"
                        );
                        if let Some(seq) = receiver.last_packet_seq() {
                            let mut sender = SecureNackSender::shared(socket.clone(), ctx.clone());
                            if let Err(ne) = sender.send_nack_with_code(
                                seq,
                                hermitix_core::error_codes::generic(
                                    hermitix_core::error_codes::DOMAIN_SEC,
                                ),
                                &reason,
                                peer,
                            ) {
                                let _ = tx.send_blocking(UiMessage::Error(format!(
                                    "输入回执发送失败: {ne}"
                                )));
                            }
                        }
                        tracing::warn!("§12：控制权在 {controller} 手里，已拒收输入事件");
                    }
                    continue;
                }
            }
            // v0.40.0 鼠标分流：启用虚拟鼠标时鼠标事件走 HID 相对增量，
            // 键盘/触摸仍走 injector。理由：raw input 游戏不收 SendInput，
            // 而键盘/触摸没有等价 HID 路径。vmouse 失效时回落 injector。
            let mut took_vmouse = false;
            if let Some(vm) = vmouse.as_ref() {
                if !vm.is_available() {
                    // 只提醒一次：这是状态变化，不是每个事件都刷。
                    if !vmouse_warned.swap(true, Ordering::Relaxed) {
                        let _ = tx.send_blocking(UiMessage::Status(
                            "虚拟鼠标已失效，鼠标回退 SendInput（raw input 游戏可能不收）".into(),
                        ));
                    }
                } else {
                    vmouse_warned.store(false, Ordering::Relaxed);
                    match &event {
                        hermitix_core::InputEvent::MouseMove { nx, ny } => {
                            // 采集矩形已知才敢换算增量；未知则交给 injector 处理。
                            if let Some((_, _, w, h)) = monitor_rect {
                                vm.move_abs(*nx, *ny, w, h);
                                took_vmouse = true;
                            }
                        }
                        hermitix_core::InputEvent::MouseButton { button, down } => {
                            // 侧键（3/4）也走 HID——raw input 游戏才收得到
                            // SIDE/EXTRA（v0.43.2 修复：此前 _ => 0 静默丢弃）。
                            let mask = crate::vmouse_bridge::button_mask_for(*button);
                            if mask != 0 {
                                vm.button(mask, *down);
                                took_vmouse = true;
                            }
                        }
                        hermitix_core::InputEvent::Scroll { dx, dy } => {
                            // 滚轮也走 HID（raw input 游戏可能只认 HID 滚轮）；
                            // 语义换算在 bridge.scroll 内（(dx,dy) → (垂直,水平)）。
                            vm.scroll(*dx, *dy);
                            took_vmouse = true;
                        }
                        _ => {}
                    }
                }
            }
            if !took_vmouse {
                if let Err(e) = injector.apply(&event) {
                    // v0.6 按键映射（修 A6）：注入失败（未知键名/不支持组合）经
                    // Nack 回执告知客户端——用户配错映射不再静默「按键没反应」。
                    // seq 取本包线序号（feed_packet 成功后窗口的 highest 即指向它）。
                    let _ = tx.send_blocking(UiMessage::Error(trf!(
                        "io.inject_fail",
                        &[("e", &e.to_string())]
                    )));
                    if let Some(seq) = receiver.last_packet_seq() {
                        let mut sender = SecureNackSender::shared(socket.clone(), ctx.clone());
                        if let Err(ne) = sender.send_nack_with_code(
                            seq,
                            hermitix_core::error_codes::generic(
                                hermitix_core::error_codes::DOMAIN_SYS,
                            ),
                            &e.to_string(),
                            peer,
                        ) {
                            let _ = tx.send_blocking(UiMessage::Error(trf!(
                                "io.input_ack_fail",
                                &[("e", &ne.to_string())]
                            )));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn hex4(b: [u8; 4]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Host 音频采集线程：WASAPI loopback（系统混音）→ 定长 10ms PCM → 加密分片发送。
/// read_frame 返回 None = 当前无音频活动（静默期不上传，省带宽；Client 侧补静音）。
pub(crate) fn run_host_audio(
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    socket: Arc<UdpSocket>,
    target: &str,
    ctx: SessionContext,
    tx: &async_channel::Sender<UiMessage>,
    audio_on: Arc<AtomicBool>,
) -> Result<()> {
    // R-15（§12 AUDIO 位）：未获授音频权限的客户端，主机**连采集都不开**
    // ——不外发系统混音，也省下采集开销；授权到位后立即生效（不必重连）。
    let gate = PermissionGate::new(&ctx.peer_pubkey);
    let mut denied_notified = false;
    loop {
        if stop.load(Ordering::Relaxed) || session_stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if gate.allows_audio() {
            break;
        }
        if !denied_notified {
            denied_notified = true;
            let _ = tx.send_blocking(UiMessage::Status(format!(
                "客户端未获授音频权限（当前权限：{}），主机不采集也不发送音频",
                gate.current().describe_zh()
            )));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    if denied_notified {
        let _ = tx.send_blocking(UiMessage::Status(
            "客户端已获授音频权限——开始采集并发送音频".into(),
        ));
    }
    let mut capturer = AudioCapturer::new()?;
    let fmt = capturer.device_format();
    let _ = tx.send_blocking(UiMessage::AudioStatus(format!(
        "音频采集中（loopback {}Hz {}ch，48k 立体声 i16/10ms）",
        fmt.sample_rate, fmt.channels
    )));
    let session_id = ctx.session_id;
    let mut sender = SecureAudioSender::shared(socket, ctx);
    // 协议 §10：轮换切换 —— 本线程持有的发送端消费「待应用轮换」✓。
    if crate::runtime::apply_pending_to(&mut sender, session_id) {
        tracing::info!("§10：音频发送端已切换到新纪元 {}", sender.epoch());
    }
    let mut frames = 0u64;
    let mut last_stat = Instant::now();
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        let user_on = audio_on.load(Ordering::Relaxed);
        // 权限在会话期间可能被收回 → 每轮复查（闸门 TTL 250ms 内生效）。
        let admission = audio_admission(user_on, gate.current());
        if !admission {
            if user_on && !denied_notified {
                denied_notified = true;
                let _ = tx.send_blocking(UiMessage::Status(format!(
                    "客户端音频权限已被收回（当前权限：{}），主机停止发送音频",
                    gate.current().describe_zh()
                )));
            }
            // 关闭期间保持读时钟（丢弃样本），恢复时无陈旧数据突刺。
            let _ = capturer.read_frame();
            std::thread::sleep(AUDIO_TICK);
            continue;
        }
        if denied_notified {
            denied_notified = false;
            let _ = tx.send_blocking(UiMessage::Status(
                "客户端已获授音频权限——恢复发送音频".into(),
            ));
        }
        match capturer.read_frame() {
            Ok(Some(frame)) => {
                sender.send_frame(&frame_to_bytes(&frame), target)?;
                frames += 1;
            }
            Ok(None) => { /* 静默/未到周期：稍等再读 */ }
            Err(e) => {
                let _ = tx.send_blocking(UiMessage::Error(trf!(
                    "io.audio_capture_fail",
                    &[("e", &e.to_string())]
                )));
                break;
            }
        }
        if last_stat.elapsed() >= Duration::from_secs(1) {
            let f = frames as f64 / last_stat.elapsed().as_secs_f64();
            let _ = tx.send_blocking(UiMessage::AudioStatus(trf!(
                "status.audio_push_fps",
                &[("f", &f.to_string())]
            )));
            last_stat = Instant::now();
            frames = 0;
        }
        let used = t0.elapsed();
        if used < AUDIO_TICK {
            std::thread::sleep(AUDIO_TICK - used);
        }
    }
    Ok(())
}
pub(crate) fn run_client_audio(
    stop: Arc<AtomicBool>,
    session_done: Arc<AtomicBool>,
    jitter: Arc<Mutex<AudioJitterBuffer>>,
    volume: Arc<AtomicU32>,
    tx: &async_channel::Sender<UiMessage>,
    audio_on: Arc<AtomicBool>,
    jitter_frames: Arc<AtomicU32>,
) -> Result<()> {
    let mut player = AudioPlayer::new()?;
    let _ = tx.send_blocking(UiMessage::AudioStatus(tr!("status.audio_playing")));
    let silence = vec![0i16; AUDIO_FRAME_SAMPLES];
    let mut last_level = Instant::now();
    while !stop.load(Ordering::Relaxed) && !session_done.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        let gain = f32::from_bits(volume.load(Ordering::Relaxed));
        let frame = {
            let mut jb = jitter
                .lock()
                .map_err(|_| HermitixError::Protocol("音频抖动缓冲锁被污染".into()))?;
            jb.set_prefill_frames(jitter_frames.load(Ordering::Relaxed) as usize);
            if !audio_on.load(Ordering::Relaxed) {
                None
            } else {
                jb.pop()
            }
        };
        if let Err(e) = player.write_frame(&frame.unwrap_or_else(|| silence.clone()), gain) {
            let _ = tx.send_blocking(UiMessage::Error(trf!(
                "io.audio_play_fail",
                &[("e", &e.to_string())]
            )));
            break;
        }
        if last_level.elapsed() >= Duration::from_millis(500) {
            let level = jitter.lock().map(|g| g.level_ms()).unwrap_or(0);
            let _ = tx.send_blocking(UiMessage::AudioLevel(level));
            last_level = Instant::now();
        }
        let used = t0.elapsed();
        if used < AUDIO_TICK {
            std::thread::sleep(AUDIO_TICK - used);
        }
    }
    Ok(())
}
