//! 测试：双观看者场景。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_session::{DeviceIdentity, HandshakeInitiator};
    use hermitix_transport::secure::SecureFrameReceiver;
    use std::net::UdpSocket;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::super::tests_iso::TestHome;

    fn collect_frames(
        sock: &Arc<UdpSocket>,
        rx: &mut SecureFrameReceiver,
        deadline: Instant,
        want: usize,
    ) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        while Instant::now() < deadline && out.len() < want {
            if let Ok((n, _)) = sock.recv_from(&mut buf) {
                if let Some((_seq, payload)) = rx.feed_packet(&buf[..n]) {
                    out.push(payload);
                }
            }
        }
        out
    }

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

        let deadline = Instant::now() + Duration::from_secs(15);
        let frame_a = wait_first_frame(&sock_a, &mut frame_rx_a, deadline);
        let frame_b = wait_first_frame(&sock_b, &mut frame_rx_b, deadline);
        assert!(frame_a.is_some(), "客户端 A 必须收到画面帧 ✓");
        assert!(
            frame_b.is_some(),
            "客户端 B 也必须收到画面帧（多路推流 ✓）——第二路没画面就不能谈共享编码 ✓"
        );

        let pool = host.producer_pool();
        let produced_before = pool.published_frames_total();
        let sock_b2 = sock_b.clone();
        let collector_b = std::thread::spawn(move || {
            let mut rx_b = SecureFrameReceiver::detached(ctx_b.clone());
            collect_frames(
                &sock_b2,
                &mut rx_b,
                Instant::now() + Duration::from_secs(10),
                16,
            )
        });
        let frames_a = collect_frames(
            &sock_a,
            &mut frame_rx_a,
            Instant::now() + Duration::from_secs(10),
            16,
        );
        let frames_b = collector_b.join().unwrap_or_default();
        let produced_delta =
            crate::runtime::frame_bus::global_published_frames().saturating_sub(produced_before);
        assert!(
            !frames_a.is_empty() && !frames_b.is_empty(),
            "两端都应收到帧 ✓"
        );
        let shared = frames_a.iter().filter(|f| frames_b.contains(f)).count();
        let min_side = frames_a.len().min(frames_b.len()).max(1);
        assert!(
            shared * 2 >= min_side,
            "两端应收到的应是**同一批**编码帧（共享同一份编码结果 ✓）——A={} 帧 B={} 帧 交集={} ✗",
            frames_a.len(),
            frames_b.len(),
            shared
        );
        assert_eq!(
            pool.bucket_count(),
            1,
            "两端能力相同 ✓ → 应落在**同一个**产帧桶 ✓（共享同一份编码 ✓）"
        );
        let delivered = (frames_a.len() + frames_b.len()) as u64;
        eprintln!(
            "[S5 观测] 两路：产帧={produced_delta} 送达={delivered} 交集={shared}（仅观测 ✓ —— 窗口不同步 ✓）"
        );
    }
    #[test]
    fn four_clients_share_one_producer() {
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
        host.start_host(host_tx, mk_device("s5-host-4"), settings, "135791", false)
            .unwrap();
        let _ = super::super::tests_b::next_ui_pin(
            &host_rx,
            "主机 Pin（等待端口就绪）",
            Duration::from_secs(15),
            &mut Vec::new(),
        );
        let host_addr = format!("127.0.0.1:{test_port}");

        let mut socks = Vec::new();
        let mut ctxs = Vec::new();
        for idx in 0..4 {
            let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("绑定客户端失败"));
            sock.set_read_timeout(Some(Duration::from_millis(300)))
                .expect("设置读超时失败");
            let ident = DeviceIdentity::ephemeral();
            let ctx = HandshakeInitiator::with_identity(ident, "135791")
                .expect("发起方初始化失败")
                .handshake(&sock, &host_addr, &format!("观看者{idx}"))
                .expect("握手失败");
            socks.push(sock);
            ctxs.push(ctx);
        }

        let deadline = Instant::now() + Duration::from_secs(20);
        let mut firsts = Vec::new();
        for (idx, sock) in socks.iter().enumerate() {
            let mut rx = SecureFrameReceiver::detached(ctxs[idx].clone());
            firsts.push(wait_first_frame(sock, &mut rx, deadline));
        }
        for (idx, got) in firsts.iter().enumerate() {
            assert!(
                got.is_some(),
                "客户端 {idx} 必须收到画面帧 ✓（四路上限场景 ✓）"
            );
        }

        let pool = host.producer_pool();
        let produced_before = pool.published_frames_total();
        let mut collectors = Vec::new();
        for idx in 0..4 {
            let sock = socks[idx].clone();
            let ctx = ctxs[idx].clone();
            collectors.push(std::thread::spawn(move || {
                let mut rx = SecureFrameReceiver::detached(ctx);
                collect_frames(&sock, &mut rx, Instant::now() + Duration::from_secs(8), 10)
            }));
        }
        let mut all: Vec<Vec<Vec<u8>>> = Vec::new();
        for c in collectors {
            all.push(c.join().unwrap_or_default());
        }
        let produced_delta = pool
            .published_frames_total()
            .saturating_sub(produced_before);
        let delivered: usize = all.iter().map(|v| v.len()).sum();
        assert!(
            all.iter().all(|v| !v.is_empty()),
            "四路都应收到帧 ✓（共享产帧不得让某一路饿死 ✓）"
        );
        let shared = all[0].iter().filter(|f| all[1].contains(f)).count();
        let min_side = all[0].len().min(all[1].len()).max(1);
        assert!(
            shared * 2 >= min_side,
            "四路共享时各路应收到**同一批**编码帧 ✓ ——A={} B={} 交集={} ✗",
            all[0].len(),
            all[1].len(),
            shared
        );
        assert_eq!(
            pool.bucket_count(),
            1,
            "四路能力相同 ✓ → 应落在**同一个**产帧桶 ✓（共享同一份编码 ✓）"
        );
        eprintln!(
            "[S5 观测] 四路：产帧={produced_delta} 送达={delivered} 交集={shared}（仅观测 ✓ —— 窗口不同步 ✓）"
        );
        for (idx, v) in all.iter().enumerate() {
            let bytes: usize = v.iter().map(|f| f.len()).sum();
            eprintln!(
                "[S5 观测] 客户端 {idx}: {} 帧 / {} 字节（8s 窗口 ✓）",
                v.len(),
                bytes
            );
        }
    }
}
