// F-DIS-004 PIN 限速的 session 层集成测试（独立模块：自带导入与夹具）。

use super::*;
use hermitix_core::{HermitixError, Result};
use std::net::UdpSocket;
use std::thread;
use std::time::Duration;

/// accept() 的完整返回（会话上下文 + 对端地址 + 客户端设备名）。
type AcceptResult = Result<(SessionContext, String, String)>;

/// 启动一个只 accept 一次的主机（不启用限速的对照用例）。
fn spawn_host_plain(
    host_pin: &str,
    port: u16,
) -> (thread::JoinHandle<AcceptResult>, std::sync::Arc<UdpSocket>) {
    let responder = HandshakeResponder::with_pin(host_pin).unwrap();
    let host_socket = std::sync::Arc::new(UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap());
    let sock = host_socket.clone();
    let handle = thread::spawn(move || responder.accept(&sock));
    thread::sleep(Duration::from_millis(30));
    (handle, host_socket)
}

// ================= F-DIS-004：PIN 尝试限速（5 次 / 60s） =================
//
// 背景：需求 F-DIS-004 明确「PIN 错误 → PinMismatch（限 5 次，锁定 60s）」。
// 此前主机侧每次失败只回「已拒绝（继续等待）」、无计数无计时，攻击者/用户
// 可无限次尝试——限速形同虚设。本组用例锁死新语义：
//
// - 主机侧按**对端 IP**计数（攻击者是客户端），登记表跨 accept 调用存活；
// - 锁定期内在**密钥派生之前**就拒绝（不给密码学反馈，猜码边际成本为零）；
// - 客户端能识别锁定帧 → 得到带剩余秒数的明确错误，而不是含糊的超时；
// - 互信快速通道不受 PIN 限速约束（它根本不用 PIN）。

/// 主机登记表（按对端 IP 计数），跨 accept 调用共享。
type PinGuard = std::sync::Arc<std::sync::Mutex<hermitix_core::PinGuardRegistry<std::net::IpAddr>>>;

/// 启动一个**循环 accept**的主机（共享同一份登记表），返回端口与线程。
///
/// 与 `spawn_host` 的区别：后者只 accept 一次就退出；限速场景需要主机
/// 在一次会话失败后继续等下一个客户端——这正是真实运行时 accept 循环的行为。
fn spawn_host_looping(
    host_pin: &str,
    port: u16,
    guard: PinGuard,
) -> (
    thread::JoinHandle<Vec<AcceptResult>>,
    std::sync::Arc<UdpSocket>,
) {
    let responder = HandshakeResponder::with_pin(host_pin)
        .unwrap()
        .with_pin_guard(guard);
    let host_socket = std::sync::Arc::new(UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap());
    let sock = host_socket.clone();
    let handle = thread::spawn(move || {
        let mut results = Vec::new();
        // 接受 8 次足够覆盖「4 次失败 + 1 次锁定 + 1 次锁定期尝试」。
        for _ in 0..8 {
            results.push(responder.accept(&sock));
        }
        results
    });
    thread::sleep(Duration::from_millis(30));
    (handle, host_socket)
}

/// 客户端用给定 PIN 发起一次握手，返回结果。
fn client_attempt(client_pin: &str, port: u16) -> Result<SessionContext> {
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_pin(client_pin).unwrap();
    initiator.handshake(
        &client_socket,
        &format!("127.0.0.1:{port}"),
        "限速测试客户端",
    )
}

