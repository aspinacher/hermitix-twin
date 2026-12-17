//! 应用窗口采集目标切换回环（AppTile 数据链路②c 客户端纵切片）：
//! MediaSession.start_app 发 CaptureTarget → 假主机经既有指令回执通道回
//! HostCommandReport（payload = 目标 echo JSON）→ 分发线程按 payload 形状
//! 入 start_app 待取槽 → start_app 受理返回。
//!
//! 覆盖：desktop 受理 / 主机拒收→Protocol（SES 泛化槽）/ 无应答→Network
//! （NET 泛化槽）/ 旧版本对端→Protocol 显式拒绝不空等 / 管线未启动→
//! InvalidArgument（SYS 泛化槽）。
//!
//! 假主机不跑 twin runtime——handshake_pair 夹具直驱 transport 收发器
//! （list_apps_loopback.rs 同源）：测的是客户端切片与线格式；主机侧逻辑
//! （窗口匹配 / 采集源切换 / io.rs 接线）由 hermitix-twin 的 hostcmd 单测与
//! runtime/tests_capture_target e2e 分别覆盖。

mod common;

use common::{handshake_pair, RecordingSink};
use hermitix_client::MediaSession;
use hermitix_core::{error_codes, HostCommand, HostCommandOutcome, HostCommandReport};
use hermitix_session::SessionContext;
use hermitix_transport::secure::{
    CommandFlow, CommandPacket, SecureCommandReceiver, SecureCommandSender,
};
use std::net::UdpSocket;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// 假主机：host_sock 收 CaptureTarget 回指定回执；其余包（keepalive 等）
/// 消费丢弃。限时退出，至多应答一次（测试场景 = 单次切换）。
fn spawn_fake_host(
    host_sock: Arc<UdpSocket>,
    host_ctx: SessionContext,
    client_addr: String,
    report: HostCommandReport,
) {
    thread::spawn(move || {
        let mut cmd_rx = SecureCommandReceiver::detached(host_ctx.clone(), CommandFlow::Command);
        let mut cmd_tx =
            SecureCommandSender::shared(host_sock.clone(), host_ctx.clone(), CommandFlow::Result);
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let timeout = deadline.saturating_duration_since(Instant::now());
            let _ = host_sock.set_read_timeout(Some(timeout.min(Duration::from_millis(100))));
            let mut buf = vec![0u8; 65535];
            match host_sock.recv_from(&mut buf) {
                Ok((n, _)) => {
                    if let Some(CommandPacket::Command(HostCommand::CaptureTarget { .. })) =
                        cmd_rx.feed_packet(&buf[..n])
                    {
                        let _ = cmd_tx.send_report(&report, &client_addr);
                        break;
                    }
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
    });
}

/// 起客户端会话（分发线程在线；start_app 的前置条件）。
fn start_session(
    client_sock: Arc<UdpSocket>,
    client_ctx: SessionContext,
    host_addr: String,
) -> MediaSession {
    let (sink_arc, _rx) = RecordingSink::new();
    let session = MediaSession::new(client_ctx, client_sock, host_addr, false);
    session
        .start(
            Arc::clone(&sink_arc) as Arc<dyn hermitix_client::MediaSink>,
            false,
        )
        .expect("start");
    session
}

#[test]
fn start_app_desktop_accepted_with_echo() {
    let (host_sock, host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let client_addr = client_sock
        .local_addr()
        .expect("client local_addr")
        .to_string();
    let report = HostCommandReport {
        outcome: HostCommandOutcome::Accepted,
        detail: "采集目标已切换：desktop".into(),
        code: 0,
        payload: Some(r#"{"app_id":"desktop"}"#.into()),
    };
    spawn_fake_host(host_sock, host_ctx, client_addr, report);
    let session = start_session(client_sock, client_ctx, host_addr);
    session.start_app("desktop").expect("desktop 切换必须受理");
    session.stop().expect("stop");
}

#[test]
fn start_app_host_rejection_maps_to_protocol_domain() {
    // 主机拒收（应用未运行或无可见窗口）→ 客户端归协议域（SES 泛化槽）。
    let (host_sock, host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let client_addr = client_sock
        .local_addr()
        .expect("client local_addr")
        .to_string();
    // ②c 路由契约：拒收回执也必须带 payload echo（对象形状）——分发线程只把
    // 带 payload 的回执路由进待取槽；无 payload 的拒收会被「消费即弃」丢弃，
    // 客户端只能空等到超时。假主机照实主机口径回显 app_id。
    let report = HostCommandReport {
        outcome: HostCommandOutcome::Unsupported,
        detail: "应用未运行或无可见窗口（记事本）".into(),
        code: error_codes::generic(error_codes::DOMAIN_SES),
        payload: Some(r#"{"app_id":"app-1"}"#.into()),
    };
    spawn_fake_host(host_sock, host_ctx, client_addr, report);
    let session = start_session(client_sock, client_ctx, host_addr);
    let err = session.start_app("app-1").expect_err("拒收必须报错");
    assert_eq!(
        err.code(),
        error_codes::generic(error_codes::DOMAIN_SES),
        "主机拒收必须归协议域：{err}",
    );
    session.stop().expect("stop");
}

#[test]
fn start_app_timeout_maps_to_network_domain() {
    // 假主机不应答（host_sock 只 bind 不读 = 旧版本对端丢包的同款表象）：
    // 5s 超时必须归网络域（NET 泛化槽）。
    let (_host_sock, _host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let session = start_session(client_sock, client_ctx, host_addr);
    let err = session.start_app("desktop").expect_err("无应答必须报错");
    assert_eq!(
        err.code(),
        error_codes::generic(error_codes::DOMAIN_NET),
        "超时必须归网络域：{err}",
    );
    session.stop().expect("stop");
}

#[test]
fn start_app_old_protocol_peer_rejected_without_waiting() {
    // 协商版本 < 当前（旧版本对端不识别 CaptureTarget，发了也只会被丢弃）：
    // 显式拒绝归协议域（SES 泛化槽），不得空等 5s——list_apps v2 门同口径。
    let (_host_sock, _host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let mut old_ctx = client_ctx;
    old_ctx.protocol_version = 1;
    let session = start_session(client_sock, old_ctx, host_addr);
    let started = Instant::now();
    let err = session
        .start_app("desktop")
        .expect_err("旧版本对端必须报错");
    assert_eq!(
        err.code(),
        error_codes::generic(error_codes::DOMAIN_SES),
        "旧版本对端必须归协议域：{err}",
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "必须显式拒绝，不得空等超时：{:?}",
        started.elapsed(),
    );
    session.stop().expect("stop");
}

#[test]
fn start_app_before_pipeline_start_is_invalid_argument() {
    // 管线未启动：分发线程不在线，无人收回执 → InvalidArgument（SYS 泛化槽）。
    let (_host_sock, _host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let session = MediaSession::new(client_ctx, client_sock, host_addr, false);
    let err = session.start_app("desktop").expect_err("未启动必须报错");
    assert_eq!(
        err.code(),
        error_codes::generic(error_codes::DOMAIN_SYS),
        "管线未启动必须归无效参数域：{err}",
    );
}
