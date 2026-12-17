//! D2 §10 多轮轮换回环测试（P1c，红→绿硬门）。
//!
//! 缺口（D2，已查证）：客户端轮换切换点只切 av 域接收器（client_frames.rs 的
//! RekeyAck/主机 Rekey 两分支），input/display/command 发送器留在旧纪元旧钥
//! （new_input_key 设而不用）——KEY_ROTATION_GRACE 后主机（io.rs:394-403 已切
//! 新钥）拒收客户端旧钥输入/指令/显示切换包，多轮轮换静默失效。
//!
//! 测试拓扑（bindings 夹具同款：主机侧由测试进程模拟，客户端侧跑生产
//! run_client_frames）：
//! - 真握手（with_pin 临时身份，不落盘）建立 SessionContext 对；
//! - 阶段 1/2：主机连续发起 2 轮 §10 轮换（Rekey → 客户端 Ack → 双方切换）；
//!   每轮 ack 后主机按真实主机口径切自己的接收器（io.rs:394-403：输入/指令
//!   接收器 ← new_input_key，指令回执发送器 ← new_av_key）；
//! - 阶段 3：客户端发起 1 轮轮换（request_rotation → 主机回执并切换 → 客户端
//!   RekeyAck 分支切换），覆盖第二个切换点与活纪元口径（handle_rekey_ack 必须
//!   用活值算新纪元，握手快照会让第二轮起确认必然失配）；
//! - 每轮两类断言：
//!   ① 发送器状态：input/display/command 发送器 epoch 全部 == 新纪元（快，
//!   60s 宽限不可等——宽限期内旧钥包仍可解，状态断言才是判别子）；
//!   ② 功能级：客户端以新钥发输入 → 线 epoch == 新纪元 → 主机侧以新钥真
//!   解密得 Some(event)（修复前 ①/② 的线 epoch 断言必红）。
//!
//! 进程级 §10 全局槽（PENDING/INITIATED）全程持 ROTATION_SLOT_LOCK 独占
//! （tests_iso::TEST_HOME_LOCK 同款模式），防与并行运行的槽位用例互染。

use super::*;

/// 测试统一 PIN（两侧一致 → 握手通过；bindings 夹具同口径）。
const ROT_TEST_PIN: &str = "246810";

/// 从 stream=1 包头解析（epoch, seq）：HXS1(4) | stream(1) | epoch(4 BE) |
/// seq(8 BE) | len(2)。与 bindings 夹具 parse_input_header 同构。
fn parse_input_header(pkt: &[u8]) -> Option<(u32, u64)> {
    if pkt.len() < 19 || pkt[..4] != *b"HXS1" || pkt[4] != 1 {
        return None;
    }
    let epoch = u32::from_be_bytes(pkt[5..9].try_into().ok()?);
    let seq = u64::from_be_bytes(pkt[9..17].try_into().ok()?);
    Some((epoch, seq))
}

/// 合成小尺寸纯色 JPEG 帧（tag_payload 后完整视频明文）：看门狗保险——
/// 无首帧时 run_client_frames 会在 FIRST_FRAME_TIMEOUT(10s) 后拆会话。
fn rot_test_jpeg_frame() -> Vec<u8> {
    let (w, h) = (32u32, 24u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    // chunks_mut（非 exact）：避开 clippy::chunks_exact_to_as_chunks（常量块尺寸）。
    for px in rgba.chunks_mut(4) {
        px[0] = 40;
        px[1] = 200;
        px[2] = 60;
        px[3] = 255;
    }
    let mut enc = select_encoder(VideoEncoderChoice::JpegSw, 90, 0, 0).expect("JpegSw 编码器");
    let (kind, media) = enc.encode(&rgba, w, h).expect("JPEG 编码");
    tag_payload(kind, &media)
}

/// 读句柄中发送器纪元（None = 句柄已释放；u32::MAX 作「读不到」标记）。
/// 三个具体类型各一份（走 transport 固有 epoch()，不依赖任何修复期新增项——
/// 本测试在修复前必须可编译、以断言失败形式红）。
fn input_epoch(handle: &InputHandle) -> u32 {
    handle
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.epoch()))
        .unwrap_or(u32::MAX)
}
fn display_epoch(handle: &DisplayHandle) -> u32 {
    handle
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.epoch()))
        .unwrap_or(u32::MAX)
}
fn command_epoch(handle: &CommandHandle) -> u32 {
    handle
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.epoch()))
        .unwrap_or(u32::MAX)
}

