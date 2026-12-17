//! 应用目录查询回环（AppTile 数据链路②b 客户端纵切片）：MediaSession.list_apps
//! 发 ListApps → 假主机经既有指令回执通道回 `Vec<AppEntry>` JSON
//! （HostCommandReport.payload）→ 分发线程入待取槽 → list_apps 解析返回
//! （逐字段一致 / 空目录 / 超时 → Network / 旧版本对端 → Protocol）。
//!
//! 假主机不跑 twin runtime——handshake_pair 夹具直驱 transport 收发器
//! （rotation_loopback.rs 同源）：测的是客户端切片与线格式；主机侧逻辑
//! （AppCatalog 读取 / io.rs 接线）由 hermitix-twin 的 hostcmd 单测与
//! runtime/tests_list_apps e2e 分别覆盖。

mod common;

use common::{handshake_pair, RecordingSink};
use hermitix_client::MediaSession;
use hermitix_core::{error_codes, AppEntry, HostCommand, HostCommandOutcome, HostCommandReport};
use hermitix_session::SessionContext;
use hermitix_transport::secure::{
    CommandFlow, CommandPacket, SecureCommandReceiver, SecureCommandSender,
};
use std::net::UdpSocket;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// 假主机：host_sock 收 ListApps 回指定 payload；其余包（keepalive 等）
/// 消费丢弃。限时退出，至多应答一次（测试场景 = 单次查询）。
fn spawn_fake_host(
    host_sock: Arc<UdpSocket>,
    host_ctx: SessionContext,
    client_addr: String,
    payload: String,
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
                    if let Some(CommandPacket::Command(HostCommand::ListApps)) =
                        cmd_rx.feed_packet(&buf[..n])
                    {
                        let report = HostCommandReport {
                            outcome: HostCommandOutcome::Accepted,
                            detail: "应用目录已回传".into(),
                            code: 0,
                            payload: Some(payload.clone()),
                        };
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

/// 起客户端会话（分发线程在线；list_apps 的前置条件）。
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
fn list_apps_returns_catalog_field_by_field() {
    let (host_sock, host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let client_addr = client_sock
        .local_addr()
        .expect("client local_addr")
        .to_string();
    let cwd = std::env::current_dir().unwrap();
    let game_exe = cwd.join("game.exe").to_string_lossy().into_owned();
    let editor_exe = cwd.join("editor.exe").to_string_lossy().into_owned();
    let art_png = cwd.join("art.png").to_string_lossy().into_owned();
    let apps = vec![
        AppEntry {
            id: "app-1".into(),
            name: "我的游戏".into(),
            // P10-A：command 与 exe_path 镜像恒同值（add/update 写入纪律）。
            command: Some(game_exe.clone()),
            working_dir: None,
            exe_path: game_exe,
            window_title_hint: Some("Game Window".into()),
            artwork_path: None,
        },
        AppEntry {
            id: "app-2".into(),
            name: "编辑器".into(),
            command: Some(editor_exe.clone()),
            working_dir: None,
            exe_path: editor_exe,
            window_title_hint: None,
            artwork_path: Some(art_png.clone()),
        },
    ];
    spawn_fake_host(
        host_sock,
        host_ctx,
        client_addr,
        serde_json::to_string(&apps).unwrap(),
    );
    let session = start_session(client_sock, client_ctx, host_addr);
    let got = session.list_apps().expect("list_apps 应成功");
    assert_eq!(got, apps, "回传目录必须与主机侧逐字段一致");
    // 单字段抽查（防整体相等断言掩盖字段级漂移）。
    assert_eq!(got[0].name, "我的游戏");
    assert_eq!(got[0].window_title_hint.as_deref(), Some("Game Window"));
    assert_eq!(
        got[1].artwork_path.as_deref(),
        Some(cwd.join("art.png").to_string_lossy().as_ref())
    );
    session.stop().expect("stop");
}

#[test]
fn list_apps_empty_catalog_returns_empty_list() {
    let (host_sock, host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let client_addr = client_sock
        .local_addr()
        .expect("client local_addr")
        .to_string();
    spawn_fake_host(host_sock, host_ctx, client_addr, "[]".to_string());
    let session = start_session(client_sock, client_ctx, host_addr);
    let got = session.list_apps().expect("空目录查询应成功");
    assert!(got.is_empty(), "空目录必须回空列表");
    session.stop().expect("stop");
}

#[test]
fn list_apps_timeout_maps_to_network_domain() {
    // 假主机不应答（host_sock 只 bind 不读 = 旧版本对端丢包的同款表象）：
    // 5s 超时必须归网络域（NET 泛化槽）。
    let (_host_sock, _host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let session = start_session(client_sock, client_ctx, host_addr);
    let err = session.list_apps().expect_err("无应答必须报错");
    assert_eq!(
        err.code(),
        error_codes::generic(error_codes::DOMAIN_NET),
        "超时必须归网络域：{err}",
    );
    session.stop().expect("stop");
}

#[test]
fn list_apps_old_protocol_peer_rejected_without_waiting() {
    // 协商版本 < 当前（旧版本对端不识别 ListApps，发了也只会被丢弃）：
    // 显式拒绝归协议域（SES 泛化槽），不得空等 5s——Chord/Touch v2 门同口径。
    let (_host_sock, _host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let mut old_ctx = client_ctx;
    old_ctx.protocol_version = 1;
    let session = start_session(client_sock, old_ctx, host_addr);
    let started = Instant::now();
    let err = session.list_apps().expect_err("旧版本对端必须报错");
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
