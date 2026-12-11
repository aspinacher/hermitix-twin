//! R-16：§12 **ADMIN 位**接线的主机侧判定测试。
//!
//! 重构前：任何已配对客户端都能让主机**重启**或**切换采集显示器**——
//! 「可改配置、撤销设备」这类管理动作没有任何授权位，§12 的 ADMIN 位形同虚设。
//!
//! 本文件锁死：

//! 主机指令回执等待上限说明 ✓：本文件里的 `Duration::from_secs(30)` 原为 15s ✓
//! → 2026-12-12 v0.16.11 发布时**在 release.sh 的全量串行跑里偶发超时** ✗
//!（单独跑两次都过 ✓ 2.1s 就完 ✓）✓。根因：800+ 测试同进程串行 + 发布同时构建 ✓
//! → 15s 在那种负载下不够 ✗。**放宽到 30s 不掩盖真错** ✓ —— 真不回执时 30s 也等不到 ✓
//! 报的还是同一句「主机必须回执主机指令结果」✓ ✓。
//! - 正例：只读设备（仅 VIEW）发主机指令 / 显示模式请求 → 主机**拒绝执行**并说明原因；
//!   补上 ADMIN 位后同一指令不再因权限被拒（证明拒绝确实来自权限判定）；
//! - 反例：未知指纹 / 无 ADMIN 位 → 不得执行管理动作。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_crypto::IdentityKeypair;
    use hermitix_session::{PermissionBits, TrustStore};
    use hermitix_transport::secure::{
        CommandFlow, DisplayFlow, SecureCommandReceiver, SecureCommandSender,
        SecureDisplayReceiver, SecureDisplaySender,
    };
    use std::net::UdpSocket;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// 隔离数据根（与 runtime/tests_iso.rs 共用同一把锁 + 同一份实现）。
    use super::super::tests_iso::TestHome;

    /// 正例 + 反例：ADMIN 位判定（无该位 → 不得改主机配置）。
    #[test]
    fn permission_gate_denies_admin_without_admin_bit() {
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
        assert!(!gate.allows_admin(), "无 ADMIN 位 → 不得改主机配置");

        store
            .set_permissions(&fp, PermissionBits::parse("view,admin").unwrap().bits())
            .expect("设置管理权限失败");
        assert!(
            gate.refresh().allows_admin(),
            "授权变更必须立即生效（不必重连）"
        );
    }

    /// 端到端（R-16 的核心证据）：只读设备的管理类请求被拒且说明原因；
    /// 补 ADMIN 位后同一请求不再因权限被拒。
    #[test]
    fn view_only_peer_management_requests_are_rejected_until_admin_granted() {
        use super::super::tests_b::{next_ui_pin, use_free_test_port};

        let _home = TestHome::new();
        let (_port_guard, test_port) = use_free_test_port();

        // 客户端身份 + **只读授权先落库**（握手前）：主机握手后的 mark_mutual
        // 不重置权限位（R-13 保证），故管理动作从第一刻起就该被拒。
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
        host.start_host(host_tx, mk_device("r16-host"), settings, "135790", false)
            .unwrap();
        let _ = next_ui_pin(
            &host_rx,
            "主机 Pin（等待端口就绪）",
            Duration::from_secs(30),
            &mut Vec::new(),
        );

        // 客户端握手。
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
        let mut disp_tx = SecureDisplaySender::shared(sock.clone(), ctx.clone(), DisplayFlow::Mode);
        let mut disp_rx = SecureDisplayReceiver::detached(ctx.clone(), DisplayFlow::Result);

        // ① 主机指令（切采集屏）→ 必须因权限被拒并说明原因。
        cmd_tx
            .send_command(&HostCommand::SetCaptureMonitor { index: 0 }, &host_addr)
            .expect("发送主机指令失败");
        let report = wait_command_report(
            &sock,
            &mut cmd_rx,
            &mut disp_rx,
            Instant::now() + Duration::from_secs(30),
        )
        .expect("主机必须回执主机指令结果");
        assert!(
            report.detail.contains("权限"),
            "无 ADMIN 位的拒绝必须说明原因：{}",
            report.detail
        );
        // R-18：拒绝回执同时携带**稳定错误码** PERMISSION_DENIED（0xA002）。
        assert_eq!(
            report.code, 0xA002,
            "权限拒绝必须带权威码 PERMISSION_DENIED（0xA002）"
        );

        // ② 显示模式请求（改主机桌面布局）→ 同样必须因权限被拒。
        disp_tx
            .send_mode(DisplayMode::Duplicate, &host_addr)
            .expect("发送显示模式请求失败");
        let display_report = wait_display_report(
            &sock,
            &mut disp_rx,
            &mut cmd_rx,
            Instant::now() + Duration::from_secs(30),
        )
        .expect("主机必须回执显示模式结果");
        assert!(
            !display_report.applied,
            "无 ADMIN 位不得改主机显示拓扑（applied 必须为 false）"
        );
        assert!(
            display_report.detail.contains("权限"),
            "显示模式拒绝必须说明原因：{}",
            display_report.detail
        );

        // ③ 补 ADMIN 位 → 同一指令不再因**权限**被拒（证明拒绝确实来自权限判定，
        //    而不是别的失败原因）。
        TrustStore::load()
            .set_permissions(
                &client_fp,
                PermissionBits::parse("view,admin").unwrap().bits(),
            )
            .expect("授予管理权限失败");
        std::thread::sleep(Duration::from_millis(400)); // 越过闸门 TTL（250ms）
        cmd_tx
            .send_command(&HostCommand::SetCaptureMonitor { index: 0 }, &host_addr)
            .expect("发送主机指令失败");
        let report = wait_command_report(
            &sock,
            &mut cmd_rx,
            &mut disp_rx,
            Instant::now() + Duration::from_secs(30),
        )
        .expect("主机必须回执主机指令结果");
        assert!(
            !report.detail.contains("权限"),
            "授予 ADMIN 位后不得再因权限拒绝：{}",
            report.detail
        );
        // R-17：切采集屏**不得**再被当成「主机正在重启」告知客户端（假消息）。
        assert!(
            !report.detail.contains("正在重启"),
            "切屏回执不得谎报重启：{}",
            report.detail
        );
    }

    /// 读包直到拿到主机指令回执（超时返回 None）。
    fn wait_command_report(
        sock: &UdpSocket,
        cmd_rx: &mut SecureCommandReceiver,
        disp_rx: &mut SecureDisplayReceiver,
        deadline: Instant,
    ) -> Option<HostCommandReport> {
        let mut buf = [0u8; 8192];
        while Instant::now() < deadline {
            let Ok((n, _)) = sock.recv_from(&mut buf) else {
                continue;
            };
            let Some(pkt) = cmd_rx.feed_packet(&buf[..n]) else {
                let _ = disp_rx.feed_packet(&buf[..n]);
                continue;
            };
            if let Some(report) = pkt.report() {
                return Some(report.clone());
            }
            let _ = disp_rx.feed_packet(&buf[..n]);
        }
        None
    }

    /// 读包直到拿到显示模式回执（超时返回 None）。
    fn wait_display_report(
        sock: &UdpSocket,
        disp_rx: &mut SecureDisplayReceiver,
        cmd_rx: &mut SecureCommandReceiver,
        deadline: Instant,
    ) -> Option<DisplayReport> {
        let mut buf = [0u8; 8192];
        while Instant::now() < deadline {
            let Ok((n, _)) = sock.recv_from(&mut buf) else {
                continue;
            };
            let Some(pkt) = disp_rx.feed_packet(&buf[..n]) else {
                let _ = cmd_rx.feed_packet(&buf[..n]);
                continue;
            };
            if let DisplayPacket::Report(report) = pkt {
                return Some(report);
            }
            let _ = cmd_rx.feed_packet(&buf[..n]);
        }
        None
    }
}
