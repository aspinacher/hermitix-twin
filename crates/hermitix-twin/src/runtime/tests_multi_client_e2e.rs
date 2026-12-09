//! S4：协议 §12「只读观看者最多 4 路」的**端到端**用例（D-01 修复的最后一环 ✓）。
//!
//! 此前该能力**结构上不可达** ✓：主机单会话串行 ✓ → 接不进第 2 个客户端 ✓
//! → 上限 4 永远用不到 ✓。S3（握手与推流解耦 ✓）落地后才真正可测 ✓。
//!
//! 本文件锁死：
//! - 正例：4 路只读观看者占满后 → **第 5 路在握手阶段被拒** ✓（不进会话 ✓、
//!   不占编码资源 ✓），且拒绝带 SEC 域稳定码 ✓；
//! - 正例：控制器（带 INPUT 权限 ✓）**不受**只读路数限制 ✓（协议 §12 ✓）。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_session::{DeviceIdentity, HandshakeInitiator, PermissionBits, TrustStore};
    use std::net::UdpSocket;
    use std::time::{Duration, Instant};

    /// 隔离数据根（与 runtime/tests_iso.rs 共用同一把锁 + 同一份实现 ✓）。
    use super::super::tests_iso::TestHome;

    /// 连上一台客户端 ✓（握手成功 ✓），返回 socket 与该客户端指纹 ✓。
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

    /// 等主机的互信记录落库 ✓。
    ///
    /// 主机在握手**返回之后**才 mark_mutual ✓ → 客户端这边立刻查库可能查不到 ✓
    /// → 这里轮询等待 ✓（否则会把「记录还没落库」误判成「权限是 0」✓）。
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

    /// 把某客户端收成**只读** ✓（VIEW 位 ✓）。
    ///
    /// 必须**等主机的互信记录落库** ✓：主机在握手**返回之后**才 mark_mutual ✓ →
    /// 客户端这边立刻改权限可能跑在记录落库前 ✓ → `set_permissions` 会返回 false ✓
    ///（不假装改成功 ✓）→ 这里轮询等待 ✓ 并断言最终真的写进去了 ✓。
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

    /// 正例：4 路只读观看者占满 → 第 5 路握手即被拒 ✓（稳定码 ✓）。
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

        // 4 路只读观看者 ✓（握手成功 ✓ + 权限收成只读 ✓）。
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
        // 等主机登记完 4 个客户端 ✓（否则计数可能没到 4 ✓ → 第 5 个不会被拒 ✓）。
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

        // 第 5 路只读观看者 → 握手阶段被拒 ✓。
        //
        // 关键口径 ✓：只有**已授权且被收成只读**的设备才占只读路数 ✓
        //（协议 §12「按 VIEW 权限放行」✓）→ 第 5 个设备先在信任库里落一条
        //「只读」记录 ✓（等价于用户在设备页把「观看」开关关掉 ✓），再接入 ✓。
        // **新设备默认全位** ✓（用户口径：正常授权即可信 ✓）→ 是控制器 ✓ → 不占路数 ✓。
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
        // SessionContext 不实现 Debug ✓ → 不用 expect_err ✓（改用 match ✓）。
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

        // 反例补强：控制器（带 INPUT 权限 ✓）不受只读路数限制 ✓。
        let (_ctrl_sock, ctrl_fp) =
            connect_client(&host_addr, "控制器").unwrap_or_else(|e| panic!("控制器接入失败: {e}"));
        // 控制器的权限口径 ✓：新设备默认**全位** ✓（用户口径：正常授权即可信 ✓）
        // → 它是控制器 ✓ → 不受只读路数限制 ✓（这正是本用例的反例补强 ✓）。
        wait_for_record(&ctrl_fp);
        let bits = TrustStore::load().permissions_for_fingerprint(&ctrl_fp);
        assert!(
            bits.allows_input(),
            "新接入的控制器默认应带 INPUT 权限（默认全位 ✓），实际权限位: {}",
            bits.bits()
        );
    }
}
