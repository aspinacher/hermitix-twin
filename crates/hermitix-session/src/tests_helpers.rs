//! 握手测试的公共辅助（规则 22 从 tests.rs 拆出）。
//!
//! 只有一个目的：让 tests.rs 与握手相关用例**共享**同一套起主机/握手辅助，
//! 不在两处各写一遍（改一处忘一处必漂移）。父模块私有项经 `use super::*` 可见。

use super::*;
use std::thread;
use std::time::Duration;

/// accept() 的完整返回（会话上下文 + 客户端设备名 + 主机声明的设备名）。
type AcceptResult = Result<(SessionContext, String, String)>;

/// 起一个主机握手线程（默认加密策略 ✓）—— 供握手类用例共享 ✓。
pub(crate) fn spawn_host(
    host_pin: &str,
    port: u16,
) -> (thread::JoinHandle<AcceptResult>, std::sync::Arc<UdpSocket>) {
    spawn_host_with_cipher(host_pin, port, hermitix_core::CipherChoice::Auto)
}

/// 启动带指定加密策略的主机，供真实 UDP 握手矩阵测试。
pub(crate) fn spawn_host_with_cipher(
    host_pin: &str,
    port: u16,
    cipher: hermitix_core::CipherChoice,
) -> (thread::JoinHandle<AcceptResult>, std::sync::Arc<UdpSocket>) {
    let responder = HandshakeResponder::with_pin(host_pin)
        .unwrap()
        .with_cipher_choice(cipher);
    let host_socket = std::sync::Arc::new(UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap());
    let sock = host_socket.clone();
    let handle = thread::spawn(move || responder.accept(&sock));
    thread::sleep(Duration::from_millis(30));
    (handle, host_socket)
}

pub(crate) fn do_handshake(
    host_pin: &str,
    client_pin: &str,
    port: u16,
) -> (SessionContext, SessionContext) {
    let (handle, _) = spawn_host(host_pin, port);
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_pin(client_pin).unwrap();
    let client_ctx = initiator
        .handshake(&client_socket, &format!("127.0.0.1:{port}"), "测试客户端")
        .unwrap();
    (client_ctx, handle.join().unwrap().unwrap().0)
}
