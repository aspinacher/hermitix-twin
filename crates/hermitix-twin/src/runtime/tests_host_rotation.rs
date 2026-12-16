//! D2 发现 a 回归测试（P1c 条目 4）：主机发起 §10 轮换——主机侧对称切换。
//!
//! 缺口（发现 a）：io.rs 的 RekeyAck 分支（主机发起之确认到达）只
//! set_pending_rotation、不切主机自己的 receiver/cmd_rx/cmd_result_tx/disp_rx/
//! disp_result_tx（对照客户端发起分支 io.rs:394-403 的全量切换）。自动轮换
//! （24h/2^24 包/epoch 跳变）场景主机留旧钥：客户端侧修复后，主机以 epoch
//! 跳变拒收客户端新钥输入（静默失效）、客户端侧视频也在宽限后饿死。
//!
//! 测试拓扑：主机 = 生产 run_host_input（被测代码）+ 路由线程喂包；客户端 =
//! **手动模拟**（无分发线程——测试自行收 Rekey、派生新钥、回 RekeyAck、按需
//! 切自己的发送器/接收器；也因此主机自动触发的第二轮 Rekey 无人应答，不会
//! 把测试拖进多轮竞态）。
//!
//! 权限前提：主机指令通道有 ADMIN 权限门（io.rs:193——无 ADMIN 位则拒绝执行
//! 任何指令，**含 RekeyAck**——fail-closed：未知指纹无任何权限）。测试客户端
//! 用 TestHome 隔离数据根 + 信任库播种**仅 ADMIN** 位：指令通道放行（轮换可
//! 完成、SetCaptureMonitor 可执行），输入门仍拒（① 的权限拒收 Nack 可观察），
//! 且 SetCaptureMonitor 用非法索引 → 只回执不改采集配置（测试机零副作用）。
//!
//! 触发方式：伪造 epoch 跳变包 ×2——主机接收器 classify 计 jump（dispatch 在
//! trigger 检查之后），第二包的迭代命中 should_rotate 自动触发
//! request_rotation_from_host。
//!
//! 断言（条目 4 修复前 ① 必红——主机接收器留旧纪元，新钥输入判 epoch 跳变拒收、
//! 无 Nack；条目 8 修复前 ①-b 必红——第二条 Nack 被去重丢弃；条目 9 修复前
//! 末尾断言必红——粘性计数致 R3 的 initiated 滞留）：
//! ① 客户端新钥输入 → 主机以新钥真解密 → INPUT 权限门拒 → 权限拒收 Nack
//!    回来（Nack 关联线 seq/码/文案）——兼作「主机已切换」的等待点（输入域
//!    与指令域接收器同一原子分支切换）；
//! ①-b 会话内第二条权限拒收 Nack 也被观察（线 seq 递增——条目 8：Nack 发送器
//!    会话级常驻；修复前每事件新建 → 线 seq 恒 0 → 被客户端 SlidingWindow 去重）；
//! ③ 宽限锚点（新旧皆绿）：主机切换后，旧纪元+旧钥指令包（未切换的发送器）
//!    → 主机 cmd_rx 以 epoch 窗口 + 密钥宽限接受 → ADMIN 门 → 非法索引回执
//!    （av 域新钥）客户端可解；
//! ② av 方向（判别子）：新钥指令包 → 主机解密执行 → av 域新钥回执客户端
//!    新钥可解（双向）；
//! 第 2 轮（条目 6/8/9）：伪造跳变包 ×2 再触发 R2 → 应答收敛 epoch 3 → R2-A
//!    新钥指令回执 + R2-B 新钥输入 Nack（真实 nack_rx 可解）→ 末尾断言轮换完成
//!    后正常包不再触发（initiated 不重复出现）。
//!
//! 重放窗口纪律：指令流（cmd_rx 严格递增）共用一个发送器按 seq 递增——
//! RekeyAck(0) → ③ 旧钥指令(1) → ② 新钥指令(2) → 第 2 轮 RekeyAck(3) → R2-A(4)；
//! 输入流共用 input_tx：①(0) → ①-b(1) → R2-B(2) → 条目 9 正常包(3)；主机 Nack
//! 发送器会话级常驻（条目 8）：线 seq 递增（①=0、①-b=1、R2-B=2），客户端
//! SlidingWindow 全收。
//!
//! 进程级 §10 全局槽持 ROTATION_SLOT_LOCK 独占；数据根持 TestHome 独占
//! （TEST_HOME_LOCK 与 tests_b/tests_c 串行）。

