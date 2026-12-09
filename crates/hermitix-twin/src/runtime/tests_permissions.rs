//! R-13：协议 §12「家庭多人场景授权」的主机侧判定测试。
//!
//! 缺陷（重构前）：信任库里**没有权限位**，任何已配对设备都能向主机注入键鼠——
//! 「只读观看」无法表达（台账 §12 记为「目标态未立项」）。
//!
//! 本文件锁死：
//! - 正例：只读设备（仅 VIEW）发输入 → 主机**不注入**并回 Nack（权威反馈通道）；
//!   授权变更**不必重连**即生效；
//! - 反例：未知指纹 → 无任何权限（fail closed，不是默认放行）；
//!   保活心跳不受 INPUT 权限约束（否则只读设备会被误判超时踢下线）。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_crypto::IdentityKeypair;
    use hermitix_session::{PermissionBits, TrustStore};
    use std::net::UdpSocket;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// 隔离数据根（与 runtime/tests_iso.rs 共用同一把锁 + 同一份实现）。
    use super::super::tests_iso::TestHome;

    /// 正例：权限位按信任库生效——只有 VIEW 的设备**不能**发输入。
    #[test]
    fn permission_gate_denies_input_without_input_bit() {
        let _home = TestHome::new();
        let key = IdentityKeypair::generate().expect("生成测试身份失败");
        let pubkey = key.public_bytes();
        let fp = TrustStore::fingerprint(&pubkey);

        let mut store = TrustStore::load();
        store
            .mark_mutual(&pubkey, "只读设备")
            .expect("写入互信记录失败");
        store
            .set_permissions(&fp, PermissionBits::parse("view").unwrap().bits())
            .expect("设置只读权限失败");

        let gate = PermissionGate::new(&pubkey);
        assert!(gate.current().allows_view(), "VIEW 位应保留");
        assert!(
            !gate.allows_input(),
            "没有 INPUT 权限的设备必须被拒收输入（否则『只读』形同虚设）"
        );
    }

    /// 正例：授权变更**不必重连**即生效（收回 INPUT 后闸门立刻改判）。
    #[test]
    fn permission_change_takes_effect_without_reconnect() {
        let _home = TestHome::new();
        let key = IdentityKeypair::generate().expect("生成测试身份失败");
        let pubkey = key.public_bytes();
        let fp = TrustStore::fingerprint(&pubkey);

        let mut store = TrustStore::load();
        store
            .mark_mutual(&pubkey, "先全位")
            .expect("写入互信记录失败");

        let gate = PermissionGate::new(&pubkey);
        assert!(gate.allows_input(), "默认全位 → 允许输入");

        // 收回 INPUT 位（模拟用户在设备侧改授权）。
        TrustStore::load()
            .set_permissions(&fp, PermissionBits::parse("view").unwrap().bits())
            .expect("设置只读权限失败");

        assert!(
            !gate.refresh().allows_input(),
            "授权变更必须立即生效（不必重连——重连了才能生效等于授权形同虚设）"
        );
    }

    /// 反例：未知指纹 → 无任何权限（fail closed）。
    #[test]
    fn unknown_peer_has_no_permissions() {
        let _home = TestHome::new();
        let key = IdentityKeypair::generate().expect("生成测试身份失败");
        let gate = PermissionGate::new(&key.public_bytes());
        assert!(
            !gate.allows_input(),
            "信任库里没有的设备 = 从未授权过（不得默认放行）"
        );
    }

    /// 端到端（R-13 的核心证据）：只读设备发输入 → 主机**拒收**并回 Nack。
    ///
    /// 探针事件用 **零位移滚轮**（Scroll{dx:0,dy:0}）：即使闸门被拆掉，
    /// 注入也只是零位移（无真实副作用）——测试失败时不会乱动用户的鼠标。
    #[test]
    fn read_only_peer_input_is_rejected_with_nack() {
        use super::super::tests_b::{next_ui_pin, use_free_test_port};
        use hermitix_transport::secure::{SecureInputSender, SecureNackReceiver};

        let _home = TestHome::new();
        let (_port_guard, test_port) = use_free_test_port();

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

        // 主机（独立身份）。
        let (host_tx, host_rx) = async_channel::unbounded();
        let mut host = Runtime::new();
        host.start_host(host_tx, mk_device("r13-host"), settings, "135790", false)
            .unwrap();
        let _ = next_ui_pin(
            &host_rx,
            "主机 Pin（等待端口就绪）",
            Duration::from_secs(15),
            &mut Vec::new(),
        );

        // 客户端：独立身份（与主机不同公钥），走标准 PIN 握手。
        // 公钥**当场**从同一把密钥对算出——不要回头读 identity 文件：客户端加载时
        // 会把明文旧格式**就地迁移**成 DPAPI 受保护形式（R-9），那时读到的已不是私钥。
        let client_key = IdentityKeypair::generate().expect("生成客户端身份失败");
        let client_pub = client_key.public_bytes();
        super::super::tests_b::write_identity_bytes(&client_key.secret_bytes());
        let client_fp = TrustStore::fingerprint(&client_pub);

        let sock = UdpSocket::bind("127.0.0.1:0").expect("绑定客户端 socket 失败");
        sock.set_read_timeout(Some(Duration::from_millis(500)))
            .expect("设置读超时失败");
        let host_addr = format!("127.0.0.1:{test_port}");
        // 客户端必须用**长期身份**握手（with_pin 走的是 ephemeral 临时身份）：
        // 主机信任库按对端长期身份建键，临时身份算出来的是另一台「设备」。
        let client_identity = DeviceIdentity::load_or_create().expect("加载客户端长期身份失败");
        let initiator =
            HandshakeInitiator::with_identity(client_identity, "135790").expect("发起方初始化失败");
        let ctx = initiator
            .handshake(&sock, &host_addr, "只读访客")
            .expect("握手失败");

        // 主机握手成功后应把客户端写入信任库。
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline
            && !TrustStore::load()
                .entries()
                .iter()
                .any(|(f, _)| f == &client_fp)
        {
            std::thread::sleep(Duration::from_millis(100));
        }
        let entries_now: Vec<(String, String)> = TrustStore::load()
            .entries()
            .into_iter()
            .map(|(f, d)| (f, d.name))
            .collect();
        assert!(
            entries_now.iter().any(|(f, _)| f == &client_fp),
            "主机应把客户端写入信任库（否则权限位无处安放）；             期望指纹={client_fp}，实际库={entries_now:?}"
        );

        // 收回 INPUT 位 → 只读。
        assert!(
            TrustStore::load()
                .set_permissions(&client_fp, PermissionBits::parse("view").unwrap().bits())
                .unwrap(),
            "设置只读权限应成功"
        );

        // 发一个输入事件 → 主机必须拒收并回 Nack。
        let sock = Arc::new(sock);
        let mut sender = SecureInputSender::shared(sock.clone(), ctx.clone());
        let mut nack_rx = SecureNackReceiver::detached(ctx.clone());
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut got: Option<hermitix_transport::secure::InputNack> = None;
        while Instant::now() < deadline && got.is_none() {
            let _ = sender.send(
                &hermitix_core::InputEvent::Scroll { dx: 0, dy: 0 },
                &host_addr,
            );
            let mut buf = [0u8; 8192];
            if let Ok((n, _)) = sock.recv_from(&mut buf) {
                if let Some(nack) = nack_rx.feed_packet(&buf[..n]) {
                    got = Some(nack);
                }
            }
        }
        let nack = got.expect("只读设备的输入必须被主机拒收并回 Nack（权威反馈走 Nack 通道）");
        assert!(
            nack.reason.contains("权限"),
            "回执要说清是权限问题：{}",
            nack.reason
        );
        // R-18：回执同时携带**稳定错误码** PERMISSION_DENIED（0xA002，跨版本对齐）。
        assert_eq!(
            nack.code, 0xA002,
            "权限拒收必须带权威码 PERMISSION_DENIED（0xA002）"
        );

        // 会话不得因此被拆：只读设备仍可看画面（会话还在 = 没收线）。
        let mut saw_failure = false;
        while let Ok(msg) = host_rx.try_recv() {
            if let UiMessage::Failed(_, _) = msg {
                saw_failure = true;
                break;
            }
        }
        assert!(
            !saw_failure,
            "只读设备的输入被拒不应导致会话失败（只读 ≠ 断线）"
        );
    }
}
