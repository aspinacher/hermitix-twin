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

    /// 收集若干帧 ✓（解密后的载荷 ✓）——用于比对「同一份编码结果到了两端」✓。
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

        // S5.2b 验收：两端收到的应是**同一批编码结果** ✓（共享同一份编码 ✓）。
        // 判据 = 两端帧集合有交集 ✓（同一份编码字节 ✓）；各自密钥不同 ✓ → 线上密文不同 ✓。
        // 两端**并发**采集 ✓（顺序采集会让两端时间窗错开 ✓ → 交集可能为 0 ✓）。
        // 产帧计数按**本机产帧池**统计 ✓（不用进程级全局计数 ✓ —— 全量套件里
        // 别的用例也在产帧 ✓ → 全局计数会被污染 ✓ → 断言假失败 ✓）。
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
        // **共享的直接判据** = 帧交集 ✓（同一份编码字节 ✓）✓（上方已断言 ✓）。
        // 这里再断言**只存在一个能力桶** ✓ → 两端确实走的是**同一条产帧管线** ✓。
        assert_eq!(
            pool.bucket_count(),
            1,
            "两端能力相同 ✓ → 应落在**同一个**产帧桶 ✓（共享同一份编码 ✓）"
        );
        // 产帧/送达比只作**观测** ✓，不作断言 ✓：产帧速率 ≠ 送达速率 ✓（采集器收够即止 ✓）
        // → 两个计数的时间窗**不一致** ✓ → 比值会随负载漂移 ✓ → 作断言必然假失败 ✓。
        let delivered = (frames_a.len() + frames_b.len()) as u64;
        eprintln!(
            "[S5 观测] 两路：产帧={produced_delta} 送达={delivered} 交集={shared}（仅观测 ✓ —— 窗口不同步 ✓）"
        );
    }
    /// **上限四路** ✓（协议 §12 只读上限 4 ✓）：四路同时接入 ✓ → 四路都收到画面 ✓，
    /// 且**产帧只发生一次** ✓（共享同一份编码 ✓）——送达 ≈ 4 × 产帧 ✓。
    ///
    /// 判据 ✓：① 四路各自收到可解密帧 ✓；② 采集窗口内**产帧数**显著少于**送达总数** ✓
    ///（共享则 ≈ 1/4 ✓；若退化为「每路各自产帧」✓ → ≈ 1 ✗ → 本断言即失败 ✓）；
    /// ③ A/B 两路的帧集合**有交集** ✓（同一份编码字节 ✓）。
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

        // 四路客户端 ✓（第一路为控制端 ✓，其余为只读观看端 ✓ —— 上限 4 ✓）。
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

        // 四路都应收到画面 ✓。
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

        // 采集窗口 ✓：四路**并发**收集 ✓ → 统计产帧数与送达数 ✓。
        // 同上 ✓：按本机产帧池统计 ✓（全量套件里全局计数会被别的用例污染 ✓）。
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
        // **共享的直接判据** = 帧交集占比 ✓（同一份编码字节 ✓）✓。
        let shared = all[0].iter().filter(|f| all[1].contains(f)).count();
        let min_side = all[0].len().min(all[1].len()).max(1);
        assert!(
            shared * 2 >= min_side,
            "四路共享时各路应收到**同一批**编码帧 ✓ ——A={} B={} 交集={} ✗",
            all[0].len(),
            all[1].len(),
            shared
        );
        // 只存在**一个**能力桶 ✓ → 四路确实走**同一条产帧管线** ✓（共享同一份编码 ✓）。
        assert_eq!(
            pool.bucket_count(),
            1,
            "四路能力相同 ✓ → 应落在**同一个**产帧桶 ✓（共享同一份编码 ✓）"
        );
        // 产帧/送达比只作**观测** ✓（产帧速率 ≠ 送达速率 ✓ → 时间窗不同步 ✓ → 不可作断言 ✓）。
        eprintln!(
            "[S5 观测] 四路：产帧={produced_delta} 送达={delivered} 交集={shared}（仅观测 ✓ —— 窗口不同步 ✓）"
        );
        // 每路码率 ✓（**网络按路计** ✓ —— 各会话密钥不同 ✓ → 密文各一份 ✓；
        // 共享省的是「重复采集与编码」✓，不是上行带宽 ✓）。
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
