//! S5 前置验证：**两台客户端同时接入**时，双方都应收到画面帧 ✓。
//!
//! 为什么要这条用例 ✓：D-01 修复后主机支持多客户端 ✓ → 但此前**没有任何用例**
//! 验证过「第二个客户端能收到帧」✓ —— 只验证过握手与输入仲裁 ✓。
//! 多路推流的资源方案（共享采集/编码 ✓）必须建立在「多路确实都在推流」这一事实 ✓
//! 之上 ✓ —— 否则会把「第二路根本没画面」误当成性能问题 ✓。
//!
//! 判据 ✓：两个客户端各自在 **10 秒内**收到至少一个可解密的视频帧 ✓
//!（帧用各自会话密钥加密 ✓ → 必须用各自的 ctx 解 ✓）。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_session::{DeviceIdentity, HandshakeInitiator};
    use hermitix_transport::secure::SecureFrameReceiver;
    use std::net::UdpSocket;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// 隔离数据根 ✓。
    use super::super::tests_iso::TestHome;

    /// 等这个客户端收到第一帧 ✓（返回帧号 ✓）。
    fn wait_first_frame(
        sock: &Arc<UdpSocket>,
        rx: &mut SecureFrameReceiver,
        deadline: Instant,
    ) -> Option<u64> {
        let mut buf = [0u8; 8192];
        while Instant::now() < deadline {
            if let Ok((n, _)) = sock.recv_from(&mut buf) {
                if let Some((seq, _payload)) = rx.feed_packet(&buf[..n]) {
                    return Some(seq);
                }
            }
        }
        None
    }

    /// 正例：两台客户端同时接入 → **双方都收到画面帧** ✓（多路推流真的在推 ✓）。
    #[test]
    fn two_clients_both_receive_video_frames() {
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
            fps: 10,
            quality: 60,
            ..VideoSettings::default()
        };

        let (host_tx, host_rx) = async_channel::unbounded();
        let mut host = Runtime::new();
        host.start_host(host_tx, mk_device("s5-host"), settings, "135790", false)
            .unwrap();
        let _ = super::super::tests_b::next_ui_pin(
            &host_rx,
            "主机 Pin（等待端口就绪）",
            Duration::from_secs(15),
            &mut Vec::new(),
        );
        let host_addr = format!("127.0.0.1:{test_port}");

        // 客户端 A ✓。
        let sock_a = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("绑定 A 失败"));
        sock_a
            .set_read_timeout(Some(Duration::from_millis(300)))
            .expect("设置 A 读超时失败");
        let ident_a = DeviceIdentity::ephemeral();
        let ctx_a = HandshakeInitiator::with_identity(ident_a, "135790")
            .expect("A 发起方初始化失败")
            .handshake(&sock_a, &host_addr, "观看者A")
            .expect("A 握手失败");
        let mut frame_rx_a = SecureFrameReceiver::detached(ctx_a.clone());

        // 客户端 B ✓（A 的会话还活着时接入 ✓ —— 这正是 D-01 修复的产出 ✓）。
        let sock_b = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("绑定 B 失败"));
        sock_b
            .set_read_timeout(Some(Duration::from_millis(300)))
            .expect("设置 B 读超时失败");
        let ident_b = DeviceIdentity::ephemeral();
        let ctx_b = HandshakeInitiator::with_identity(ident_b, "135790")
            .expect("B 发起方初始化失败")
            .handshake(&sock_b, &host_addr, "观看者B")
            .expect("B 握手失败");
        let mut frame_rx_b = SecureFrameReceiver::detached(ctx_b.clone());

        // 双方都应收到画面 ✓。
        let deadline = Instant::now() + Duration::from_secs(15);
        let frame_a = wait_first_frame(&sock_a, &mut frame_rx_a, deadline);
        let frame_b = wait_first_frame(&sock_b, &mut frame_rx_b, deadline);
        assert!(frame_a.is_some(), "客户端 A 必须收到画面帧 ✓");
        assert!(
            frame_b.is_some(),
            "客户端 B 也必须收到画面帧（多路推流 ✓）——第二路没画面就不能谈共享编码 ✓"
        );
    }
}
