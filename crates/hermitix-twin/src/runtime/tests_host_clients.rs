//! R-14：主机侧「已连接客户端」可见性（谁能看本机 + 一键撤销入口的数据源）。
//!
//! 重构前：主机只能靠状态行那句「已连接 xx」知道有人在看，**看不到是谁**、
//! 也无法在设备页定位到「正在连着的那台」——撤销入口（机制 R-11 已就位）没有落点。
//!
//! 本文件锁死：
//! - 正例：客户端连上 → 主机 UI 收到「已连接客户端」快照（指纹 + 名称）；
//!   登记表登记/注销/快照语义正确（注销后为空）；
//! - 反例：未知指纹不得被当成已连接；注销未登记的指纹返回 false（不假装删成功）。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_crypto::IdentityKeypair;
    use hermitix_session::TrustStore;
    use std::net::UdpSocket;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// 隔离数据根（与 runtime/tests_iso.rs 共用同一把锁 + 同一份实现）。
    use super::super::tests_iso::TestHome;

    fn client_info(fp: &str, name: &str) -> HostClientInfo {
        HostClientInfo {
            fingerprint: fp.into(),
            name: name.into(),
            addr: "192.168.1.9:48010".into(),
        }
    }

    /// 正例（R-27 / 协议 §12）：只读观看者满 4 路 → 第 5 个被拒；控制器不受限。
    #[test]
    fn viewer_cap_rejects_fifth_viewer_but_allows_controller() {
        let _home = TestHome::new();
        let clients: HostClients = Arc::new(Mutex::new(Default::default()));

        // 造 4 个**只读**观看者（权限只留 VIEW）并登记为已连接。
        for i in 0..MAX_VIEWERS {
            let key = IdentityKeypair::generate().expect("生成测试身份失败");
            let pk = key.public_bytes();
            let fp = TrustStore::fingerprint(&pk);
            let mut store = TrustStore::load();
            store
                .mark_mutual(&pk, &format!("观看者{i}"))
                .expect("落互信记录失败");
            store.set_permissions(&fp, 0x01).expect("设置权限失败");
            host_clients_register(&clients, client_info(&fp, &format!("观看者{i}")));
        }

        let gate = viewer_cap_gate(clients.clone());

        // 第 5 个只读观看者 → 被拒（协议 §12：只读最多 4 路）。
        let fifth = IdentityKeypair::generate().expect("生成测试身份失败");
        let fifth_pk = fifth.public_bytes();
        let fifth_fp = TrustStore::fingerprint(&fifth_pk);
        let mut store = TrustStore::load();
        store
            .mark_mutual(&fifth_pk, "第 5 个观看者")
            .expect("落互信记录失败");
        store
            .set_permissions(&fifth_fp, 0x01)
            .expect("设置权限失败");
        let rejected = gate(&fifth_pk);
        assert!(rejected.is_some(), "第 5 个只读观看者必须被拒");
        assert_eq!(
            rejected.map(|(code, _)| code),
            Some(hermitix_core::error_codes::generic(
                hermitix_core::error_codes::DOMAIN_SEC
            )),
            "拒绝必须带 SEC 域稳定错误码"
        );

        // 控制器（VIEW|INPUT）→ 不受只读路数限制。
        let ctrl = IdentityKeypair::generate().expect("生成测试身份失败");
        let ctrl_pk = ctrl.public_bytes();
        let ctrl_fp = TrustStore::fingerprint(&ctrl_pk);
        let mut store = TrustStore::load();
        store
            .mark_mutual(&ctrl_pk, "控制器")
            .expect("落互信记录失败");
        store.set_permissions(&ctrl_fp, 0x03).expect("设置权限失败");
        assert!(gate(&ctrl_pk).is_none(), "控制器不受只读路数限制");
    }

    /// 正例：登记表语义（登记 → 快照 → 注销 → 空）。
    #[test]
    fn host_clients_registry_tracks_connect_and_disconnect() {
        let clients: HostClients = Arc::new(Mutex::new(Default::default()));
        assert!(host_clients_snapshot(&clients).is_empty(), "初始为空");

        host_clients_register(&clients, client_info("fp-a", "甲设备"));
        host_clients_register(&clients, client_info("fp-b", "乙设备"));
        let snap = host_clients_snapshot(&clients);
        assert_eq!(snap.len(), 2, "两台客户端都应登记");
        // 快照按名称 + 指纹稳定排序（UI 整表替换，不依赖顺序）。
        assert_eq!(snap[0].name, "乙设备");
        assert_eq!(snap[1].name, "甲设备");

        assert!(
            host_clients_unregister(&clients, "fp-a"),
            "注销已登记的指纹应返回 true"
        );
        assert!(
            !host_clients_unregister(&clients, "fp-a"),
            "注销未登记的指纹必须返回 false（不假装删成功）"
        );
        let snap = host_clients_snapshot(&clients);
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].fingerprint, "fp-b");
    }

    /// 反例：指纹不同的同名设备不得混淆（名称可仿冒，判定只认指纹）。
    #[test]
    fn same_name_different_fingerprint_stays_separate() {
        let clients: HostClients = Arc::new(Mutex::new(Default::default()));
        host_clients_register(&clients, client_info("fp-a", "客厅主机"));
        host_clients_register(&clients, client_info("fp-b", "客厅主机"));
        assert_eq!(
            host_clients_snapshot(&clients).len(),
            2,
            "同名不同指纹是两台设备"
        );
        host_clients_unregister(&clients, "fp-a");
        let snap = host_clients_snapshot(&clients);
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].fingerprint, "fp-b", "只注销了 fp-a");
    }

    /// 端到端（R-14 的核心证据）：客户端连上 → 主机 UI 收到「已连接客户端」快照。
    #[test]
    fn host_publishes_connected_client_to_ui() {
        use super::super::tests_b::{next_ui_pin, use_free_test_port};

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

        let (host_tx, host_rx) = async_channel::unbounded();
        let mut host = Runtime::new();
        host.start_host(host_tx, mk_device("r14-host"), settings, "135790", false)
            .unwrap();
        let _ = next_ui_pin(
            &host_rx,
            "主机 Pin（等待端口就绪）",
            Duration::from_secs(15),
            &mut Vec::new(),
        );

        // 客户端：独立长期身份（与主机不同公钥），标准 PIN 握手。
        // 指纹必须由**同一把**密钥对算出——写文件与算指纹用两把钥匙就对不上。
        let client_key = IdentityKeypair::generate().expect("生成客户端身份失败");
        let client_fp = TrustStore::fingerprint(&client_key.public_bytes());
        super::super::tests_b::write_identity_bytes(&client_key.secret_bytes());

        let sock = UdpSocket::bind("127.0.0.1:0").expect("绑定客户端 socket 失败");
        sock.set_read_timeout(Some(Duration::from_millis(500)))
            .expect("设置读超时失败");
        let host_addr = format!("127.0.0.1:{test_port}");
        let client_identity = DeviceIdentity::load_or_create().expect("加载客户端长期身份失败");
        let initiator =
            HandshakeInitiator::with_identity(client_identity, "135790").expect("发起方初始化失败");
        let _ctx = initiator
            .handshake(&sock, &host_addr, "客厅平板")
            .expect("握手失败");

        // 主机应把「谁在看」发布给 UI（指纹 = 信任库键）。
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut seen: Option<HostClientInfo> = None;
        while Instant::now() < deadline && seen.is_none() {
            while let Ok(msg) = host_rx.try_recv() {
                if let UiMessage::HostClients(list) = msg {
                    if let Some(info) = list.iter().find(|c| c.fingerprint == client_fp) {
                        seen = Some(info.clone());
                        break;
                    }
                }
            }
            if seen.is_none() {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let info = seen.expect("主机必须把已连接客户端发布给 UI（否则设备页看不到谁在看）");
        assert_eq!(info.fingerprint, client_fp, "按指纹定位（名称可仿冒）");
        assert_eq!(info.name, "客厅平板", "名称用于展示");
    }
}