use super::tests_iso::TestHome;
use super::*;

const HOST_ROT_TEST_PIN: &str = "246810";

/// 客户端 socket 限时收一个原始包。
fn recv_client_packet(client_sock: &UdpSocket, deadline: Instant) -> Option<Vec<u8>> {
    while Instant::now() < deadline {
        let timeout = deadline.saturating_duration_since(Instant::now());
        let _ = client_sock.set_read_timeout(Some(timeout.min(Duration::from_millis(100))));
        let mut buf = vec![0u8; 65535];
        match client_sock.recv_from(&mut buf) {
            Ok((n, _)) => return Some(buf[..n].to_vec()),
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

/// 等主机 Rekey 请求（CommandResult 流）：返回 (目标纪元, 主机临时公钥, 切换点)。
/// 会话建立时主机会先发一条 DisplayResult 初始报告——流不匹配自然被丢弃。
fn recv_host_rekey(
    client_sock: &UdpSocket,
    result_rx: &mut SecureCommandReceiver,
    deadline: Instant,
) -> Option<(u32, [u8; 32], u64)> {
    while Instant::now() < deadline {
        let pkt = recv_client_packet(client_sock, deadline)?;
        if let Some(CommandPacket::Command(HostCommand::Rekey { payload_hex })) =
            result_rx.feed_packet(&pkt)
        {
            let payload =
                hermitix_transport::secure::rekey::RekeyPayload::from_hex(payload_hex.as_str())?;
            return Some((payload.epoch, payload.new_pub, payload.switch_at_seq));
        }
    }
    None
}

/// 等 Nack（InputResult 流）。途中遇到的 CommandResult 流 Rekey 包**暂存进
/// `rekey_stash`**（不丢弃）——条目 9 修复前（粘性计数）R2 在 ① 输入包到达时
/// 就被触发、比 Nack 先到，不暂存会被本函数消费掉、第 2 轮捕获找不到；修复后
/// （完成即重置计数）R2 由伪造跳变包触发、不会在此出现（stash 为空）。
/// 其它流由各自接收器消费丢弃（手动模拟客户端不应答）。
fn recv_input_nack(
    client_sock: &UdpSocket,
    nack_rx: &mut SecureNackReceiver,
    result_rx: &mut SecureCommandReceiver,
    rekey_stash: &mut Vec<hermitix_transport::secure::rekey::RekeyPayload>,
    deadline: Instant,
) -> Option<hermitix_transport::secure::InputNack> {
    while Instant::now() < deadline {
        let pkt = recv_client_packet(client_sock, deadline)?;
        if let Some(nack) = nack_rx.feed_packet(&pkt) {
            return Some(nack);
        }
        if let Some(CommandPacket::Command(HostCommand::Rekey { payload_hex })) =
            result_rx.feed_packet(&pkt)
        {
            if let Some(payload) =
                hermitix_transport::secure::rekey::RekeyPayload::from_hex(payload_hex.as_str())
            {
                rekey_stash.push(payload);
            }
        }
    }
    None
}

/// 等指令回执（CommandResult 流的 Report）；其它流消费丢弃。
fn recv_host_report(
    client_sock: &UdpSocket,
    result_rx: &mut SecureCommandReceiver,
    nack_rx: &mut SecureNackReceiver,
    deadline: Instant,
) -> Option<HostCommandReport> {
    while Instant::now() < deadline {
        let pkt = recv_client_packet(client_sock, deadline)?;
        if let Some(CommandPacket::Report(report)) = result_rx.feed_packet(&pkt) {
            return Some(report);
        }
        let _ = nack_rx.feed_packet(&pkt);
    }
    None
}

#[test]
fn host_initiated_rotation_switches_host_receivers_and_senders() {
    // 数据根隔离（TestHome 独占隔离窗口，与 tests_b/tests_c 串行）——信任库播种落盘用。
    let _home = TestHome::new();
    // §10 全局槽（INITIATED）进程级独占（request_rotation_from_host 登记用）。
    let _slot_guard = ROTATION_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // ---- 真握手回环对：主机 = run_host_input（被测），客户端 = 手动模拟 ----
    let host_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("host bind"));
    let host_port = host_sock.local_addr().expect("local_addr").port();
    let host_addr = format!("127.0.0.1:{host_port}");
    let responder = HandshakeResponder::with_pin(HOST_ROT_TEST_PIN).expect("responder");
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
    // 客户端长期身份（临时、仅内存）：主机权限门按**对端公钥**查信任库——播种必须用
    // 客户端自己的公钥（ctx.peer_pubkey 是对端 = 主机的，别搞混）。
    let client_ident = DeviceIdentity::ephemeral();
    let client_ctx = HandshakeInitiator::with_identity(client_ident.clone(), HOST_ROT_TEST_PIN)
        .expect("initiator")
        .handshake(&client_sock, &host_addr, "主机侧轮换回环客户端")
        .expect("客户端握手");
    let (host_ctx, client_addr) = hs_rx.recv().expect("host accept 应完成");

    // ---- 信任库播种：测试客户端公钥**仅 ADMIN** 位（隔离数据根内）----
    // 指令通道 ADMIN 门放行（RekeyAck/指令可执行）；输入门仍拒（① 的 Nack 可
    // 观察）；权限门 250ms TTL 缓存——首读发生在 ACK 到达时，播种先于一切流量。
    let client_fp = TrustStore::fingerprint(&client_ident.public_bytes());
    {
        let mut store = TrustStore::load();
        store
            .mark_mutual(&client_ident.public_bytes(), "host-rot-test")
            .expect("信任库写入互信记录");
        store
            .set_permissions(&client_fp, hermitix_session::PermissionBits::ADMIN)
            .expect("设置权限位");
    }

    // ---- 主机 io 循环（被测代码）+ 路由线程（socket → io 通道） ----
    let stop = Arc::new(AtomicBool::new(false));
    let session_stop = Arc::new(AtomicBool::new(false));
    let last_seen = Arc::new(AtomicU64::new(0));
    let (io_tx, io_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let (tx, _tx_rx) = async_channel::unbounded::<UiMessage>();
    {
        let socket = host_sock.clone();
        let stop_r = stop.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 65535];
            let _ = socket.set_read_timeout(Some(Duration::from_millis(100)));
            while !stop_r.load(Ordering::Relaxed) {
                match socket.recv_from(&mut buf) {
                    Ok((n, _)) => {
                        if io_tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(ref e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        continue;
                    }
                    Err(_) => break,
                }
            }
        });
    }
    let (res_tx, res_rx) = std::sync::mpsc::channel();
    let host_thread = {
        let stop = stop.clone();
        let session_stop = session_stop.clone();
        let last_seen = last_seen.clone();
        let socket = host_sock.clone();
        let ctx = host_ctx.clone();
        let peer = client_addr.clone();
        let tx = tx.clone();
        let video_settings = Arc::new(Mutex::new(VideoSettings::default()));
        std::thread::Builder::new()
            .name("test-host-io".into())
            .spawn(move || {
                let r = run_host_input(
                    stop,
                    session_stop,
                    last_seen,
                    socket,
                    io_rx,
                    ctx,
                    &peer,
                    &tx,
                    None,
                    video_settings,
                );
                let _ = res_tx.send(r.is_ok());
            })
            .expect("spawn host io 线程")
    };

    // ---- 客户端侧（手动模拟）：指令结果/Nack 接收器 + 输入/指令发送器 ----
    let mut result_rx = SecureCommandReceiver::detached(client_ctx.clone(), CommandFlow::Result);
    let mut nack_rx = SecureNackReceiver::detached(client_ctx.clone());
    let mut input_tx = SecureInputSender::shared(client_sock.clone(), client_ctx.clone());
    // 指令发送器与 RekeyAck 同一实例（同流同密钥域，seq 连续递增友好）。
    let mut cmd_tx = SecureCommandSender::shared(
        client_sock.clone(),
        client_ctx.clone(),
        CommandFlow::Command,
    );

    // ---- 触发主机发起轮换：伪造 epoch 跳变包 ×2 ----
    // 第一包只增 jump 计数（trigger 检查在 dispatch 之前）；第二包的迭代命中
    // should_rotate → request_rotation_from_host。包本身在主机侧被 epoch 检查
    // 拒（密钥无关——检查先于解密），无注入/无回执副作用。
    let mut forged_tx = SecureInputSender::shared(client_sock.clone(), client_ctx.clone());
    forged_tx.switch_to(2, client_ctx.input_key(), Duration::from_secs(60));
    forged_tx
        .send(&InputEvent::Scroll { dx: 0, dy: 0 }, &host_addr)
        .expect("伪造跳变包 1");
    forged_tx
        .send(&InputEvent::Scroll { dx: 0, dy: 0 }, &host_addr)
        .expect("伪造跳变包 2");

    // ---- 收主机 Rekey → 派生新钥 → 回 RekeyAck（旧钥，先 ack 后切换） ----
    let (rekey_epoch, host_eph_pub, switch_at_seq) =
        recv_host_rekey(&client_sock, &mut result_rx, Instant::now() + Duration::from_secs(5))
            .expect("应收到主机 Rekey 请求");
    assert_eq!(rekey_epoch, 2, "主机发起首轮目标纪元 = 2");
    let client_eph = hermitix_crypto::IdentityKeypair::generate()
        .expect("客户端轮换临时身份");
    let keys = hermitix_transport::secure::rotation::derive_rotation_keys(
        client_ctx.session_id,
        &client_eph,
        host_eph_pub,
    )
    .expect("客户端轮换密钥派生");
    cmd_tx
        .send_rekey_ack_to_host(
            &hermitix_core::RekeyAck {
                new_pub: client_eph.public_bytes(),
                switch_at_seq,
            },
            &host_addr,
        )
        .expect("发送 RekeyAck");
    // av 域接收器切换（生产客户端同款——av 接收器在切换点随轮换新钥）。
    let grace = hermitix_crypto::KEY_ROTATION_GRACE;
    result_rx.switch_to(2, keys.av, grace);
    nack_rx.switch_to(2, keys.av, grace);
    // 输入/指令发送器**暂不切换**：③ 要用未切换的 cmd_tx 发旧钥包（宽限锚点）。

    // ---- 断言 ①（判别子 + 「主机已切换」等待点）----
    // input_tx 切新钥后发输入：主机接收器已切（被测修复）→ 新钥真解密 →
    // INPUT 权限门（仅 ADMIN，无 INPUT 位）拒 → 权限拒收 Nack。
    // 修复前：主机接收器留旧纪元 → 新钥输入判 epoch 跳变拒收 → 无 Nack → 超时红。
    input_tx.switch_to(2, keys.input, grace);
    let wire_seq = input_tx
        .send_tracked(&InputEvent::Scroll { dx: 0, dy: 0 }, &host_addr)
        .expect("发送轮换后输入");
    // R2 暂存：条目 9 修复前（粘性计数）R2 在 ① 输入包到达时就被触发、比 Nack
    // 先到——recv_input_nack 把它暂存于此（不丢弃），第 2 轮捕获直接用它；修复后
    // （完成即重置计数）R2 由 ③/② 之后的伪造跳变包触发、不会在此出现（stash 空，
    // 第 2 轮捕获走 recv_host_rekey）。
    let mut rekey_stash: Vec<hermitix_transport::secure::rekey::RekeyPayload> = Vec::new();
    let nack = recv_input_nack(
        &client_sock,
        &mut nack_rx,
        &mut result_rx,
        &mut rekey_stash,
        Instant::now() + Duration::from_secs(5),
    )
    .expect("主机应以新钥解密客户端轮换后输入并回权限拒收 Nack（修复前主机留旧钥 → 拒收 → 无回执）");
    assert_eq!(nack.seq, wire_seq as u32, "Nack 关联输入线 seq");
    assert_eq!(
        nack.code,
        hermitix_core::error_codes::PERMISSION_DENIED,
        "Nack 码 = PERMISSION_DENIED（0xA002）",
    );
    assert!(
        nack.reason.contains("权限"),
        "Nack 文案说明权限原因：{}",
        nack.reason,
    );

    // ---- 断言 ①-b（条目 8 ①）：会话内第二条权限拒收 Nack ----
    // 常驻发送器（修复后）：线 seq 递增（①=0、本条=1），客户端 SlidingWindow
    // 两条都收。旧实现每事件新建发送器（线 seq 恒 0）→ 本条与 ① 同线 seq → 被去重
    // 丢弃 → 观察不到 → 红。主机 Nack 节流 1s（① 的 Nack 已占立即位）——sleep 绕过。
    std::thread::sleep(Duration::from_millis(1100));
    let wire1b = input_tx
        .send_tracked(&InputEvent::Scroll { dx: 0, dy: 0 }, &host_addr)
        .expect("发送第二条权限拒收输入");
    let nack1b = recv_input_nack(
        &client_sock,
        &mut nack_rx,
        &mut result_rx,
        &mut rekey_stash,
        Instant::now() + Duration::from_secs(5),
    )
    .expect("会话内第二条权限拒收 Nack 也应被观察（修复前：每事件新建发送器 → 线 seq 恒 0 → 被去重丢弃）");
    assert_eq!(
        nack1b.seq,
        wire1b as u32,
        "第二条 Nack 关联输入线 seq（常驻发送器 seq 递增）"
    );
    assert_eq!(
        nack1b.code,
        hermitix_core::error_codes::PERMISSION_DENIED,
        "Nack 码 = PERMISSION_DENIED",
    );

    // ---- 断言 ③（宽限锚点，新旧皆绿）：旧纪元+旧钥指令包仍被接受 ----
    // cmd_tx 未切换（握手纪元 + 原 input 钥）：主机 cmd_rx 已切新纪元——epoch
    // 窗口（previous=1，宽限内）+ 密钥宽限（旧钥保留）→ 仍解出 → ADMIN 门 →
    // 非法索引 → Unsupported 回执（av 域新钥）客户端可解。
    cmd_tx
        .send_command(
            &HostCommand::SetCaptureMonitor { index: 9999 },
            &host_addr,
        )
        .expect("发送旧钥指令包（宽限锚点）");
    let report3 = recv_host_report(
        &client_sock,
        &mut result_rx,
        &mut nack_rx,
        Instant::now() + Duration::from_secs(5),
    )
    .expect("宽限内旧纪元+旧钥指令包应仍被主机接受并回执（epoch 窗口 + 密钥宽限）");
    assert_eq!(
        report3.outcome,
        HostCommandOutcome::Unsupported,
        "非法索引 → Unsupported 回执（不改采集配置）",
    );

    // ---- 断言 ②（av 方向判别子）：新钥指令 → av 域新钥回执客户端可解 ----
    // cmd_tx 切新钥（seq 续接，重放窗口友好）：新纪元+新 input 钥 → 主机 cmd_rx
    // 以新钥解密执行 → 回执经 cmd_result_tx（新 av 钥）→ 客户端新钥可解。
    cmd_tx.switch_to(2, keys.input, grace);
    cmd_tx
        .send_command(
            &HostCommand::SetCaptureMonitor { index: 8888 },
            &host_addr,
        )
        .expect("发送新钥指令包");
    let report2 = recv_host_report(
        &client_sock,
        &mut result_rx,
        &mut nack_rx,
        Instant::now() + Duration::from_secs(5),
    )
    .expect("主机 av 域新钥回执客户端应可解（修复前 cmd_result_tx 留旧 av 钥/旧纪元）");
    assert_eq!(
        report2.outcome,
        HostCommandOutcome::Unsupported,
        "非法索引 → Unsupported 回执",
    );

    // ---- 第 2 轮触发（条目 9 语义）：伪造 epoch 跳变包 ×2 ----
    // 轮换完成后跳变计数已重置（条目 9）——第 2 轮必须由新异常再触发：P2 只增
    // 计数（dispatch 才 classify Jump），P3 的迭代命中 should_rotate（initiated 已空）。
    // 条目 9 修复前（粘性计数）R2 在 ① 到达时已被触发并被 ① 的等待暂存——P2/P3
    // 不会再触发（initiated 在），第 2 轮捕获直接用 stash；两条路径都收敛 R2=epoch 3。
    let mut forged2_tx = SecureInputSender::shared(client_sock.clone(), client_ctx.clone());
    forged2_tx.switch_to(3, client_ctx.input_key(), Duration::from_secs(60));
    forged2_tx
        .send(&InputEvent::Scroll { dx: 0, dy: 0 }, &host_addr)
        .expect("伪造跳变包 3");
    forged2_tx
        .send(&InputEvent::Scroll { dx: 0, dy: 0 }, &host_addr)
        .expect("伪造跳变包 4");
    let (rekey2_epoch, host_eph2_pub, sas2) = match rekey_stash.pop() {
        // 条目 9 修复前：R2 在 ① 到达时已被触发并暂存。
        Some(payload) => (payload.epoch, payload.new_pub, payload.switch_at_seq),
        // 条目 9 修复后：R2 由 P2/P3 的新跳变触发。
        None => {
            let (epoch, peer_pub, sas) = recv_host_rekey(
                &client_sock,
                &mut result_rx,
                Instant::now() + Duration::from_secs(5),
            )
            .expect("应收到第 2 轮主机 Rekey 请求（P2/P3 新跳变触发）");
            (epoch, peer_pub, sas)
        }
    };
    assert_eq!(rekey2_epoch, 3, "第 2 轮目标纪元 = 活纪元 + 1 = 3");

    // ---- 条目 6（发现 g）：主机发起第 2 轮轮换——手动客户端应答 R2 ----
    // 修复前：handle_host_rekey_ack 用静态 ctx.epoch 算新纪元（1+1=2），而
    // initiated.new_epoch = cmd_result_tx.epoch()+1 = 3 → 失配拒切 → 主机留 2 /
    // 客户端 3 分歧 → R2-A 的新钥指令判跳变拒收 → 无回执 → 超时红。修复后：
    // 活纪元（receiver.epoch()=2 → Switch{3}）匹配 → 双方收敛。
    let client_eph2 = hermitix_crypto::IdentityKeypair::generate()
        .expect("客户端第 2 轮轮换临时身份");
    let keys2 = hermitix_transport::secure::rotation::derive_rotation_keys(
        client_ctx.session_id,
        &client_eph2,
        host_eph2_pub,
    )
    .expect("第 2 轮客户端密钥派生");
    cmd_tx
        .send_rekey_ack_to_host(
            &hermitix_core::RekeyAck {
                new_pub: client_eph2.public_bytes(),
                switch_at_seq: sas2,
            },
            &host_addr,
        )
        .expect("发送第 2 轮 RekeyAck");
    // 客户端切 epoch 3（av 接收器 + 输入/指令发送器）。nack_rx 也随会话切新 av 钥
    // （条目 8 修复：主机 Nack 发送器会话级常驻 + 随两侧切换列表轮换 → 轮换后的
    // Nack 用新 epoch/新钥 → 真实 nack_rx 可解——条目 6 的「全新接收器实例」
    // workaround 在此换回真实 nack_rx 观察，见 R2-B）。
    result_rx.switch_to(3, keys2.av, grace);
    nack_rx.switch_to(3, keys2.av, grace);
    input_tx.switch_to(3, keys2.input, grace);
    cmd_tx.switch_to(3, keys2.input, grace);

    // 断言 R2-A（红判别子）：新钥指令 → 主机 cmd_rx 新钥解密 → av 域新钥回执可解。
    cmd_tx
        .send_command(
            &HostCommand::SetCaptureMonitor { index: 7777 },
            &host_addr,
        )
        .expect("发送第 2 轮新钥指令");
    let report_r2 = recv_host_report(
        &client_sock,
        &mut result_rx,
        &mut nack_rx,
        Instant::now() + Duration::from_secs(5),
    )
    .expect("第 2 轮：主机应处理客户端新钥指令并回 av 域新钥回执（修复前 RekeyAck 静态纪元拒切 → epoch 3 包判跳变拒收 → 无回执）");
    assert_eq!(
        report_r2.outcome,
        HostCommandOutcome::Unsupported,
        "非法索引 → Unsupported 回执",
    );

    // 断言 R2-B（条目 8 ② + 条目 6 指定）：新钥输入 → 主机新钥真解密 → 权限拒收
    // Nack，**真实 nack_rx（已切 epoch 3/新 av 钥）可解**。条目 8 修复：主机 Nack
    // 发送器会话级常驻 + 随切换列表轮换 → R2-B 的 Nack 用新 epoch/新钥 → 真实
    // nack_rx 观察（条目 6 的「全新接收器实例」workaround 换回）。主机 Nack 节流
    // 1s（①-b 的 Nack 已占立即位）——sleep 绕过。
    std::thread::sleep(Duration::from_millis(1100));
    let wire2 = input_tx
        .send_tracked(&InputEvent::Scroll { dx: 0, dy: 0 }, &host_addr)
        .expect("发送第 2 轮输入");
    let nack2 = recv_input_nack(
        &client_sock,
        &mut nack_rx,
        &mut result_rx,
        &mut rekey_stash,
        Instant::now() + Duration::from_secs(5),
    )
    .expect("主机应以新钥真解密客户端第 2 轮新钥输入并回权限拒收 Nack（修复前：Nack 发送器每事件新建 → 旧 epoch/旧钥 → 真实 nack_rx 解不出）");
    assert_eq!(nack2.seq, wire2 as u32, "第 2 轮 Nack 关联输入线 seq");
    assert_eq!(
        nack2.code,
        hermitix_core::error_codes::PERMISSION_DENIED,
        "Nack 码 = PERMISSION_DENIED",
    );

    // ---- 条目 9（发现 h）：轮换完成后正常包不得再触发新一轮 ----
    // 粘性计数（修复前）：initiated 消费完后，下一正常包到达再触发 → 连续轮换
    // churn（R3）。修复后：轮换完成即重置跳变计数（触发侧读输入接收器的
    // epoch_jump_count）。R1/R2 已捕获（触发机制证明已 fired）；此处发一正常输入
    // 包（epoch 3 = 当前，无跳变），主机处理后 initiated 不得被重新置位。
    let _wire3 = input_tx
        .send_tracked(&InputEvent::Scroll { dx: 0, dy: 0 }, &host_addr)
        .expect("发送正常输入包（条目 9 断言用）");
    // 给主机处理时间（trigger 检查在 dispatch 之前——同一迭代）。
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !crate::runtime::initiated_rotation_present(),
        "轮换完成后正常包不得再触发新一轮（epoch_jump 计数应已重置——发现 h；修复前粘性计数 → R3 的 initiated 滞留）"
    );

    // ---- 收尾：停主机 io 循环，确认走正常路径退出 ----
    stop.store(true, Ordering::Relaxed);
    session_stop.store(true, Ordering::Relaxed);
    host_thread.join().expect("host io 线程 panic");
    let ok = res_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("host io 应回报退出结果");
    assert!(ok, "run_host_input 应在 stop 后返回 Ok");
}
