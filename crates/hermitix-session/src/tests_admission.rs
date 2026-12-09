//! 接入门（R-27 / 协议 §12）的单元测试。
//!
//! 锁死：门命中 → 客户端在握手阶段被**明确拒绝**（带稳定错误码），而不是只等一个超时。

use super::*;
use std::sync::Arc;

/// 正例：接入门命中 → 客户端拿到带错误码的拒绝（不是超时）。
#[test]
fn admission_gate_rejects_before_handshake() {
    let host = HandshakeResponder::with_pin("123456").expect("构造握手应答方失败");
    let host = host.with_admission_gate(Arc::new(|_pk: &[u8; 32]| {
        Some((0x900F, "只读观看者已满 4 路".to_string()))
    }));
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").expect("绑定应答端口失败");
    let addr = sock.local_addr().expect("取应答地址失败");
    let responder = std::thread::spawn(move || host.accept(&sock));
    let client_sock = std::net::UdpSocket::bind("127.0.0.1:0").expect("绑定客户端端口失败");
    let initiator = HandshakeInitiator::with_pin("123456").expect("构造握手发起方失败");
    let err = match initiator.handshake(&client_sock, &addr.to_string(), "第 5 个观看者") {
        Ok(_) => panic!("命中接入门时必须被拒绝"),
        Err(e) => e,
    };
    assert!(
        matches!(err, HermitixError::Protocol(_)),
        "必须是协议拒绝（带原因与码）：{err:?}"
    );
    assert!(
        err.to_string().contains("0x900F"),
        "拒绝必须带稳定错误码：{err}"
    );
    let _ = responder.join();
}

/// 反例：门不放行 → 握手照常完成（门不得误伤正常路径）。
#[test]
fn admission_gate_allows_when_not_triggered() {
    let host = HandshakeResponder::with_pin("123456").expect("构造握手应答方失败");
    let host = host.with_admission_gate(Arc::new(|_pk: &[u8; 32]| None));
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").expect("绑定应答端口失败");
    let addr = sock.local_addr().expect("取应答地址失败");
    let responder = std::thread::spawn(move || host.accept(&sock));
    let client_sock = std::net::UdpSocket::bind("127.0.0.1:0").expect("绑定客户端端口失败");
    let initiator = HandshakeInitiator::with_pin("123456").expect("构造握手发起方失败");
    let outcome = initiator
        .handshake(&client_sock, &addr.to_string(), "正常客户端")
        .is_ok();
    let _ = responder.join();
    assert!(outcome, "门不放行时握手必须成功");
}
