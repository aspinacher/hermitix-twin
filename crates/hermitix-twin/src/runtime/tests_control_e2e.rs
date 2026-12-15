//! 测试：控制端到端（控制仲裁）。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_session::HandshakeInitiator;
    use hermitix_transport::secure::{SecureInputSender, SecureNackReceiver};
    use std::net::UdpSocket;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::super::tests_iso::TestHome;

    #[test]
    fn second_controller_input_is_rejected() {
        let _home = TestHome::new();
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
        assert_eq!(
            nack.code, 0x900F,
            "控制权拒收必须带权威码（SEC 域泛化码 0x900F ✓）"
        );

        let _ = sender_a.send(
            &hermitix_core::InputEvent::Scroll { dx: 0, dy: 0 },
            &host_addr,
        );
        std::thread::sleep(Duration::from_millis(400));
        super::super::control_arbitration::reset_control_state_for_tests();
    }
}
