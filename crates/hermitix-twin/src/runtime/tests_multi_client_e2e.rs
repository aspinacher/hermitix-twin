//!
//! 本文件锁死：

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_session::{DeviceIdentity, HandshakeInitiator, PermissionBits, TrustStore};
    use std::net::UdpSocket;
    use std::time::{Duration, Instant};

    use super::super::tests_iso::TestHome;

    fn connect_client(
        host_addr: &str,
        name: &str,
    ) -> std::result::Result<(UdpSocket, String), String> {
        let sock = UdpSocket::bind("127.0.0.1:0").expect("绑定客户端 socket 失败");
        sock.set_read_timeout(Some(Duration::from_secs(3)))
            .expect("设置读超时失败");
        let ident = DeviceIdentity::ephemeral();
        let pubkey = ident.public_bytes();
        let fp = TrustStore::fingerprint(&pubkey);
        let initiator = HandshakeInitiator::with_identity(ident, "135790")
            .map_err(|e| format!("发起方初始化失败: {e}"))?;
        initiator
            .handshake(&sock, host_addr, name)
            .map_err(|e| format!("握手失败: {e}"))?;
        Ok((sock, fp))
    }

    fn wait_for_record(fingerprint: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if TrustStore::load().has_record_by_fingerprint(fingerprint) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "互信记录迟迟未落库（{fingerprint}）——测试前置未满足 ✓"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn set_view_only(fingerprint: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if TrustStore::load()
                .set_permissions(fingerprint, PermissionBits::VIEW)
                .expect("设置只读权限失败")
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "互信记录迟迟未落库（{fingerprint}）——测试前置未满足 ✓"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn fifth_readonly_viewer_is_rejected_at_handshake() {
        let _home = TestHome::new();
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
        host.start_host(host_tx, mk_device("s4-host"), settings, "135790", false)
            .unwrap();
        let _ = super::super::tests_b::next_ui_pin(
            &host_rx,
            "主机 Pin（等待端口就绪）",
            Duration::from_secs(15),
            &mut Vec::new(),
        );
        let host_addr = format!("127.0.0.1:{test_port}");

        let mut clients = Vec::new();
        for i in 0..MAX_VIEWERS {
            let (_sock, fp) =
                connect_client(&host_addr, &format!("观看者{i}")).unwrap_or_else(|e| {
                    let mut msgs = Vec::new();
                    while let Ok(msg) = host_rx.try_recv() {
                        let line = match &msg {
                            UiMessage::Error(e) => format!("Error: {e}"),
                            UiMessage::Status(s) => format!("Status: {s}"),
                            _ => String::from("…"),
                        };
                        msgs.push(line);
                    }
                    panic!(
                        "第 {i} 个观看者接入失败: {e}｜主机消息: {}",
                        msgs.join(" | ")
                    );
                });
            set_view_only(&fp);
            clients.push(_sock);
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut registered = 0usize;
        while Instant::now() < deadline {
            while let Ok(msg) = host_rx.try_recv() {
                if let UiMessage::HostClients(list) = msg {
                    registered = list.len();
                }
            }
            if registered >= MAX_VIEWERS {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(
            registered, MAX_VIEWERS,
            "主机应登记 4 个已连接客户端（否则上限判定无意义 ✓）"
        );

        //
        let ident_fifth = DeviceIdentity::ephemeral();
        let fifth_pub = ident_fifth.public_bytes();
        let fifth_fp = TrustStore::fingerprint(&fifth_pub);
        let mut store = TrustStore::load();
        store
            .mark_mutual(&fifth_pub, "第5个观看者")
            .expect("预置第 5 个只读设备失败");
        store
            .set_permissions(&fifth_fp, PermissionBits::VIEW)
            .expect("设置第 5 个只读权限失败");
        let sock = UdpSocket::bind("127.0.0.1:0").expect("绑定第 5 个 socket 失败");
        sock.set_read_timeout(Some(Duration::from_secs(3)))
            .expect("设置读超时失败");
        let ident = ident_fifth;
        let initiator =
            HandshakeInitiator::with_identity(ident, "135790").expect("第 5 个发起方初始化失败");
        let err = match initiator.handshake(&sock, &host_addr, "第5个观看者") {
            Ok(_) => panic!("第 5 路只读观看者必须被拒（协议 §12：只读最多 4 路 ✓）"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains(&format!(
                "{:04X}",
                hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SEC)
            )),
            "拒绝必须带 SEC 域稳定码（0x900F ✓），实际: {msg}"
        );

        let (_ctrl_sock, ctrl_fp) =
            connect_client(&host_addr, "控制器").unwrap_or_else(|e| panic!("控制器接入失败: {e}"));
        wait_for_record(&ctrl_fp);
        let bits = TrustStore::load().permissions_for_fingerprint(&ctrl_fp);
        assert!(
            bits.allows_input(),
            "新接入的控制器默认应带 INPUT 权限（默认全位 ✓），实际权限位: {}",
            bits.bits()
        );
    }
}
