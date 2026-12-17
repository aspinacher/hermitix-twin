//! 应用窗口采集目标切换 e2e（AppTile 数据链路②c）：带 ADMIN 位设备发
//! CaptureTarget → twin 指令循环（ADMIN 门后）受理 → 回执 payload = 目标 echo；
//! desktop → 主机采集源状态回读（回桌面 = 非窗口态）。
//!
//! 锁死：① CaptureTarget 走 ADMIN 门（与 SetCaptureMonitor 同类——采集源是
//! 主机全局状态，切换影响所有观看端）；② 主机侧接线（io.rs ADMIN 门后 →
//! hostcmd::respond_capture_target → 既有指令回执通道）；③ 数据根隔离
//! （TestHome 独占 HERMITIX_DATA_DIR）。
//!
//! 与 tests_list_apps.rs 同源（Runtime::start_host 真管线 + Cpu 捕获）。
//! 「目录有条目但应用未运行」的拒收由 hostcmd 单测覆盖（不依赖窗口时序，
//! e2e 只跑确定性分支：desktop 受理 + 不存在 id 拒收）。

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
    fn admin_peer_switches_capture_target_and_reads_back_state() {
        use super::super::tests_b::{next_ui_pin, use_free_test_port};
        let _home = TestHome::new();
        let (_port_guard, test_port) = use_free_test_port();

        // 客户端身份 + view,admin 授权（CaptureTarget 须过 ADMIN 门——
        // 采集源是主机全局状态，与 SetCaptureMonitor 同类动作）。
        let client_key = IdentityKeypair::generate().expect("生成客户端身份失败");
        let client_pub = client_key.public_bytes();
        let client_fp = TrustStore::fingerprint(&client_pub);
        super::super::tests_b::write_identity_bytes(&client_key.secret_bytes());
        {
            let mut store = TrustStore::load();
            store
                .mark_mutual(&client_pub, "管理访客")
                .expect("预置互信记录失败");
            store
                .set_permissions(
                    &client_fp,
                    PermissionBits::parse("view,admin").unwrap().bits(),
                )
                .expect("预置管理权限失败");
        }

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
            mk_device("capture-target-host"),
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

        // 客户端握手（管理身份）。
        let sock = UdpSocket::bind("127.0.0.1:0").expect("绑定客户端 socket 失败");
        sock.set_read_timeout(Some(Duration::from_millis(300)))
            .expect("设置读超时失败");
        let host_addr = format!("127.0.0.1:{test_port}");
        let client_identity = DeviceIdentity::load_or_create().expect("加载客户端长期身份失败");
        let initiator =
            HandshakeInitiator::with_identity(client_identity, "135790").expect("发起方初始化失败");
        let ctx = initiator
            .handshake(&sock, &host_addr, "管理访客")
            .expect("握手失败");
        let sock = Arc::new(sock);

        let mut cmd_tx =
            SecureCommandSender::shared(sock.clone(), ctx.clone(), CommandFlow::Command);
        let mut cmd_rx = SecureCommandReceiver::detached(ctx.clone(), CommandFlow::Result);
        let mut disp_rx = SecureDisplayReceiver::detached(ctx.clone(), DisplayFlow::Result);

        // 收一发指令回执（会话建立时的 DisplayResult 初始报告由 disp_rx 消费丢弃）。
        let mut buf = [0u8; 8192];
        let mut expect_report = |deadline: Instant| {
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
            got
        };

        // ① desktop：受理 + payload echo + 采集源状态回读（回桌面 = 非窗口态）。
        cmd_tx
            .send_command(
                &hermitix_core::HostCommand::CaptureTarget {
                    app_id: hermitix_core::CAPTURE_TARGET_DESKTOP.into(),
                },
                &host_addr,
            )
            .expect("发送 CaptureTarget(desktop) 失败");
        let report = expect_report(Instant::now() + Duration::from_secs(30))
            .expect("主机必须回执 CaptureTarget(desktop) 结果");
        assert_eq!(
            report.outcome,
            hermitix_core::HostCommandOutcome::Accepted,
            "desktop 切换必须受理：{}",
            report.detail,
        );
        let payload = report.payload.expect("Accepted 回执必须带 payload echo");
        let v: serde_json::Value = serde_json::from_str(&payload).expect("echo 必须是合法 JSON");
        assert_eq!(
            v["app_id"],
            serde_json::json!(hermitix_core::CAPTURE_TARGET_DESKTOP)
        );
        assert!(
            !crate::window_capture::capture_target_is_window(),
            "desktop 受理后采集源状态必须为桌面（非窗口）",
        );

        // ② 不存在的 app_id：拒收 + SES 域码（客户端 start_app 据此归 Protocol）。
        cmd_tx
            .send_command(
                &hermitix_core::HostCommand::CaptureTarget {
                    app_id: "app-999".into(),
                },
                &host_addr,
            )
            .expect("发送 CaptureTarget(app-999) 失败");
        let report = expect_report(Instant::now() + Duration::from_secs(30))
            .expect("主机必须回执 CaptureTarget(app-999) 结果");
        assert_eq!(
            report.outcome,
            hermitix_core::HostCommandOutcome::Unsupported
        );
        assert_eq!(
            report.code,
            hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES),
            "拒收码必须落协议域：0x{:04X}",
            report.code,
        );
        assert!(
            report.detail.contains("app-999"),
            "文案须含 id：{}",
            report.detail,
        );
        // ②c 路由契约：拒收也带 payload echo（客户端分发线程据此分流进
        // start_app 待取槽；无 payload 的拒收会被丢弃 → 客户端空等到超时）。
        let payload = report.payload.expect("拒收回执必须带 payload echo");
        let v: serde_json::Value = serde_json::from_str(&payload).expect("echo 必须是合法 JSON");
        assert_eq!(v["app_id"], serde_json::json!("app-999"));
        assert!(
            !crate::window_capture::capture_target_is_window(),
            "拒收不得改动采集源状态",
        );
    }
}
