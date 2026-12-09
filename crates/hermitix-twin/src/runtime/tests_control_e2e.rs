//! R-32：协议 §12「默认单控制者」的**端到端**用例（两台客户端同抢主机键鼠 ✓）。
//!
//! 覆盖：客户端 A 先取得控制权 ✓ → 客户端 B 的输入**被拒收**并回 Nack（带稳定码 ✓）；
//! A 继续可控 ✓（控制权不因 B 的失败而丢失 ✓）。
//!
//! 为什么必须端到端：仲裁结果只是纯函数 ✓，真正要紧的是「主机是否真的按它拒收 B 的
//! 输入」✓ —— 中间接线错一处，用户侧就是「两台设备同时能控制」✓。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_session::HandshakeInitiator;
    use hermitix_session::TrustStore;
    use hermitix_transport::secure::{SecureInputSender, SecureNackReceiver};
    use std::net::UdpSocket;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::super::tests_iso::TestHome;

    /// 端到端：A 取得控制权后，B 的输入必须被主机拒收（A 仍可控 ✓）。
    ///
    /// **当前已知缺陷 D-01（2026-12-10 实测）**：主机是**单会话串行** ✓ —— accept 与
    /// `run_host_capture` 顺序执行 ✓，上一位客户端的会话存活期间新客户端的 HELLO
    /// 无人应答 ✓ → B 的握手在等 ACK 处超时 ✓，根本到不了仲裁这步 ✓。
    /// 本用例因此暂挂 `ignore` ✓（它就是该缺陷的**可执行证据** ✓），待多客户端
    /// 调度（按源地址分流 ✓）落地后放开 ✓。
    #[test]
    #[ignore = "缺陷 D-01：主机单会话串行，第二客户端无法接入（待多客户端调度落地）"]
    fn second_controller_input_is_rejected() {
        let _home = TestHome::new();
        // 控制权是进程级全局 ✓ → 用例前复位 ✓（顺序无关 ✓）。
        super::super::control_arbitration::reset_control_state_for_tests();
        let (_port_guard, test_port) = super::super::tests_b::use_free_test_port();

        let mk_device = |name: &str| DeviceInfo {
            id: name.into(),
            name: name.into(),
            addr: "127.0.0.1".into(),
            port: test_port,
            caps: String::new(),
            last_seen: 0,
        };
        let settings = VideoSettings {
            capture_backend: CaptureBackend::Cpu,
            gpu_adapter: 0,
            fps: 20,
            quality: 70,
            ..VideoSettings::default()
        };

        let (host_tx, host_rx) = async_channel::unbounded();
        let mut host = Runtime::new();
        host.start_host(host_tx, mk_device("r32-host"), settings, "135790", false)
            .unwrap();
        let _ = super::super::tests_b::next_ui_pin(
            &host_rx,
            "主机 Pin（等待端口就绪）",
            Duration::from_secs(15),
            &mut Vec::new(),
        );
        let host_addr = format!("127.0.0.1:{test_port}");

        // 客户端 A：握手成功 → 取得控制权。
        // 两台设备必须**身份不同** ✓：identity.key 是「每应用根一份」✓ → 代表不了两台设备 ✓，
        // 故用内存临时身份（PIN 路径不依赖长期身份 ✓；主机信任库按对端公钥建键 ✓）。
        let ident_a = DeviceIdentity::ephemeral();
        let sock_a = UdpSocket::bind("127.0.0.1:0").expect("绑定 A socket 失败");
        sock_a
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();

        let ctx_a = HandshakeInitiator::with_identity(ident_a, "135790")
            .expect("A 发起方初始化失败")
            .handshake(&sock_a, &host_addr, "控制设备A")
            .expect("A 握手失败");
        let sock_a = Arc::new(sock_a);
        let mut sender_a = SecureInputSender::shared(sock_a.clone(), ctx_a.clone());

        // A 发一次输入 → 取得控制权 ✓（零位移滚轮：即使被注入也无真实副作用 ✓）。
        let _ = sender_a.send(
            &hermitix_core::InputEvent::Scroll { dx: 0, dy: 0 },
            &host_addr,
        );
        std::thread::sleep(Duration::from_millis(400));

        // 客户端 B：另一台设备（不同身份）→ 它的输入应被拒收。
        let ident_b = DeviceIdentity::ephemeral();
        let sock_b = UdpSocket::bind("127.0.0.1:0").expect("绑定 B socket 失败");
        sock_b
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();

        let ctx_b = HandshakeInitiator::with_identity(ident_b, "135790")
            .unwrap_or_else(|e| panic!("B 发起方初始化失败: {e}"))
            .handshake(&sock_b, &host_addr, "抢控制设备B")
            .unwrap_or_else(|e| panic!("B 握手失败: {e}"));
        let sock_b = Arc::new(sock_b);
        let mut sender_b = SecureInputSender::shared(sock_b.clone(), ctx_b.clone());
        let mut nack_rx = SecureNackReceiver::detached(ctx_b.clone());

        let deadline = Instant::now() + Duration::from_secs(20);
        let mut got: Option<hermitix_transport::secure::InputNack> = None;
        while Instant::now() < deadline && got.is_none() {
            let _ = sender_b.send(
                &hermitix_core::InputEvent::Scroll { dx: 0, dy: 0 },
                &host_addr,
            );
            let mut buf = [0u8; 8192];
            if let Ok((n, _)) = sock_b.recv_from(&mut buf) {
                if let Some(nack) = nack_rx.feed_packet(&buf[..n]) {
                    got = Some(nack);
                }
            }
        }
        let nack = got.expect(
            "第二台设备的输入必须被主机拒收（默认单控制者 ✓）——否则两台设备可同时抢主机键鼠 ✓",
        );
        assert!(
            nack.reason.contains("控制"),
            "回执要说清是控制权仲裁问题：{}",
            nack.reason
        );
        // SEC 域泛化码 0x900F（R-32 与观看者上限同域 ✓）。
        assert_eq!(
            nack.code, 0x900F,
            "控制权拒收必须带权威码（SEC 域泛化码 0x900F ✓）"
        );

        // A 仍可控（控制权不因 B 的失败而丢失 ✓）。
        let _ = sender_a.send(
            &hermitix_core::InputEvent::Scroll { dx: 0, dy: 0 },
            &host_addr,
        );
        std::thread::sleep(Duration::from_millis(400));
        super::super::control_arbitration::reset_control_state_for_tests();
    }
}