/// 正例：前 4 次错误 PIN 仍然只是 `PinMismatch`（**不锁定**），第 5 次才锁定。
///
/// 这是「限 5 次」的字面语义：前 4 次失败用户还能改码重试，第 5 次失败
/// 才进入 60s 冷却。若实现写成「第 1 次就锁」或「第 4 次就锁」，
/// 本用例立即失败。
#[test]
fn pin_lockout_starts_exactly_at_fifth_failure() {
    let guard: PinGuard =
        std::sync::Arc::new(std::sync::Mutex::new(hermitix_core::PinGuardRegistry::new()));
    let port = 49251;
    let (handle, _) = spawn_host_looping("123456", port, guard.clone());

    // 前 4 次：客户端拿到 PinMismatch，主机侧同样判定为码错。
    for i in 1..=4 {
        let err = client_attempt("654321", port)
            .err()
            .unwrap_or_else(|| panic!("第 {i} 次错误 PIN 必须失败"));
        assert!(
            matches!(err, HermitixError::PinMismatch),
            "第 {i} 次错误 PIN 应为 PinMismatch（未达阈值），实际: {err}"
        );
    }

    // 第 5 次：达到阈值 → 锁定（客户端拿到带剩余秒数的 PinLocked）。
    let err = client_attempt("654321", port)
        .err()
        .expect("第 5 次错误 PIN 必须失败");
    match err {
        HermitixError::PinLocked { retry_after_secs } => {
            assert!(
                (1..=hermitix_core::PIN_LOCK_SECS as u32).contains(&retry_after_secs),
                "锁定剩余秒数应在 1..={}，实际 {retry_after_secs}",
                hermitix_core::PIN_LOCK_SECS
            );
        }
        other => panic!("第 5 次错误 PIN 应锁定，实际: {other}"),
    }

    let results = handle.join().unwrap();
    // 主机侧前 4 次是码错，第 5 次是锁定。
    assert!(
        matches!(results[0], Err(HermitixError::PinMismatch)),
        "主机侧第 1 次应为码错"
    );
    assert!(
        matches!(results[4], Err(HermitixError::PinLocked { .. })),
        "主机侧第 5 次应判定为锁定"
    );
}

/// 反例：锁定期内**不进入密码学流程**——主机在密钥派生前就拒绝，
/// 且客户端拿到的是明确锁定错误（带剩余秒数），不是含糊的 ACK 超时。
///
/// 若主机在锁定期仍走完整握手（派生密钥 + 发 ACK + 等 VERIFY），
/// 说明限速只挡了「结果」没挡「过程」，攻击者仍能拿到 ACK 这类信号。
#[test]
fn locked_peer_is_rejected_before_key_derivation() {
    let guard: PinGuard =
        std::sync::Arc::new(std::sync::Mutex::new(hermitix_core::PinGuardRegistry::new()));
    let port = 49252;
    let (handle, _) = spawn_host_looping("123456", port, guard.clone());

    // 先用 5 次错误把该来源打进锁定期。
    for _ in 0..5 {
        let _ = client_attempt("654321", port);
    }

    // 锁定期内的第 6 次尝试：**即使 PIN 正确**也必须被拒。
    let err = client_attempt("123456", port)
        .err()
        .expect("锁定期内必须拒绝（即使 PIN 正确）");
    match err {
        HermitixError::PinLocked { retry_after_secs } => {
            assert!(retry_after_secs >= 1, "必须告知剩余秒数");
        }
        other => panic!("锁定期内应返回 PinLocked，实际: {other}"),
    }

    let results = handle.join().unwrap();
    // 第 6 次（index 5）主机侧同样是锁定拒绝。
    assert!(
        matches!(results[5], Err(HermitixError::PinLocked { .. })),
        "锁定期内主机侧必须判定为锁定"
    );
}

/// 正例：配对成功 → 失败计数清零（凭据正确就不该累计）。
///
/// 场景：错 2 次后输对 → 连上；随后再错 1 次，应当仍是「码错可重试」，
/// 而不是因为之前的 2 次失败被累计而更快触发锁定。
#[test]
fn successful_pairing_clears_failure_count() {
    let guard: PinGuard =
        std::sync::Arc::new(std::sync::Mutex::new(hermitix_core::PinGuardRegistry::new()));
    let port = 49253;
    let (handle, _) = spawn_host_looping("123456", port, guard.clone());

    // 错 2 次。
    for _ in 0..2 {
        let err = client_attempt("654321", port)
            .err()
            .expect("错误 PIN 必须失败");
        assert!(matches!(err, HermitixError::PinMismatch));
    }
    // 输对 → 连上。
    client_attempt("123456", port).expect("正确 PIN 必须连上");

    // 再错 1 次：计数已清零 → 只是码错（若未清零，此时累计为 3，仍未到阈值，
    // 故本例还不足以证伪——再错 3 次若不清零就会提前锁定）。
    for i in 0..4 {
        let err = client_attempt("654321", port)
            .err()
            .expect("错误 PIN 必须失败");
        assert!(
            matches!(err, HermitixError::PinMismatch),
            "成功后计数应清零：第 {} 次错误仍为码错，实际 {err}",
            i + 1
        );
    }
    handle.join().unwrap();
}

