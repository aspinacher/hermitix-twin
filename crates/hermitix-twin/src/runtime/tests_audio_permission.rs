//! R-15：§12 **AUDIO 位**接线的主机侧判定测试。
//!
//! 重构前：主机会把系统混音**无条件**推给任何已配对客户端——「只接收画面不接收声音」
//! 无法表达（§12 的 AUDIO 位只有数据模型、没有执行点）。
//!
//! 本文件锁死：
//! - 正例：只读设备（仅 VIEW）连上 → 主机**不采集也不发送**音频，并明确告知原因；
//!   客户端在窗口期内收不到任何音频帧；
//! - 反例：有 AUDIO 位的设备 → 放行判定成立（放行不等于环境里有音频设备，
//!   故这里断的是**判定**而不是帧流）。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_crypto::IdentityKeypair;
    use hermitix_session::{PermissionBits, TrustStore};
    use hermitix_transport::secure::SecureAudioReceiver;
    use std::net::UdpSocket;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// 隔离数据根（与 runtime/tests_iso.rs 共用同一把锁 + 同一份实现）。
    use super::super::tests_iso::TestHome;

    /// 正例 + 反例：音频放行判定 = 本机开关 ∧ 对端 AUDIO 位。
    #[test]
    fn audio_admission_is_switch_and_permission() {
        let with_audio = PermissionBits::parse("view,audio").unwrap();
        let view_only = PermissionBits::parse("view").unwrap();
        assert!(audio_admission(true, with_audio));
        assert!(!audio_admission(false, with_audio));
        assert!(!audio_admission(true, view_only), "只读设备不得接收音频");
    }

    /// 正例 + 反例：闸门按信任库判定 AUDIO 位（无 AUDIO 位 → 不放行）。
    #[test]
    fn permission_gate_denies_audio_without_audio_bit() {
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
        assert!(!gate.allows_audio(), "无 AUDIO 位 → 不得采集/发送音频");

        store
            .set_permissions(&fp, PermissionBits::parse("view,audio").unwrap().bits())
            .expect("设置音频权限失败");
        assert!(
            gate.refresh().allows_audio(),
            "授权变更必须立即生效（不必重连）"
        );
    }

    /// 端到端（R-15 的核心证据）：只读设备连上 → 主机不采集也不发送音频，并说明原因。
    #[test]
    fn read_only_peer_receives_no_audio_and_host_explains() {
        use super::super::tests_b::{next_ui_pin, use_free_test_port};

        let _home = TestHome::new();
        let (_port_guard, test_port) = use_free_test_port();

        // 客户端身份与**只读授权先落库**（握手前）：
        // 主机握手后会 mark_mutual，但不得重置已收回的权限位（R-13 保证）——
        // 这样音频线程一启动就看到「无 AUDIO 位」，不存在竞态窗口。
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
        host.start_host(host_tx, mk_device("r15-host"), settings, "135790", false)
            .unwrap();
        let _ = next_ui_pin(
            &host_rx,
            "主机 Pin（等待端口就绪）",
            Duration::from_secs(15),
            &mut Vec::new(),
        );

        // 客户端握手（长期身份 + PIN）。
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

        // 断言 1：主机**明确告知**为什么不发音频（不得静默）。
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut explained = false;
        while Instant::now() < deadline && !explained {
            while let Ok(msg) = host_rx.try_recv() {
                if let UiMessage::Status(text) = msg {
                    if text.contains("未获授音频权限") {
                        explained = true;
                        break;
                    }
                }
            }
            if !explained {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        assert!(
            explained,
            "主机必须说明「客户端未获授音频权限」——静默不发音频会让用户以为坏了"
        );

        // 断言 2：客户端在窗口期内收不到任何音频帧。
        let mut audio_rx = SecureAudioReceiver::detached(ctx.clone());
        let sock = Arc::new(sock);
        let mut audio_frames = 0u32;
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut buf = [0u8; 8192];
        while Instant::now() < deadline {
            match sock.recv_from(&mut buf) {
                Ok((n, _)) => {
                    if audio_rx.feed_packet(&buf[..n]).is_some() {
                        audio_frames += 1;
                    }
                }
                Err(_) => continue,
            }
        }
        assert_eq!(
            audio_frames, 0,
            "只读设备（无 AUDIO 位）不得收到任何音频帧（主机连采集都不该开）"
        );
    }
}
