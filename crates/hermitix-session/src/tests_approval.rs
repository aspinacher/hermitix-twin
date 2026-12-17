//! 阶段2a 主机审批协议回环测试（验收核心）：真实 UDP 回环 + 隔离数据目录。
//!
//! 矩阵：① pending→approve→会话建立+快速通道+信任库单一记录；② reject→客户端收
//! 「主机拒绝」+拒绝记忆（重连不再弹）；③ 超时（短窗口注入）→客户端收超时拒绝+可重试；
//! ④ 策略 Rejected 短路（不进挂起清单）；⑤ 主机 PIN 非空→PIN 流程回归不变（即使注入了
//! 挂起注册表）；⑥ 无审批注入→空 PIN 主机走空 PIN PIN 路径（审批机制不自动生效）。
//!
//! 纯状态机单测（限速/拒绝记忆/字段）在 approval.rs 内；本文件只管端到端语义。

use super::*;
use crate::approval::HoldRoute;
use hermitix_core::paths::DATA_DIR_ENV;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// 数据目录隔离守卫：与 trust.rs/identity.rs 测试同一纪律（TEST_DATA_DIR_LOCK
/// 进程级串行 + 临时目录 + env 还原）。approve 的互信落账必须落在隔离目录。
struct IsolatedDataDir {
    _lock: std::sync::MutexGuard<'static, ()>,
    prev: Option<std::ffi::OsString>,
    dir: std::path::PathBuf,
}

impl IsolatedDataDir {
    fn new(tag: &str) -> Self {
        let lock = crate::TEST_DATA_DIR_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "hermitix-approval-ut-{}-{}",
            std::process::id(),
            tag
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prev = std::env::var_os(DATA_DIR_ENV);
        // TEST_DATA_DIR_LOCK 保证进程级串行（同 trust.rs 测试纪律）。
        std::env::set_var(DATA_DIR_ENV, &dir);
        Self {
            _lock: lock,
            prev,
            dir,
        }
    }
}

