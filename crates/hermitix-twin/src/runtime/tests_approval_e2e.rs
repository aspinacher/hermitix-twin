//! B1 阶段2b 回环验收：twin Runtime 对阶段2a 批准协议的接线。
//!
//! 与 session tests_approval.rs 同款，但走**真实 start_host**：空配对码 + approval_mode
//! （默认开）→ 陌生设备经挂起协议进 Runtime 持有的 ApprovalManager（accept 线程路由、
//! UI 线程门面读取——跨线程共享实证）→ approve 先落账再唤醒 → 客户端会话建立（快速
//! 通道）+ 互信单一记录。另钉 set_host_pin 空码 = 清空（PIN 可选化）。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_session::{DeviceIdentity, HandshakeInitiator, TrustStore};
    use std::net::UdpSocket;
    use std::time::{Duration, Instant};

    use super::super::tests_iso::TestHome;

    /// 回环：空 PIN 主机 + 陌生客户端 → 待批准清单 → UI 批准 → 会话建立（快速通道）。
    #[test]
    fn twin_runtime_approval_hold_wiring() {
        let _home = TestHome::new();
        let (_port_guard, test_port) = super::super::tests_b::use_free_test_port();
        let device = DeviceInfo {
            id: "host-approval".into(),
            name: "批准测试主机".into(),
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
        let (host_tx, _host_rx) = async_channel::unbounded();
        let mut host = Runtime::new();
        // 空配对码 = 审批列表模式（B1 阶段2b PIN 可选化；approval_mode 默认开）。
        host.start_host(host_tx, device, settings, "", false)
            .expect("主机应启动成功（R6：绑定在返回前同步完成）");
        let host_addr = format!("127.0.0.1:{}", host.host_actual_port());

        // 陌生设备（临时身份）+ 空 PIN + 始终请求快速通道（twin 客户端同款）。
        let ident = DeviceIdentity::ephemeral();
        let client_pub = ident.public_bytes();
        let client = std::thread::spawn(move || {
            let sock = UdpSocket::bind("127.0.0.1:0").expect("绑定客户端 socket 失败");
            HandshakeInitiator::with_identity(ident, "")
                .expect("客户端发起方初始化失败")
                .with_trust_fast(true)
                .handshake_full(&sock, &host_addr, "批准测试机")
        });

        // 挂起：进 Runtime 持有的待批准清单（accept 线程 route → UI 线程可见）。
        let deadline = Instant::now() + Duration::from_secs(10);
        let pending = loop {
            let v = host.approval_pending();
            if !v.is_empty() || Instant::now() >= deadline {
                break v;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(pending.len(), 1, "陌生设备应进待批准清单");
        let fp = TrustStore::fingerprint(&client_pub);
        assert_eq!(pending[0].fingerprint, fp);
        assert_eq!(pending[0].name, "批准测试机");
        assert!(pending[0].attempts >= 1, "尝试次数应累计");

        // UI 线程批准：先互信落账再唤醒挂起握手。
        host.approval_approve(&fp).expect("批准应成功");
        let outcome = client
            .join()
            .expect("客户端线程应正常结束")
            .expect("批准后客户端应建立会话");
        assert!(
            outcome.fast_path,
            "批准落账后应走互信快速通道（TRUST_REQ + 信任门命中）"
        );
        assert!(
            TrustStore::load().is_mutually_trusted(&client_pub),
            "批准应落 Mutual 记录"
        );
        assert!(host.approval_pending().is_empty(), "批准后清单应清空");
        // 主机会话线程随 Runtime drop 停止（stop → join），无需显式拆会话。
    }

    /// B1 阶段2b PIN 可选化：set_host_pin 空串 = 清空（审批模式）；非空仍强制 6 位。
    #[test]
    fn set_host_pin_accepts_empty_for_approval_mode() {
        let rt = Runtime::new();
        rt.set_host_pin("123456").expect("合法码应写入");
        assert_eq!(rt.host_pin(), "123456");
        rt.set_host_pin("").expect("空码 = 清空（审批模式）应成功");
        assert_eq!(rt.host_pin(), "", "空码应清空配对码");
        assert!(rt.set_host_pin("abc").is_err(), "非空仍强制 6 位");
    }
}
