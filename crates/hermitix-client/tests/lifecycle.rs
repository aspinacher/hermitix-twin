//! 回环断言 ④：stop_media 幂等 + 线程 join 干净。
//! 覆盖：未 start 即 stop（Ok）/ 重复 start（InvalidArgument）/
//! 重复 stop（幂等、第二次即时返回）/ stop 后 active_threads 归 0 /
//! 正常 stop 不触发 on_session_lost / stop 后再 start（新生命周期）/
//! epoch 活值起点 = 握手纪元。

mod common;

use common::{handshake_pair, RecordingSink, SinkEvent};
use hermitix_client::MediaSession;
use hermitix_core::HermitixError;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn stop_is_idempotent_and_threads_join_clean() {
    let (_host_sock, _host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();

    let session = MediaSession::new(
        client_ctx.clone(),
        client_sock.clone(),
        host_addr.clone(),
        false,
    );
    // 未 start 即 stop：幂等 Ok（无线程可 join）。
    session.stop().expect("未 start 的 stop 亦应 Ok");
    assert_eq!(session.active_threads(), 0, "未启动无线程");

    // 活纪元起点 = 握手纪元（R4：非「恒 1 快照」的修正基线）。
    assert_eq!(session.epoch(), client_ctx.epoch as u64, "epoch 活值起点");

    let (sink_arc, rx) = RecordingSink::new();
    session
        .start(
            Arc::clone(&sink_arc) as Arc<dyn hermitix_client::MediaSink>,
            true,
        )
        .expect("start");
    assert_eq!(
        session.active_threads(),
        3,
        "start 后三线程（分发/音频/keepalive）"
    );

    // 重复 start = InvalidArgument（UDL 契约；用 matches 断言，不 unwrap_err）。
    let dup = session
        .start(
            Arc::clone(&sink_arc) as Arc<dyn hermitix_client::MediaSink>,
            true,
        )
        .expect_err("重复 start 必须拒绝");
    assert!(
        matches!(dup, HermitixError::InvalidArgument(_)),
        "重复 start 应为 InvalidArgument：{dup}"
    );
    assert_eq!(session.active_threads(), 3, "被拒的 start 不增线程");

    // 正常 stop：join 干净、计数归 0、不触发 on_session_lost。
    let t0 = Instant::now();
    session.stop().expect("stop");
    let first_stop = t0.elapsed();
    assert!(
        first_stop < Duration::from_secs(2),
        "stop 应快速 join（实得 {first_stop:?}）"
    );
    assert_eq!(session.active_threads(), 0, "stop 后线程全退");
    // 第二次 stop：幂等（句柄已 take，无 join 对象）且即时返回。
    let t1 = Instant::now();
    session.stop().expect("重复 stop 亦应 Ok");
    assert!(
        t1.elapsed() < Duration::from_millis(100),
        "重复 stop 应即时返回（实得 {:?}）",
        t1.elapsed()
    );
    let events = RecordingSink::drain(&rx);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SinkEvent::SessionLost { .. })),
        "正常 stop 不得报会话终断：{events:?}"
    );

    // stop 后再 start：新管线生命周期（停止标志复位）。
    session
        .start(
            Arc::clone(&sink_arc) as Arc<dyn hermitix_client::MediaSink>,
            false,
        )
        .expect("stop 后应可再 start");
    assert_eq!(session.active_threads(), 3);
    // 重启后输入通道仍可用（发送器在 new() 建，跨生命周期有效）。
    let seq = session
        .send_input(hermitix_core::InputEvent::MouseMove { nx: 0.1, ny: 0.1 })
        .expect("重启后 send_input");
    assert_eq!(seq, 0, "新会话生命周期 seq 从 0 起");
    session.stop().expect("收尾 stop");
    assert_eq!(session.active_threads(), 0);
}

#[test]
fn send_input_works_before_start_and_after_stop() {
    let (_host_sock, _host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let session = MediaSession::new(client_ctx, client_sock, host_addr, false);
    // 握手完成即可发输入（twin 语义：输入通道先于媒体线程建立）。
    let seq = session
        .send_input(hermitix_core::InputEvent::Key {
            key: "A".into(),
            down: true,
        })
        .expect("start 前 send_input");
    assert_eq!(seq, 0);
    session.stop().expect("stop");
    // stop 后发送器仍在（句柄未清）——壳侧语义上终态后不应再发，
    // 但核心不拒绝（与 twin 一致：句柄生命周期归调用方）。此处仅钉行为。
    let _ = session.send_input(hermitix_core::InputEvent::Key {
        key: "B".into(),
        down: true,
    });
}