impl Drop for IsolatedDataDir {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var(DATA_DIR_ENV, v),
            None => std::env::remove_var(DATA_DIR_ENV),
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 生产同款信任门：现场查库（env 在测试期指向隔离目录）。
fn store_is_mutual(pubkey: &[u8; 32]) -> bool {
    TrustStore::load().is_mutually_trusted(pubkey)
}

/// 轮询等待进入待批准清单（host accept 线程完成 route 后即可见）。
fn wait_for_pending(mgr: &ApprovalManager, timeout_ms: u64) -> Vec<PendingApproval> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let v = mgr.list_pending();
        if !v.is_empty() || Instant::now() >= deadline {
            return v;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// 客户端线程：空 PIN（批准模式语义）/指定 PIN + 始终请求快速通道（twin 同款）。
fn spawn_client_thread(
    identity: DeviceIdentity,
    client_name: String,
    pin: String,
    host_port: u16,
) -> thread::JoinHandle<Result<HandshakeOutcome>> {
    thread::spawn(move || {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::with_identity(identity, &pin)
            .unwrap()
            .with_trust_fast(true);
        initiator.handshake_full(&socket, &format!("127.0.0.1:{host_port}"), &client_name)
    })
}

/// HandshakeOutcome/SessionContext 不实现 Debug（含密钥材料）——unwrap_err 要 Debug 界；
/// 统一用 match 取 Err 分支（tests.rs:269 同款）。
fn expect_err<T>(r: Result<T>) -> HermitixError {
    match r {
        Ok(_) => panic!("本应失败，却成功了"),
        Err(e) => e,
    }
}

/// 回环①：pending→approve→会话建立（快速通道）+信任库单一记录（验收核心）。
#[test]
fn approval_hold_approve_completes_session_and_records_single_trust() {
    let _iso = IsolatedDataDir::new("approve");
    let mgr = Arc::new(ApprovalManager::with_timeout(Duration::from_secs(30)));
    let responder = HandshakeResponder::with_pin("")
        .unwrap()
        .with_trust_gate(store_is_mutual)
        .with_approval_hold(mgr.clone());
    let host_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let host_port = host_socket.local_addr().unwrap().port();
    let sock = host_socket.clone();
    let host_handle = thread::spawn(move || responder.accept(&sock));

    // 客户端：批准模式语义（空 PIN）+ 临时身份（陌生设备）+ 始终请求快速通道。
    let identity = DeviceIdentity::ephemeral();
    let client_pub = identity.public_bytes();
    let client_handle = spawn_client_thread(identity, "批准测试机".into(), "".into(), host_port);

    // 挂起：进待批准清单（设备名+指纹+时间戳）。
    let pending = wait_for_pending(&mgr, 3000);
    assert_eq!(pending.len(), 1, "陌生设备应进待批准清单");
    let fp = TrustStore::fingerprint(&client_pub);
    assert_eq!(pending[0].fingerprint, fp);
    assert_eq!(pending[0].name, "批准测试机");
    assert!(pending[0].attempts >= 1);
    assert!(pending[0].requested_at <= pending[0].last_seen);

    // 主机批准：互信落账 + 挂起的握手继续。
    let approved = mgr.approve(&fp).expect("批准应成功");
    assert_eq!(approved.fingerprint, fp);

    let client_outcome = client_handle
        .join()
        .unwrap()
        .expect("批准后客户端应建立会话");
    assert!(
        client_outcome.fast_path,
        "批准落账后应走互信快速通道（TRUST_REQ + 信任门命中）"
    );
    let (host_ctx, _peer, host_name) = host_handle.join().unwrap().expect("批准后主机应建立会话");
    assert_eq!(host_name, "批准测试机");
    assert_eq!(host_ctx.session_id, client_outcome.ctx.session_id);

    // 信任库单一记录：Mutual + 设备名正确（批准即落账，此后 trust_fast）。
    let store = TrustStore::load();
    assert!(
        store.is_mutually_trusted(&client_pub),
        "批准应落 Mutual 记录"
    );
    let records: Vec<_> = store
        .entries()
        .into_iter()
        .filter(|(f, _)| *f == fp)
        .collect();
    assert_eq!(records.len(), 1, "信任库应只有单一记录");
    assert_eq!(records[0].1.name, "批准测试机");
    assert!(mgr.list_pending().is_empty(), "批准后待批准清单应清空");
}

/// 回环②：reject→客户端收拒绝（detail「主机拒绝」）；拒绝记忆：同指纹重连不再弹。
#[test]
fn approval_hold_reject_fails_client_and_is_remembered() {
    let _iso = IsolatedDataDir::new("reject");
    let mgr = Arc::new(ApprovalManager::with_timeout(Duration::from_secs(30)));
    let responder = HandshakeResponder::with_pin("")
        .unwrap()
        .with_trust_gate(store_is_mutual)
        .with_approval_hold(mgr.clone());
    let host_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let host_port = host_socket.local_addr().unwrap().port();
    let sock = host_socket.clone();
    // 同一主机两次 accept：首次=拒绝路径；第二次=验证拒绝记忆（立即拒、不再弹）。
    let host_handle = thread::spawn(move || {
        let first = responder.accept(&sock);
        let second = responder.accept(&sock);
        (first, second)
    });

    let identity = DeviceIdentity::ephemeral();
    let client_pub = identity.public_bytes();
    let client_handle =
        spawn_client_thread(identity.clone(), "被拒设备".into(), "".into(), host_port);
    let pending = wait_for_pending(&mgr, 3000);
    assert_eq!(pending.len(), 1, "前提：先进待批准清单");
    let fp = TrustStore::fingerprint(&client_pub);
    let entry = mgr.reject(&fp).expect("reject 应取到待批准条目");
    assert_eq!(entry.name, "被拒设备");

    let client_err = expect_err(client_handle.join().unwrap());
    match &client_err {
        HermitixError::Protocol(m) => {
            assert!(m.contains("主机已拒绝"), "客户端应收到『主机已拒绝』：{m}")
        }
        other => panic!("客户端应得 Protocol(主机已拒绝)，实得：{other:?}"),
    }

    // 第二次连接（同一身份=同一指纹）：拒绝记忆 → 立即 REJECT+0x02，不再进清单。
    let second_handle = spawn_client_thread(identity, "被拒设备".into(), "".into(), host_port);
    let second_err = expect_err(second_handle.join().unwrap());
    match &second_err {
        HermitixError::Protocol(m) => {
            assert!(m.contains("主机已拒绝"), "同指纹重连应立即被拒：{m}")
        }
        other => panic!("第二次连接应得 Protocol(主机已拒绝)，实得：{other:?}"),
    }

    let (first, second) = host_handle.join().unwrap();
    match expect_err(first) {
        HermitixError::Protocol(m) => assert!(
            m.contains("主机拒绝该设备"),
            "主机首次 accept 应返回拒绝：{m}"
        ),
        other => panic!("主机首次 accept 应得 Protocol(主机拒绝该设备)，实得：{other:?}"),
    }
    match expect_err(second) {
        HermitixError::Protocol(m) => assert!(
            m.contains("主机拒绝该设备"),
            "主机第二次 accept 应返回拒绝：{m}"
        ),
        other => panic!("主机第二次 accept 应得 Protocol(主机拒绝该设备)，实得：{other:?}"),
    }
    assert!(mgr.is_rejected(&fp), "拒绝记忆应写入");
    assert!(mgr.list_pending().is_empty(), "拒绝后清单应空");
    assert!(
        !TrustStore::load().is_mutually_trusted(&client_pub),
        "拒绝 ≠ 互信：信任库不得有记录"
    );
}

/// 回环③：超时（短窗口注入）→客户端收超时拒绝；超时 ≠ 拒绝记忆（设备可重试再弹）。
#[test]
fn approval_hold_timeout_fails_client_and_allows_retry_prompt() {
    let _iso = IsolatedDataDir::new("timeout");
    // 短超时注入（验收要求）：300ms 窗口，无人裁决 → 双方各自收超时错误。
    let mgr = Arc::new(ApprovalManager::with_timeout(Duration::from_millis(300)));
    let responder = HandshakeResponder::with_pin("")
        .unwrap()
        .with_trust_gate(store_is_mutual)
        .with_approval_hold(mgr.clone());
    let host_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let host_port = host_socket.local_addr().unwrap().port();
    let sock = host_socket.clone();
    let host_handle = thread::spawn(move || responder.accept(&sock));

    let identity = DeviceIdentity::ephemeral();
    let client_pub = identity.public_bytes();
    let client_handle = spawn_client_thread(identity, "超时设备".into(), "".into(), host_port);

    // 客户端：HOLD 帧后续等来的是超时 REJECT（detail=0x03）。
    let client_err = expect_err(client_handle.join().unwrap());
    match &client_err {
        HermitixError::Protocol(m) => {
            assert!(m.contains("待主机批准超时"), "客户端应收到批准超时：{m}")
        }
        other => panic!("客户端应得 Protocol(待主机批准超时)，实得：{other:?}"),
    }
    let host_err = expect_err(host_handle.join().unwrap());
    match &host_err {
        HermitixError::Protocol(m) => {
            assert!(m.contains("待主机批准超时"), "主机应返回批准超时：{m}")
        }
        other => panic!("主机应得 Protocol(待主机批准超时)，实得：{other:?}"),
    }
    assert!(
        mgr.list_pending().is_empty(),
        "超时后待批准条目应移除（消息含『待主机批准』：twin 客户端退避重试口径）"
    );
    assert!(
        !mgr.is_rejected(&TrustStore::fingerprint(&client_pub)),
        "超时 ≠ 拒绝：不得写拒绝记忆"
    );
    assert!(
        !TrustStore::load().is_mutually_trusted(&client_pub),
        "超时未批准：信任库不得有记录"
    );
    // 重试可再弹：同指纹再路由 → 仍进挂起（Wait），不是拒绝记忆。
    let retry_pk = [7u8; 32];
    let retry_peer: SocketAddr = "127.0.0.1:9".parse().unwrap();
    assert!(matches!(
        mgr.route(&retry_pk, "超时设备", retry_peer),
        HoldRoute::Wait(_)
    ));
}

/// 策略钩子 Rejected（与挂起注册表同时注入）：立即拒、不进待批准清单（限速/黑名单路由不变）。
#[test]
fn approval_hold_policy_rejected_short_circuits_without_pending() {
    let _iso = IsolatedDataDir::new("policy-reject");
    let mgr = Arc::new(ApprovalManager::with_timeout(Duration::from_secs(30)));
    let policy: ApprovalPolicy = Arc::new(|_pubkey, _name, _peer| ApprovalDecision::Rejected);
    let responder = HandshakeResponder::with_pin("")
        .unwrap()
        .with_trust_gate(store_is_mutual)
        .with_approval_policy(policy)
        .with_approval_hold(mgr.clone());
    let host_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let host_port = host_socket.local_addr().unwrap().port();
    let sock = host_socket.clone();
    let host_handle = thread::spawn(move || responder.accept(&sock));
    let client_handle = spawn_client_thread(
        DeviceIdentity::ephemeral(),
        "被策略拒的设备".into(),
        "".into(),
        host_port,
    );
    let client_err = expect_err(client_handle.join().unwrap());
    match &client_err {
        HermitixError::Protocol(m) => {
            assert!(m.contains("主机已拒绝"), "客户端应收到『主机已拒绝』：{m}")
        }
        other => panic!("客户端应得 Protocol(主机已拒绝)，实得：{other:?}"),
    }
    let host_err = expect_err(host_handle.join().unwrap());
    match &host_err {
        HermitixError::Protocol(m) => assert!(
            m.contains("主机拒绝该设备"),
            "主机应返回『主机拒绝该设备连接』：{m}"
        ),
        other => panic!("主机应得 Protocol(主机拒绝该设备连接)，实得：{other:?}"),
    }
    assert!(
        mgr.list_pending().is_empty(),
        "策略 Rejected 短路：不得进挂起清单"
    );
}

/// 回环④：主机 PIN 非空 → 审批路由不激活（阶段2a 兼容契约），PIN 流程回归不变。
/// 即使注入了挂起注册表：正确 PIN 的客户端照常走 PIN 路径建会话，清单不动。
#[test]
fn pin_flow_unchanged_when_host_pin_set_even_with_hold_registry() {
    let _iso = IsolatedDataDir::new("pin-regression");
    let mgr = Arc::new(ApprovalManager::with_timeout(Duration::from_secs(30)));
    let responder = HandshakeResponder::with_pin("246810")
        .unwrap()
        .with_trust_gate(store_is_mutual)
        .with_approval_hold(mgr.clone());
    let host_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let host_port = host_socket.local_addr().unwrap().port();
    let sock = host_socket.clone();
    let host_handle = thread::spawn(move || responder.accept(&sock));
    let client_handle = spawn_client_thread(
        DeviceIdentity::ephemeral(),
        "PIN 设备".into(),
        "246810".into(),
        host_port,
    );
    let client_outcome = client_handle.join().unwrap().expect("正确 PIN 应建立会话");
    assert!(
        !client_outcome.fast_path,
        "PIN 路径（信任库未命中，非快速通道）"
    );
    let (_host_ctx, _peer, host_name) = host_handle.join().unwrap().expect("主机侧应建立会话");
    assert_eq!(host_name, "PIN 设备");
    assert!(
        mgr.list_pending().is_empty(),
        "PIN 流程不得进待批准清单（twin 现行 e2e 兼容）"
    );
}

/// 回环⑤：未注入任何审批机制 → 空 PIN 主机走空 PIN PIN 路径（审批机制不自动生效）。
#[test]
fn empty_pin_host_without_approval_injection_uses_pin_path() {
    let _iso = IsolatedDataDir::new("no-injection");
    let responder = HandshakeResponder::with_pin("").unwrap();
    let host_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let host_port = host_socket.local_addr().unwrap().port();
    let sock = host_socket.clone();
    let host_handle = thread::spawn(move || responder.accept(&sock));
    let client_handle = spawn_client_thread(
        DeviceIdentity::ephemeral(),
        "空PIN客户端".into(),
        "".into(),
        host_port,
    );
    let client_outcome = client_handle
        .join()
        .unwrap()
        .expect("空 PIN 两端一致应建立会话");
    assert!(!client_outcome.fast_path, "无信任门 → 非快速通道");
    let _ = host_handle.join().unwrap().expect("主机侧应建立会话");
}

/// HOLD 帧编解码往返 + 封顶 + 非法帧 → None。
#[test]
fn approval_hold_frame_roundtrip() {
    let f = approval_hold_frame(60);
    assert_eq!(parse_approval_hold_frame(&f, f.len()), Some(60));
    assert_eq!(
        parse_approval_hold_frame(&f[..6], 6),
        None,
        "不足 7 字节 → None"
    );
    assert_eq!(
        parse_approval_hold_frame(b"notaholdframe!", 14),
        None,
        "非法帧 → None"
    );
    // 超 u16 封顶（帧格式 u16 秒）。
    let big = approval_hold_frame(u64::from(u16::MAX) + 999);
    assert_eq!(
        parse_approval_hold_frame(&big, big.len()),
        Some(u64::from(u16::MAX))
    );
}

/// REJECT detail=0x03（批准超时）→ Protocol 错误，消息含「待主机批准」（twin 重试口径）。
#[test]
fn reject_detail_approval_timeout_maps_to_protocol_error() {
    let e = reject_to_error_with_detail(0x900F, Some(REJECT_DETAIL_APPROVAL_TIMEOUT));
    match &e {
        HermitixError::Protocol(m) => assert!(
            m.contains("待主机批准超时"),
            "超时 detail 应映射为可区分的 Protocol：{m}"
        ),
        other => panic!("应得 Protocol，实得：{other:?}"),
    }
}
