//! 应用目录查询 e2e（AppTile 数据链路②b）：只读设备（无 ADMIN 位）发
//! ListApps → twin 指令循环只读预门受理 → payload = apps.json 目录 JSON
//! （先 add 再查，逐字段一致）。
//!
//! 锁死：① ListApps 不要求 ADMIN 位（「只读设备仍可看画面」口径——查询
//! 无系统动作）；② 主机侧接线（io.rs 只读预门 → hostcmd::respond_list_apps
//! → 既有指令回执通道）；③ 数据根隔离（TestHome 独占 HERMITIX_DATA_DIR）。
//!
//! 与 tests_admin_permission.rs 同源（Runtime::start_host 真管线 + Cpu 捕获）。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_crypto::IdentityKeypair;
    use hermitix_session::{PermissionBits, TrustStore};
    use hermitix_transport::secure::{
        CommandFlow, DisplayFlow, SecureCommandReceiver, SecureCommandSender, SecureDisplayReceiver,
    };
    use std::net::UdpSocket;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// 隔离数据根（与 runtime/tests_iso.rs 共用同一把锁 + 同一份实现）。
    use super::super::tests_iso::TestHome;

    #[test]
    fn view_only_peer_lists_host_catalog() {
        use super::super::tests_b::{next_ui_pin, use_free_test_port};
        let _home = TestHome::new();
        let (_port_guard, test_port) = use_free_test_port();

        // 客户端身份 + 只读授权握手前落库（tests_admin_permission 同款：
        // 证明 ListApps 不被 ADMIN 门拦——只读设备也能列目录）。
        let client_key = IdentityKeypair::generate().expect("生成客户端身份失败");
        let client_pub = client_key.public_bytes();
        let client_fp = TrustStore::fingerprint(&client_pub);
        super::super::tests_b::write_identity_bytes(&client_key.secret_bytes());
        {
            let mut store = TrustStore::load();
            store
                .mark_mutual(&client_pub, "只读访客")
                .expect("预置互信记录失败");
            store
                .set_permissions(&client_fp, PermissionBits::parse("view").unwrap().bits())
                .expect("预置只读权限失败");
        }

        // 目录种子（与主机 io 循环同一数据根）：先 add 再查。
        let exe = std::env::current_dir()
            .unwrap()
            .join("game.exe")
            .to_string_lossy()
            .into_owned();
        let seeded = vec![
            hermitix_core::AppCatalog::add(
                "我的游戏",
                &exe,
                None,
                Some("Game Window".to_string()),
                None,
            )
            .expect("目录种子写入失败"),
            hermitix_core::AppCatalog::add("编辑器", &exe, None, None, None)
                .expect("目录种子写入失败"),
        ];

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
        host.start_host(
            host_tx,
            mk_device("list-apps-host"),
            settings,
            "135790",
            false,
        )
        .unwrap();
        let _ = next_ui_pin(
            &host_rx,
            "主机 Pin（等待端口就绪）",
            Duration::from_secs(30),
            &mut Vec::new(),
        );

        // 客户端握手（只读身份）。
        let sock = UdpSocket::bind("127.0.0.1:0").expect("绑定客户端 socket 失败");
        sock.set_read_timeout(Some(Duration::from_millis(300)))
            .expect("设置读超时失败");
        let host_addr = format!("127.0.0.1:{test_port}");
        let client_identity = DeviceIdentity::load_or_create().expect("加载客户端长期身份失败");
        let initiator =
            HandshakeInitiator::with_identity(client_identity, "135790").expect("发起方初始化失败");
        let ctx = initiator
            .handshake(&sock, &host_addr, "只读访客")
            .expect("握手失败");
        let sock = Arc::new(sock);

        let mut cmd_tx =
            SecureCommandSender::shared(sock.clone(), ctx.clone(), CommandFlow::Command);
        let mut cmd_rx = SecureCommandReceiver::detached(ctx.clone(), CommandFlow::Result);
        let mut disp_rx = SecureDisplayReceiver::detached(ctx.clone(), DisplayFlow::Result);

        cmd_tx
            .send_command(&hermitix_core::HostCommand::ListApps, &host_addr)
            .expect("发送 ListApps 失败");

        // 等回执（会话建立时主机的 DisplayResult 初始报告由 disp_rx 消费丢弃）。
        let report = {
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut buf = [0u8; 8192];
            let mut got = None;
            while Instant::now() < deadline && got.is_none() {
                let Ok((n, _)) = sock.recv_from(&mut buf) else {
                    continue;
                };
                let Some(pkt) = cmd_rx.feed_packet(&buf[..n]) else {
                    let _ = disp_rx.feed_packet(&buf[..n]);
                    continue;
                };
                if let Some(r) = pkt.report() {
                    got = Some(r.clone());
                }
            }
            got.expect("主机必须回执 ListApps 结果")
        };
        assert_eq!(
            report.outcome,
            hermitix_core::HostCommandOutcome::Accepted,
            "只读设备（无 ADMIN 位）的目录查询必须受理：{}",
            report.detail,
        );
        let payload = report.payload.expect("Accepted 回执必须带 payload");
        let got: Vec<hermitix_core::AppEntry> =
            serde_json::from_str(&payload).expect("payload 必须是合法 JSON");
        assert_eq!(got, seeded, "回传目录必须与种子逐字段一致");
    }
}