/// 轮询等三个输入域发送器 epoch 全部到达 target；到点返回实得三元组（断言用）。
fn wait_senders_at_epoch(
    input: &InputHandle,
    display: &DisplayHandle,
    command: &CommandHandle,
    target: u32,
    deadline: Instant,
) -> (u32, u32, u32) {
    loop {
        let trio = (
            input_epoch(input),
            display_epoch(display),
            command_epoch(command),
        );
        if trio == (target, target, target) || Instant::now() >= deadline {
            return trio;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 主机 socket 限时收一包指定流；其它流忽略（测试阶段串行，窗口内无并发）。
fn recv_stream_packet(
    host_sock: &UdpSocket,
    want: StreamKind,
    deadline: Instant,
) -> Option<Vec<u8>> {
    while Instant::now() < deadline {
        let timeout = deadline.saturating_duration_since(Instant::now());
        let _ = host_sock.set_read_timeout(Some(timeout.min(Duration::from_millis(100))));
        let mut buf = vec![0u8; 65535];
        match host_sock.recv_from(&mut buf) {
            Ok((n, _)) => {
                if stream_kind(&buf[..n]) == want {
                    return Some(buf[..n].to_vec());
                }
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => return None,
        }
    }
    None
}

/// 等客户端 RekeyAck（Command 流，input_key 域）：限时收包解密，返回首个 ack。
/// 线形态：客户端经命令通道回送的是 HostCommand::RekeyAck 包装
/// （send_rekey_ack_to_host → send_json(HostCommand::…)），故 Command 流
/// 接收器解出 CommandPacket::Command(HostCommand::RekeyAck{..})——
/// CommandPacket::RekeyAck 只出现在 Result 流（主机→客户端裸 ack）方向。
fn recv_rekey_ack(
    host_sock: &UdpSocket,
    cmd_rx: &mut SecureCommandReceiver,
    deadline: Instant,
) -> Option<hermitix_core::RekeyAck> {
    while Instant::now() < deadline {
        let pkt = recv_stream_packet(host_sock, StreamKind::Command, deadline)?;
        if let Some(CommandPacket::Command(HostCommand::RekeyAck { ack })) =
            cmd_rx.feed_packet(&pkt)
        {
            return Some(ack);
        }
    }
    None
}

/// 功能级断言：客户端输入域发送一条事件 → 主机 socket 收到 → 线 epoch/seq
/// 正确 → 主机接收器（已切新钥）真解密密文得事件。返回线 seq。
fn assert_input_roundtrip_under_new_key(
    input_handle: &InputHandle,
    input_rx: &mut SecureInputReceiver,
    host_sock: &UdpSocket,
    host_addr: &str,
    target_epoch: u32,
    round: u32,
) {
    let wire_seq = {
        let mut g = input_handle.lock().unwrap_or_else(|e| e.into_inner());
        let s = g.as_mut().expect("输入发送器应在场");
        s.send_tracked(&InputEvent::MouseMove { nx: 0.25, ny: 0.75 }, host_addr)
            .expect("客户端发送输入")
    };
    let pkt = recv_stream_packet(
        host_sock,
        StreamKind::Input,
        Instant::now() + Duration::from_secs(3),
    )
    .expect("主机 socket 应收到客户端输入包");
    let (wire_epoch, hdr_seq) = parse_input_header(&pkt).expect("输入包头可解析");
    assert_eq!(
        wire_epoch,
        target_epoch,
        "轮 {round}：输入包线 epoch 应为新纪元 {target_epoch}（仍是握手纪元 = 发送器没切 = D2 缺口）",
    );
    assert_eq!(
        hdr_seq, wire_seq,
        "轮 {round}：输入包线 seq 与 send_tracked 一致"
    );
    let event = input_rx
        .feed_packet(&pkt)
        .expect("主机侧应以新钥真解密客户端轮换后输入包");
    assert_eq!(
        event,
        InputEvent::MouseMove { nx: 0.25, ny: 0.75 },
        "轮 {round}：解密事件逐字段一致",
    );
}

#[test]
fn multi_round_rotation_keeps_client_senders_switched() {
    // §10 全局槽（PENDING/INITIATED）为进程级 OnceLock——独占到测试结束，
    // 与并行运行的槽位用例互斥（TEST_HOME_LOCK 同款模式）。
    let _slot_guard = ROTATION_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // ---- 真握手回环对：主机侧 = 测试模拟，客户端侧跑生产 run_client_frames ----
    let host_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("host bind"));
    let host_port = host_sock.local_addr().expect("local_addr").port();
    let host_addr = format!("127.0.0.1:{host_port}");
    let responder = HandshakeResponder::with_pin(ROT_TEST_PIN).expect("responder");
    let (hs_tx, hs_rx) = std::sync::mpsc::channel();
    {
        let hs = host_sock.clone();
        std::thread::spawn(move || {
            let (ctx, peer, _name) = responder.accept(&hs).expect("host accept");
            hs_tx.send((ctx, peer)).expect("交回主机会话");
        });
    }
    std::thread::sleep(Duration::from_millis(50));
    let client_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("client bind"));
    let client_ctx = HandshakeInitiator::with_pin(ROT_TEST_PIN)
        .expect("initiator")
        .handshake(&client_sock, &host_addr, "轮换回环客户端")
        .expect("客户端握手");
    let (host_ctx, client_addr) = hs_rx.recv().expect("host accept 应完成");

    // 客户端三发送器（client_start.rs:328-344 同款创建法）+ 与分发线程共享句柄。
    let input_handle: InputHandle = Arc::new(Mutex::new(Some(SecureInputSender::shared(
        client_sock.clone(),
        client_ctx.clone(),
    ))));
    let display_handle: DisplayHandle = Arc::new(Mutex::new(Some(SecureDisplaySender::shared(
        client_sock.clone(),
        client_ctx.clone(),
        DisplayFlow::Mode,
    ))));
    let command_handle: CommandHandle = Arc::new(Mutex::new(Some(SecureCommandSender::shared(
        client_sock.clone(),
        client_ctx.clone(),
        CommandFlow::Command,
    ))));

    // 客户端分发线程（生产代码路径）。
    let stop = Arc::new(AtomicBool::new(false));
    let rotation_packets = Arc::new(AtomicU64::new(0));
    let rotation_jumps = Arc::new(AtomicU64::new(0));
    let (tx, _tx_rx) = async_channel::unbounded::<UiMessage>();
    let (res_tx, res_rx) = std::sync::mpsc::channel();
    let client_thread = {
        let stop = stop.clone();
        let socket = client_sock.clone();
        let ctx = client_ctx.clone();
        let tx = tx.clone();
        let input_handle = input_handle.clone();
        let display_handle = display_handle.clone();
        let command_handle = command_handle.clone();
        let rotation_packets = rotation_packets.clone();
        let rotation_jumps = rotation_jumps.clone();
        let rekey_target = host_addr.clone();
        std::thread::Builder::new()
            .name("test-client-frames".into())
            .spawn(move || {
                let r = run_client_frames(
                    stop,
                    socket,
                    ctx,
                    &tx,
                    None,
                    VideoDecoderChoice::default(),
                    false,
                    None,
                    rotation_packets,
                    rotation_jumps,
                    input_handle,
                    display_handle,
                    Some(command_handle),
                    Some(rekey_target),
                );
                let _ = res_tx.send(r.is_ok());
            })
            .expect("spawn 客户端分发线程")
    };

    // 主机侧（测试模拟）：输入/指令接收器（input_key 域）+ 指令回执发送器
    // （av_key 域）——每轮 ack 后按真实主机口径切换（io.rs:394-403）。
    let mut input_rx = SecureInputReceiver::detached(host_ctx.clone());
    let mut cmd_rx = SecureCommandReceiver::detached(host_ctx.clone(), CommandFlow::Command);
    let mut cmd_result_tx =
        SecureCommandSender::shared(host_sock.clone(), host_ctx.clone(), CommandFlow::Result);

    // 看门狗保险：先发一帧 JPEG（epoch 1，av_key 域）。
    let mut frame_tx = SecureFrameSender::shared(host_sock.clone(), host_ctx.clone());
    frame_tx
        .send_frame(&rot_test_jpeg_frame(), &client_addr)
        .expect("发送初始帧（看门狗保险）");

    let grace = hermitix_crypto::KEY_ROTATION_GRACE;
    let mut host_epoch: u32 = 1; // 模拟主机自己的活纪元簿记。

    // ---- 阶段 1/2：主机连续发起 2 轮 §10 轮换 ----
    for round in 1..=2u32 {
        let target = host_epoch + 1;
        let host_eph = hermitix_crypto::IdentityKeypair::generate().expect("主机轮换临时身份");
        let payload = hermitix_transport::secure::rekey::RekeyPayload {
            epoch: target,
            new_pub: host_eph.public_bytes(),
            switch_at_seq: cmd_result_tx.seq().wrapping_add(1),
        };
        cmd_result_tx
            .send_rekey_to_client(&payload.to_hex(), &client_addr)
            .expect("发送主机 Rekey 请求");

        // 客户端：收 Rekey → 生成临时身份 → 回 RekeyAck → 同一切换点切换。
        let ack = recv_rekey_ack(
            &host_sock,
            &mut cmd_rx,
            Instant::now() + Duration::from_secs(5),
        )
        .expect("应收到客户端 RekeyAck");
        let keys = hermitix_transport::secure::rotation::derive_rotation_keys(
            host_ctx.session_id,
            &host_eph,
            ack.new_pub,
        )
        .expect("主机侧轮换密钥派生");

        // ① 发送器状态断言：三发送器应已同一切换点切到新纪元。
        let trio = wait_senders_at_epoch(
            &input_handle,
            &display_handle,
            &command_handle,
            target,
            Instant::now() + Duration::from_secs(2),
        );
        assert_eq!(
            trio,
            (target, target, target),
            "轮 {round} 轮换后客户端 input/display/command 发送器应全部切到新纪元 {target}（实得 {trio:?}）——留在旧纪元即 D2 缺口（宽限期后主机拒收旧钥包）",
        );

        // 主机侧按真实主机口径切换：输入域接收器 ← new_input_key，指令回执
        // 发送器 ← new_av_key（下一轮 Rekey 以新 av 钥发出）。
        input_rx.switch_to(target, keys.input, grace);
        cmd_rx.switch_to(target, keys.input, grace);
        cmd_result_tx.switch_to(target, keys.av, grace);
        host_epoch = target;

        // ② 功能级断言：新钥输入包线 epoch 正确 + 主机以新钥真解密。
        assert_input_roundtrip_under_new_key(
            &input_handle,
            &mut input_rx,
            &host_sock,
            &host_addr,
            target,
            round,
        );
    }

    // ---- 阶段 3：客户端发起 1 轮轮换（覆盖 RekeyAck 分支 + 活纪元口径） ----
    // request_rotation：命令通道发 Rekey（input_key 域）并登记发起记录。
    crate::runtime::request_rotation(&command_handle, &host_addr).expect("客户端发起轮换");
    let rekey_pkt = recv_stream_packet(
        &host_sock,
        StreamKind::Command,
        Instant::now() + Duration::from_secs(3),
    )
    .expect("主机侧应收到客户端 Rekey 请求");
    let client_payload = {
        let Some(cmd_pkt) = cmd_rx.feed_packet(&rekey_pkt) else {
            panic!("客户端 Rekey 请求解密失败（命令通道键/纪元不一致）");
        };
        match cmd_pkt.command() {
            Some(HostCommand::Rekey { payload_hex }) => {
                hermitix_transport::secure::rekey::RekeyPayload::from_hex(payload_hex.as_str())
                    .expect("Rekey 载荷格式合法")
            }
            _ => panic!("应收到 Rekey 指令"),
        }
    };
    // 目标纪元以请求载荷为准（活纪元口径：修复后 = 客户端活纪元 + 1）。
    let target3 = client_payload.epoch;
    let host_eph3 = hermitix_crypto::IdentityKeypair::generate().expect("主机轮换临时身份");
    let keys3 = hermitix_transport::secure::rotation::derive_rotation_keys(
        host_ctx.session_id,
        &host_eph3,
        client_payload.new_pub,
    )
    .expect("主机侧轮换密钥派生");
    let ack3 = hermitix_core::RekeyAck {
        new_pub: host_eph3.public_bytes(),
        switch_at_seq: client_payload.switch_at_seq,
    };
    cmd_result_tx
        .send_rekey_ack(&ack3, &client_addr)
        .expect("主机回送 RekeyAck");

    // ① 发送器状态：三发送器应全部切到 target3。
    let trio3 = wait_senders_at_epoch(
        &input_handle,
        &display_handle,
        &command_handle,
        target3,
        Instant::now() + Duration::from_secs(2),
    );
    assert_eq!(
        trio3,
        (target3, target3, target3),
        "客户端发起轮后三发送器应切到新纪元 {target3}（实得 {trio3:?}）",
    );

    // 主机侧切换（io.rs:394-403 口径）。
    input_rx.switch_to(target3, keys3.input, grace);
    cmd_rx.switch_to(target3, keys3.input, grace);
    cmd_result_tx.switch_to(target3, keys3.av, grace);

    // ② 功能级断言。
    assert_input_roundtrip_under_new_key(
        &input_handle,
        &mut input_rx,
        &host_sock,
        &host_addr,
        target3,
        3,
    );

    // ---- 收尾：停分发线程（≤200ms 内退出），确认走正常路径（非看门狗击毙） ----
    stop.store(true, Ordering::Relaxed);
    client_thread.join().expect("客户端分发线程 panic");
    let ok = res_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("分发线程应回报退出结果");
    assert!(
        ok,
        "run_client_frames 应在 stop 后返回 Ok（而非看门狗拆会话）"
    );
}

#[test]
fn host_rekey_completion_resets_jump_mirror() {
    // D2 发现 i 回归测试（P1c 条目 10）：客户端侧粘性跳变 churn。
    // 缺口：rotation_jumps 镜像（client_frames.rs:195 每拍存 receiver.epoch_jump_count()）
    // 由帧接收器跳变计数喂、只增不减——keepalive 触发（client_start.rs:431）读镜像 >0
    // 每拍（2s）重复发起轮换 → 见一次跳变即连续 churn；正常轮换 timing（客户端 Ack
    // 切换完成前收到新纪元包）也记跳变 → 粘性 → churn。修复（条目 9 同模式——
    // 「完成」时重置）：两个轮换切换点重置跳变计数 + 立即回写镜像。
    //
    // 测试：先造跳变（发 epoch 超前帧包 → 客户端帧接收器计跳变、镜像 >0），再主机
    // 发起一轮 Rekey → 客户端应答完成切换 → 断言镜像已重置为零（keepalive 触发源
    // 清零）。修复前红（粘性计数 → 镜像 >0 滞留）。keepalive 线程不在本夹具内（与既有
    // 测试同款），故断言镜像本身——hermitix-client 侧的真实 churn 行为见
    // rotation_loopback::jump_count_reset_keeps_keepalive_silent。
    let _slot_guard = ROTATION_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // ---- 真握手回环对：主机侧 = 测试模拟，客户端侧跑生产 run_client_frames ----
    let host_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("host bind"));
    let host_port = host_sock.local_addr().expect("local_addr").port();
    let host_addr = format!("127.0.0.1:{host_port}");
    let responder = HandshakeResponder::with_pin(ROT_TEST_PIN).expect("responder");
    let (hs_tx, hs_rx) = std::sync::mpsc::channel();
    {
        let hs = host_sock.clone();
        std::thread::spawn(move || {
            let (ctx, peer, _name) = responder.accept(&hs).expect("host accept");
            hs_tx.send((ctx, peer)).expect("交回主机会话");
        });
    }
    std::thread::sleep(Duration::from_millis(50));
    let client_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("client bind"));
    let client_ctx = HandshakeInitiator::with_pin(ROT_TEST_PIN)
        .expect("initiator")
        .handshake(&client_sock, &host_addr, "churn 回环客户端")
        .expect("客户端握手");
    let (host_ctx, client_addr) = hs_rx.recv().expect("host accept 应完成");

    let input_handle: InputHandle = Arc::new(Mutex::new(Some(SecureInputSender::shared(
        client_sock.clone(),
        client_ctx.clone(),
    ))));
    let display_handle: DisplayHandle = Arc::new(Mutex::new(Some(SecureDisplaySender::shared(
        client_sock.clone(),
        client_ctx.clone(),
        DisplayFlow::Mode,
    ))));
    let command_handle: CommandHandle = Arc::new(Mutex::new(Some(SecureCommandSender::shared(
        client_sock.clone(),
        client_ctx.clone(),
        CommandFlow::Command,
    ))));
    let stop = Arc::new(AtomicBool::new(false));
    let rotation_packets = Arc::new(AtomicU64::new(0));
    let rotation_jumps = Arc::new(AtomicU64::new(0));
    let (tx, _tx_rx) = async_channel::unbounded::<UiMessage>();
    let (res_tx, res_rx) = std::sync::mpsc::channel();
    let client_thread = {
        let stop = stop.clone();
        let socket = client_sock.clone();
        let ctx = client_ctx.clone();
        let tx = tx.clone();
        let input_handle = input_handle.clone();
        let display_handle = display_handle.clone();
        let command_handle = command_handle.clone();
        let rotation_packets = rotation_packets.clone();
        let rotation_jumps = rotation_jumps.clone();
        let rekey_target = host_addr.clone();
        std::thread::Builder::new()
            .name("test-client-frames-churn".into())
            .spawn(move || {
                let r = run_client_frames(
                    stop,
                    socket,
                    ctx,
                    &tx,
                    None,
                    VideoDecoderChoice::default(),
                    false,
                    None,
                    rotation_packets,
                    rotation_jumps,
                    input_handle,
                    display_handle,
                    Some(command_handle),
                    Some(rekey_target),
                );
                let _ = res_tx.send(r.is_ok());
            })
            .expect("spawn 客户端分发线程")
    };

    let mut input_rx = SecureInputReceiver::detached(host_ctx.clone());
    let mut cmd_rx = SecureCommandReceiver::detached(host_ctx.clone(), CommandFlow::Command);
    let mut cmd_result_tx =
        SecureCommandSender::shared(host_sock.clone(), host_ctx.clone(), CommandFlow::Result);
    let mut frame_tx = SecureFrameSender::shared(host_sock.clone(), host_ctx.clone());
    frame_tx
        .send_frame(&rot_test_jpeg_frame(), &client_addr)
        .expect("发送初始帧（看门狗保险）");

    let grace = hermitix_crypto::KEY_ROTATION_GRACE;

    // ---- 造跳变：发 epoch 2 帧包（客户端仍 epoch 1）→ 帧接收器 classify 计跳变 ----
    // epoch 检查先于解密——包被 Jump 拒（不注入/不解码），但 jump_count 已计。
    frame_tx.switch_to(2, host_ctx.av_key(), grace);
    frame_tx
        .send_frame(&rot_test_jpeg_frame(), &client_addr)
        .expect("发送跳变帧包");
    let jump_deadline = Instant::now() + Duration::from_secs(2);
    while rotation_jumps.load(Ordering::Relaxed) == 0 && Instant::now() < jump_deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        rotation_jumps.load(Ordering::Relaxed) > 0,
        "epoch 超前帧包应使客户端帧接收器记跳变（镜像 >0）——否则测试前提不成立",
    );

    // ---- 主机发起一轮 Rekey（epoch 2）→ 客户端应答并完成切换 ----
    let host_eph = hermitix_crypto::IdentityKeypair::generate().expect("主机轮换临时身份");
    let payload = hermitix_transport::secure::rekey::RekeyPayload {
        epoch: 2,
        new_pub: host_eph.public_bytes(),
        switch_at_seq: cmd_result_tx.seq().wrapping_add(1),
    };
    cmd_result_tx
        .send_rekey_to_client(&payload.to_hex(), &client_addr)
        .expect("发送主机 Rekey 请求");
    let ack = recv_rekey_ack(
        &host_sock,
        &mut cmd_rx,
        Instant::now() + Duration::from_secs(5),
    )
    .expect("应收到客户端 RekeyAck");
    let keys = hermitix_transport::secure::rotation::derive_rotation_keys(
        host_ctx.session_id,
        &host_eph,
        ack.new_pub,
    )
    .expect("主机侧轮换密钥派生");
    let trio = wait_senders_at_epoch(
        &input_handle,
        &display_handle,
        &command_handle,
        2,
        Instant::now() + Duration::from_secs(2),
    );
    assert_eq!(
        trio,
        (2, 2, 2),
        "客户端三发送器应切到 epoch 2（切换完成 = 重置点已过）"
    );
    input_rx.switch_to(2, keys.input, grace);
    cmd_rx.switch_to(2, keys.input, grace);
    cmd_result_tx.switch_to(2, keys.av, grace);

    // ---- 断言（条目 10 判别子）：轮换完成后跳变镜像应重置为零 ----
    // 重置点在切换处立即回写镜像；分发循环每拍也从 receiver 重存——给一拍时间保险。
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        rotation_jumps.load(Ordering::Relaxed),
        0,
        "轮换完成后跳变镜像应重置为零（keepalive 触发源——粘性计数会让 keepalive 每拍重复发起 → churn；发现 i）",
    );

    stop.store(true, Ordering::Relaxed);
    client_thread.join().expect("客户端分发线程 panic");
    let ok = res_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("分发线程应回报退出结果");
    assert!(ok, "run_client_frames 应在 stop 后返回 Ok");
}
