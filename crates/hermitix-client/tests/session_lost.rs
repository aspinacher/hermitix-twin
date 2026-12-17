//! 回环断言 ⑤：会话终断触发 on_session_lost。
//!
//! 触发路径（两条，先到者算）：
//! a. 主机 socket 关闭后客户端发包 → Windows 对无连接 UDP socket 回
//!    WSAECONNRESET（ICMP 端口不可达记在发包 socket 的下一次 recv 上，
//!    twin router.rs:144-156 容忍的同一现象）→ 分发线程 recv Err → 终断；
//! b. 兜底：看门狗——从未出首帧超 10s（FIRST_FRAME_TIMEOUT）拆会话。
//! 断言：on_session_lost 恰一次、码属网络域（0x8xxx）、文案非空；
//! 终断后 stop 仍幂等 Ok（join 残留的音频/keepalive 线程）。

mod common;

use common::{handshake_pair, RecordingSink, SinkEvent};
use hermitix_client::MediaSession;
use hermitix_core::error_codes;
use hermitix_core::InputEvent;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn host_socket_close_triggers_session_lost() {
    let (host_sock, host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let client_addr = client_sock
        .local_addr()
        .expect("client local_addr")
        .to_string();
    let (sink_arc, rx) = RecordingSink::new();

    let session = MediaSession::new(client_ctx, client_sock.clone(), host_addr.clone(), false);
    session
        .start(
            Arc::clone(&sink_arc) as Arc<dyn hermitix_client::MediaSink>,
            false,
        )
        .expect("start");

    // 等分发线程就绪（首个 recv 超时窗过去），再关主机 socket。
    thread_sleep(300);
    drop(host_sock); // 主机 socket 关闭：此后对端包 → ICMP 端口不可达。
    let _ = &host_ctx; // ctx 仅为握手产物保留（关闭后不再使用）。
    let _ = &client_addr;

    // 戳一下：发包触发 ICMP 回声（keepalive 2s 兜底也会戳）。
    let _ = session.send_input(InputEvent::MouseMove { nx: 0.5, ny: 0.5 });

    // 等 on_session_lost：ICMP 路径预期 <2s；最坏兜底看门狗 10s → 预算 13s。
    let deadline = Instant::now() + Duration::from_secs(13);
    let mut lost: Option<(u16, String)> = None;
    let mut lost_count = 0;
    while Instant::now() < deadline && lost.is_none() {
        let timeout = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(timeout.min(Duration::from_millis(100))) {
            Ok(SinkEvent::SessionLost { code, message }) => {
                lost_count += 1;
                lost = Some((code, message));
            }
            Ok(_) => {}
            Err(_) => {}
        }
    }
    let (code, message) = lost.expect("会话终断应触发 on_session_lost（ICMP 或看门狗）");
    assert_eq!(lost_count, 1, "on_session_lost 恰一次");
    assert_eq!(
        error_codes::domain_of(code),
        error_codes::DOMAIN_NET,
        "终断码属网络域 0x8xxx：0x{code:04X}"
    );
    assert!(!message.is_empty(), "终断文案非空");

    // 终断后管线线程已随 session_done 退出；stop 幂等收尾。
    session.stop().expect("终断后 stop 仍 Ok");
    assert_eq!(session.active_threads(), 0, "终断+stop 后无线程残留");
}

fn thread_sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}