/// 反例：不同来源（不同 IP）互不影响——A 被锁定不得牵连 B。
///
/// 主机侧按对端 IP 计数：B 用另一个源端口/IP 连入时，计数独立。
#[test]
fn lockout_is_isolated_per_peer_address() {
    let guard: PinGuard =
        std::sync::Arc::new(std::sync::Mutex::new(hermitix_core::PinGuardRegistry::new()));
    let port = 49254;
    let (handle, _) = spawn_host_looping("123456", port, guard.clone());

    // 同一来源（同一 socket → 同一 IP）连打 5 次错误。
    let socket_a = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator_a = HandshakeInitiator::with_pin("654321").unwrap();
    for _ in 0..5 {
        let _ = initiator_a.handshake(&socket_a, &format!("127.0.0.1:{port}"), "A");
    }

    // 另一个来源：不同 IP（127.0.0.2）→ 计数独立，仍能正常配对。
    let socket_b = UdpSocket::bind("127.0.0.2:0").unwrap();
    let initiator_b = HandshakeInitiator::with_pin("123456").unwrap();
    let ok = initiator_b.handshake(&socket_b, &format!("127.0.0.1:{port}"), "B");
    assert!(ok.is_ok(), "不同来源不得被连带锁定，实际: {:?}", ok.err());
    handle.join().unwrap();
}

/// 正例：互信快速通道不受 PIN 限速约束。
///
/// 快速通道由信任库按长期公钥背书、全程不用 PIN——把它一并锁住会让
/// 「已互信设备重连」在别人爆破后彻底不可用（可用性事故）。
#[test]
fn trust_fast_path_is_not_rate_limited() {
    let guard: PinGuard =
        std::sync::Arc::new(std::sync::Mutex::new(hermitix_core::PinGuardRegistry::new()));
    let port = 49255;
    // 信任门恒放行 → HELLO 带 TRUST_REQ 即走快速通道（免 PIN）。
    let responder = HandshakeResponder::with_pin("123456")
        .unwrap()
        .with_trust_gate(|_| true)
        .with_pin_guard(guard);
    let host_socket = std::sync::Arc::new(UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap());
    let sock = host_socket.clone();
    let handle = thread::spawn(move || {
        let mut results = Vec::new();
        for _ in 0..8 {
            results.push(responder.accept(&sock));
        }
        results
    });
    thread::sleep(Duration::from_millis(30));

    // 快速通道客户端：先打满 5 次「失败」（PIN 路径），再走快速通道。
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let pin_client = HandshakeInitiator::with_pin("654321").unwrap();
    for _ in 0..5 {
        let _ = pin_client.handshake(&socket, &format!("127.0.0.1:{port}"), "坏码");
    }
    let fast_client = HandshakeInitiator::with_pin("")
        .unwrap()
        .with_trust_fast(true);
    let ok = fast_client.handshake(&socket, &format!("127.0.0.1:{port}"), "互信设备");
    assert!(
        ok.is_ok(),
        "互信快速通道不得被 PIN 限速牵连，实际: {:?}",
        ok.err()
    );
    handle.join().unwrap();
}

/// 反例：未注入登记表时（bench/旧调用方）行为不变——**不启用限速**。
///
/// 限速是新增的安全策略，但默认关闭注入时不能改变既有握手语义
/// （否则老调用方会莫名被锁）。
#[test]
fn without_guard_pin_failures_are_not_rate_limited() {
    let port = 49256;
    let (handle, _) = spawn_host_plain("123456", port);
    let err = client_attempt("654321", port)
        .err()
        .expect("错误 PIN 必须失败");
    assert!(
        matches!(err, HermitixError::PinMismatch),
        "未注入登记表时不得返回锁定，实际: {err}"
    );
    let _ = handle.join().unwrap();
}
