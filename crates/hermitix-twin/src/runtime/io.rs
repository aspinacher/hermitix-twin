//! runtime 的 io 段（按规则 22 拆出）。

use super::*;
use crate::{tr, trf};

/// Host 输入分发循环：同一 socket 收包 → 输入事件解密 → 注入系统。
/// 线程管线参数直传：拆参数结构体会拉长全部调用点且无行为收益，按管线惯例放行。
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_host_input(
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    last_seen: Arc<AtomicU64>,
    socket: Arc<UdpSocket>,
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    ctx: SessionContext,
    peer: &str,
    tx: &async_channel::Sender<UiMessage>,
    // （枚举失败等）→ 注入退回主显示器路径（单主屏等价）。
    monitor_rect: Option<(i32, i32, u32, u32)>,
    video_settings: Arc<Mutex<VideoSettings>>,
) -> Result<()> {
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
    // D2 发现 f 修复（P1c 条目 8）：Nack 发送器会话级常驻（InputHandle 句柄模式——
    // stream.rs:124 同款；主机 io 循环全程持有，无需 Option）。旧实现每事件新建：
    // 线 seq 恒 0 → 客户端 SlidingWindow 把会话首条之后的 Nack 全部去重丢弃；且
    // epoch/av 钥恒握手快照 → 轮换+宽限后客户端完全解不出。av_key 域（host→client
    // Nack 流——SecureNackSender::shared 用 session.av_key()）——随两侧切换列表换新钥。
    let nack_tx: Arc<std::sync::Mutex<SecureNackSender>> = Arc::new(std::sync::Mutex::new(
        SecureNackSender::shared(socket.clone(), ctx.clone()),
    ));
    let mut injector = Injector::new()?;
    // 无 INPUT 位则**不注入系统**并回 Nack（只读设备仍可看画面、仍需保活）。
    let permission_gate = PermissionGate::new(&ctx.peer_pubkey);
    // 增量，SendInput 注入会被忽略/出现加速度畸变。设备在则优先走它，
    // 不在则回退 SendInput 并**明确告知**——绝不静默降级（vmouse client
    // 的第 5 条设计约束：不能让用户以为 FPS 鼠标正常）。
    // 「虚拟鼠标已失效」只提醒一次的节流阀（否则 driver 被拔后每个事件刷一条）。
    let vmouse_warned = std::sync::atomic::AtomicBool::new(false);
    let vmouse = match crate::vmouse_bridge::VmouseBridge::open() {
        Ok(b) => {
            let _ = tx.send_blocking(UiMessage::Status(trf!(
                "rt.mouse_inject_hid",
                &[(
                    "t",
                    crate::vmouse_bridge::MouseBackend::VirtualHid
                        .label()
                        .as_str()
                )]
            )));
            Some(b)
        }
        Err(reason) => {
            // 只告知一次，且说清怎么恢复——不每次鼠标事件都刷。
            let _ = tx.send_blocking(UiMessage::Status(trf!(
                "io.mouse_inject",
                &[
                    (
                        "t",
                        crate::vmouse_bridge::MouseBackend::SendInput
                            .label()
                            .as_str()
                    ),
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
    injector.set_capture_rect(monitor_rect);
    if let Some((x, y, w, h)) = monitor_rect {
        let _ = tx.send_blocking(UiMessage::Status(trf!(
            "rt.input_map_base",
            &[
                ("x", &x.to_string()),
                ("y", &y.to_string()),
                ("w", &w.to_string()),
                ("h", &h.to_string())
            ]
        )));
    }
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
    let key_started_at = std::time::Instant::now();
    let mut encrypted_packets: u64 = 0;
    let mut denied_input_events: u64 = 0;
    let mut last_denied_nack = std::time::Instant::now() - Duration::from_secs(1);
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        let payload = match rx.recv_timeout(Duration::from_millis(DISPATCH_TIMEOUT_MS)) {
            Ok(p) => p,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let n = payload.len();
        let buf = payload.as_slice();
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
                    let _ = tx.send_blocking(UiMessage::Status(tr!("rt.key_rotation_triggered")));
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
                // 动作，无 ADMIN 位 → 拒绝执行并回执说明原因（不静默、不执行）。
                if !permission_gate.allows_admin() {
                    // 权限位经 UI 侧单点映射 perm_bits_text（perm.* 词条同族）：session crate
                    // 是纯协议库，describe_zh 恒中文；zh 结果逐字一致，en 给英文权限名。
                    let detail = trf!(
                        "rt.perm_denied_disp",
                        &[(
                            "perm",
                            &crate::ui::perm_bits_text(permission_gate.current().bits())
                        )]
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
                        let _ = tx.send_blocking(UiMessage::Error(trf!(
                            "io.ack_send_fail",
                            &[("e", &e.to_string())]
                        )));
                    }
                    continue;
                }
                let _ = tx.send_blocking(UiMessage::Status(trf!(
                    "rt.disp_req_received",
                    &[("m", mode.label())]
                )));
                let report = crate::display::apply_display_mode(mode);
                let result_word = if report.applied {
                    tr!("word.applied")
                } else {
                    tr!("word.not_applied")
                };
                let _ = tx.send_blocking(UiMessage::Status(trf!(
                    "rt.disp_switch_result",
                    &[("result", &result_word), ("detail", &report.detail)]
                )));
                // 主机侧留痕 + 回执客户端。
                let _ = tx.send_blocking(UiMessage::DisplayReport(report.clone()));
                if let Err(e) = disp_result_tx.send_report(&report, peer) {
                    let _ = tx.send_blocking(UiMessage::Error(trf!(
                        "io.ack_send_fail",
                        &[("e", &e.to_string())]
                    )));
                }
            }
            continue; // 显示模式包不算输入事件
        }
        // R3 一键重启指令（优先于输入包判定；错误方向/认证失败在 feed 内拒绝）。
        if let Some(pkt) = cmd_rx.feed_packet(&buf[..n]) {
            last_seen.store(now_millis(), Ordering::Relaxed);
            // 应用目录查询（AppTile 数据链路②b）：只读、无系统动作——不要求
            // ADMIN 位（「只读设备仍可看画面」同口径）；回执照既有指令通道。
            if matches!(pkt.command(), Some(HostCommand::ListApps)) {
                crate::hostcmd::respond_list_apps(&cmd_result_tx, peer);
                continue;
            }
            // 无 ADMIN 位 → 拒绝执行并回执说明原因（绝不执行后再解释）。
            if !permission_gate.allows_admin() {
                // 权限位经 UI 侧单点映射 perm_bits_text（perm.* 词条同族）：session crate
                // 是纯协议库，describe_zh 恒中文；zh 结果逐字一致，en 给英文权限名。
                let detail = trf!(
                    "rt.perm_denied_cmd",
                    &[(
                        "perm",
                        &crate::ui::perm_bits_text(permission_gate.current().bits())
                    )]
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
            // 「切换采集显示器」也走进重启路径：先回执「被控端正在重启」（假消息，
            // 用户以为对方在重启自己），随后又回一条「不支持」。
            match pkt.command() {
                Some(HostCommand::SessionClose { reason }) => {
                    tracing::info!(peer = %peer, "客户端主动结束会话：{reason}");
                    let _ = tx.send_blocking(UiMessage::Status(trf!(
                        "status.client_left",
                        &[("r", reason)]
                    )));
                    return Ok(());
                }
                Some(HostCommand::RekeyAck { ack }) => {
                    // D2 发现 a 修复（P1c 条目 4）：确认到达处理拆在 rotation.rs（规则 22）——
                    // 校验 → 派生 → 登记 → 主机自身对称切换（handle_host_rekey_ack）。
                    crate::runtime::handle_host_rekey_ack(
                        &ctx,
                        ack,
                        &mut receiver,
                        &mut cmd_rx,
                        &cmd_result_tx,
                        &mut disp_rx,
                        &mut disp_result_tx,
                        &nack_tx,
                    );
                }
                Some(HostCommand::Reboot) => {
                    tracing::info!(peer = %peer, "R3：收到一键重启指令");
                    let _ = tx.send_blocking(UiMessage::Status(tr!("rt.reboot_cmd_received")));
                    // 回执先行：重启一旦执行进程即退出，再无发送机会。
                    let accepted = HostCommandReport::new(
                        HostCommandOutcome::Accepted,
                        tr!("rt.reboot_ack_detail"),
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
                            crate::runtime::set_pending_rotation(crate::runtime::PendingRotation {
                                session_id: ctx.session_id,
                                new_epoch: epoch,
                                new_input_key: keys.input,
                                new_av_key: keys.av,
                                grace: hermitix_crypto::KEY_ROTATION_GRACE,
                                switch_at_seq,
                            });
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
                            // D2 发现 f 修复（P1c 条目 8）：Nack 发送器随会话轮换 av 钥
                            // （host→client Nack 流，av 域）——否则轮换后 Nack 仍用旧钥/旧纪元。
                            {
                                let mut sender = nack_tx
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                sender.switch_to(pending.new_epoch, pending.new_av_key, grace);
                            }
                            // D2 发现 h 修复（P1c 条目 9）：轮换完成即重置跳变计数——触发它的
                            // 异常已处理；粘性计数会让后续正常包继续触发（churn）。
                            receiver.reset_epoch_jump_count();
                            let _ = tx.send_blocking(UiMessage::Status(tr!("rt.rekey_confirmed")));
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
                    // 「切没切成」的结论，只能盯着画面变化去猜。
                    let report = match hermitix_capture::enumerate_monitors() {
                        Ok(monitors) if (index as usize) < monitors.len() => {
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
                            let _ = tx.send_blocking(UiMessage::Status(trf!(
                                "rt.disp_switch_client_req",
                                &[("i", &index.to_string())]
                            )));
                            HostCommandReport::new(
                                HostCommandOutcome::Accepted,
                                trf!("io.disp_switched", &[("i", &index.to_string())]),
                            )
                        }
                        Ok(monitors) => {
                            let msg = trf!(
                                "rt.disp_index_missing",
                                &[
                                    ("i", &index.to_string()),
                                    ("n", &monitors.len().to_string())
                                ]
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
                // 应用窗口采集目标（②c）：ADMIN 门后（采集源是主机全局状态，与
                // SetCaptureMonitor 同类同门）；匹配/切换/回执都在 hostcmd，切换于
                // 下一帧边界生效。模式不带 `&`：String 字段经 match 默认绑定模式
                // 给出 &String（u32 Copy 的 SetCaptureMonitor 才用 `&` 模式）。
                Some(HostCommand::CaptureTarget { app_id }) => {
                    let report =
                        crate::hostcmd::respond_capture_target(&cmd_result_tx, peer, app_id);
                    let _ = tx.send_blocking(UiMessage::Status(report.detail.clone()));
                }
                // 不可达：ListApps 已由上方只读预门消费（此处仅满足穷尽性）。
                Some(HostCommand::ListApps) => {}
                None => {}
            }
            continue; // 指令包不算输入事件
        }
        if let Some(event) = receiver.feed_packet(&buf[..n]) {
            last_seen.store(now_millis(), Ordering::Relaxed);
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
                        // 权限位经 UI 侧单点映射 perm_bits_text（perm.* 词条同族）：session crate
                        // 是纯协议库，describe_zh 恒中文；zh 结果逐字一致，en 给英文权限名。
                        let reason = trf!(
                            "rt.perm_denied_input",
                            &[(
                                "perm",
                                &crate::ui::perm_bits_text(permission_gate.current().bits())
                            )]
                        );
                        if let Some(seq) = receiver.last_packet_seq() {
                            let mut sender = nack_tx
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            if let Err(ne) = sender.send_nack_with_code(
                                seq,
                                hermitix_core::error_codes::PERMISSION_DENIED,
                                &reason,
                                peer,
                            ) {
                                let _ = tx.send_blocking(UiMessage::Error(trf!(
                                    "io.input_ack_fail",
                                    &[("e", &ne.to_string())]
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
                        let reason =
                            trf!("rt.control_held_by_other", &[("c", controller.as_str())]);
                        if let Some(seq) = receiver.last_packet_seq() {
                            let mut sender = nack_tx
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            if let Err(ne) = sender.send_nack_with_code(
                                seq,
                                hermitix_core::error_codes::generic(
                                    hermitix_core::error_codes::DOMAIN_SEC,
                                ),
                                &reason,
                                peer,
                            ) {
                                let _ = tx.send_blocking(UiMessage::Error(trf!(
                                    "io.input_ack_fail",
                                    &[("e", &ne.to_string())]
                                )));
                            }
                        }
                        tracing::warn!("§12：控制权在 {controller} 手里，已拒收输入事件");
                    }
                    continue;
                }
            }
            let mut took_vmouse = false;
            if let Some(vm) = vmouse.as_ref() {
                if !vm.is_available() {
                    if !vmouse_warned.swap(true, Ordering::Relaxed) {
                        let _ = tx.send_blocking(UiMessage::Status(tr!("rt.vmouse_dead_fallback")));
                    }
                } else {
                    vmouse_warned.store(false, Ordering::Relaxed);
                    match &event {
                        hermitix_core::InputEvent::MouseMove { nx, ny } => {
                            if let Some((_, _, w, h)) = monitor_rect {
                                vm.move_abs(*nx, *ny, w, h);
                                took_vmouse = true;
                            }
                        }
                        hermitix_core::InputEvent::MouseButton { button, down } => {
                            let mask = crate::vmouse_bridge::button_mask_for(*button);
                            if mask != 0 {
                                vm.button(mask, *down);
                                took_vmouse = true;
                            }
                        }
                        hermitix_core::InputEvent::Scroll { dx, dy } => {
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
                    let _ = tx.send_blocking(UiMessage::Error(trf!(
                        "io.inject_fail",
                        &[("e", &e.to_string())]
                    )));
                    if let Some(seq) = receiver.last_packet_seq() {
                        let mut sender = nack_tx
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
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
pub(crate) fn run_host_audio(
    stop: Arc<AtomicBool>,
    session_stop: Arc<AtomicBool>,
    socket: Arc<UdpSocket>,
    target: &str,
    ctx: SessionContext,
    tx: &async_channel::Sender<UiMessage>,
    audio_on: Arc<AtomicBool>,
) -> Result<()> {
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
            // 权限位经 UI 侧单点映射 perm_bits_text（perm.* 词条同族）：session crate
            // 是纯协议库，describe_zh 恒中文；zh 结果逐字一致，en 给英文权限名。
            let _ = tx.send_blocking(UiMessage::Status(trf!(
                "rt.audio_perm_denied",
                &[("perm", &crate::ui::perm_bits_text(gate.current().bits()))]
            )));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    if denied_notified {
        let _ = tx.send_blocking(UiMessage::Status(tr!("rt.audio_perm_granted_start")));
    }
    let mut capturer = AudioCapturer::new()?;
    let fmt = capturer.device_format();
    let _ = tx.send_blocking(UiMessage::AudioStatus(trf!(
        "status.audio_capturing",
        &[
            ("r", &fmt.sample_rate.to_string()),
            ("c", &fmt.channels.to_string())
        ]
    )));
    let session_id = ctx.session_id;
    let mut sender = SecureAudioSender::shared(socket, ctx);
    if crate::runtime::apply_pending_to(&mut sender, session_id) {
        tracing::info!("§10：音频发送端已切换到新纪元 {}", sender.epoch());
    }
    let mut frames = 0u64;
    let mut last_stat = Instant::now();
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        let user_on = audio_on.load(Ordering::Relaxed);
        let admission = audio_admission(user_on, gate.current());
        if !admission {
            if user_on && !denied_notified {
                denied_notified = true;
                // 权限位经 UI 侧单点映射 perm_bits_text（perm.* 词条同族）：session crate
                // 是纯协议库，describe_zh 恒中文；zh 结果逐字一致，en 给英文权限名。
                let _ = tx.send_blocking(UiMessage::Status(trf!(
                    "rt.audio_perm_revoked",
                    &[("perm", &crate::ui::perm_bits_text(gate.current().bits()))]
                )));
            }
            let _ = capturer.read_frame();
            std::thread::sleep(AUDIO_TICK);
            continue;
        }
        if denied_notified {
            denied_notified = false;
            let _ = tx.send_blocking(UiMessage::Status(tr!("rt.audio_perm_granted_resume")));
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
                .map_err(|_| HermitixError::Protocol(tr!("rt.audio_jitter_lock_poisoned")))?;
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
