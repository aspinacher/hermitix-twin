//! 回环断言 ①+④（M3-T05 P1b）：start_media 后壳回调收 JPEG 帧（BGRA8 尺寸/中心像素）、
//! stop_media 幂等、重复 start = InvalidArgument、stop→start 重启；
//! epoch() 媒体启动后 = 活值（主机发起 §10 Rekey → 客户端纪元 1→2 漂移，证非握手快照）。
//!
//! 夹具复制自 hermitix-client/tests（真握手 + 合成帧），见 tests/common/mod.rs 头注。

mod common;

use common::{
    center_pixel, jpeg_frame, spawn_loopback_host, temp_identity_dir, FfiRecordingSink,
    HostSession, SharedSink, PIN,
};
use hermitix_bindings::HermitixFfiError;
use hermitix_core::error_codes;
use hermitix_crypto::IdentityKeypair;
use hermitix_transport::secure::rekey::RekeyPayload;
use hermitix_transport::secure::{CommandFlow, SecureCommandSender, SecureFrameSender};
use std::thread;
use std::time::{Duration, Instant};

const TOL: i32 = 16; // JPEG 软编纯色区域容差（quality 90 实测远小于此）。

#[test]
fn start_media_delivers_frames_stop_is_idempotent_and_restart_works() {
    // 门面路径：connect（真握手）→ start_media（FFI 回调对象经 SinkForwarder 入管线）。
    let (host_sock, host_addr, accept_rx) = spawn_loopback_host();
    let session = hermitix_bindings::connect(
        host_addr.clone(),
        PIN.into(),
        temp_identity_dir("media-lifecycle-1"),
    )
    .expect("回环握手应成功");
    let HostSession {
        ctx: host_ctx,
        client_addr,
    } = accept_rx.recv().expect("host accept 应完成");

    // 启动前 epoch = 握手纪元（R4 口径的前半）。
    assert_eq!(session.epoch(), 1, "媒体启动前 epoch = 握手纪元");

    // Host：同一 socket 发 2 帧纯色 JPEG（fid 1/2），50ms 间隔。
    let frames = vec![(64u32, 48u32, 200u8, 30u8, 40u8), (32, 24, 40, 200, 60)];
    let host = thread::spawn(move || {
        let mut sender = SecureFrameSender::shared(host_sock.clone(), host_ctx.clone());
        for (w, h, r, g, b) in &frames {
            let payload = jpeg_frame(*w, *h, *r, *g, *b);
            let (fid, _chunks) = sender
                .send_frame(&payload, &client_addr)
                .expect("发送视频帧");
            assert!(fid > 0);
            thread::sleep(Duration::from_millis(50));
        }
        // 在途余量：等客户端收完再退。
        thread::sleep(Duration::from_millis(300));
    });

    let (sink_arc, rx) = FfiRecordingSink::new();
    session
        .start_media(Box::new(SharedSink(sink_arc.clone())), false)
        .expect("start_media 应成功");

    // 重复 start = InvalidArgument（MediaSession::start 契约，设计 §2.2）。
    let dup = session
        .start_media(Box::new(SharedSink(sink_arc.clone())), false)
        .unwrap_err();
    assert!(
        matches!(dup, HermitixFfiError::InvalidArgument { .. })
            && dup.code() == error_codes::generic(error_codes::DOMAIN_SYS),
        "重复 start_media 应回 InvalidArgument（0xA00F）：{dup}",
    );

    let deadline = Instant::now() + Duration::from_secs(8);
    // 帧 1：64x48 红（200,30,40）。
    let (fid1, w1, h1, bgra1) = FfiRecordingSink::wait_video(&rx, deadline).expect("应收到第 1 帧");
    assert_eq!((w1, h1), (64, 48), "尺寸与源帧一致");
    assert_eq!(bgra1.len(), 64 * 48 * 4, "BGRA8 缓冲 = w*h*4");
    let [bb, bg, br, ba] = center_pixel(&bgra1, w1, h1);
    assert!(
        (br as i32 - 200).abs() <= TOL && (bb as i32 - 40).abs() <= TOL && (ba == 255),
        "BGRA 通道序正确（红帧 R 高 B 低 A=255）：got [{bb},{bg},{br},{ba}]",
    );
    // 帧 2：32x24 绿。
    let (fid2, w2, h2, bgra2) = FfiRecordingSink::wait_video(&rx, deadline).expect("应收到第 2 帧");
    assert_eq!((w2, h2), (32, 24));
    let [bb2, bg2, br2, _] = center_pixel(&bgra2, w2, h2);
    assert!(
        (bg2 as i32 - 200).abs() <= TOL && (br2 as i32 - 40).abs() <= TOL,
        "帧 2 绿色中心像素：got [{bb2},{bg2},{br2}]",
    );
    assert!(fid1 < fid2, "frame_id 单调：{fid1} < {fid2}");
    assert_eq!((fid1, fid2), (1, 2), "线帧号与发送序一致");

    // stop_media 幂等：第二次调用同样 Ok（join 已完成，无副作用）。
    session.stop_media().expect("stop_media 应成功");
    session.stop_media().expect("stop_media 幂等（第二次）");
    host.join().expect("host 线程 panic");

    // stop/join 之后回调不再触发（sink.rs 契约）：短暂窗口内无新事件。
    thread::sleep(Duration::from_millis(300));
    let late = FfiRecordingSink::drain(&rx);
    assert!(late.is_empty(), "stop_media 后不得再有回调：{late:?}",);

    // stop→start 可重启（新管线生命周期；MediaSession 契约）：再 start 不应报重复。
    session
        .start_media(Box::new(SharedSink(sink_arc.clone())), false)
        .expect("stop 后再次 start_media 应成功");
    session.stop_media().expect("收尾 stop");
}

#[test]
fn epoch_is_live_value_after_media_start() {
    let (host_sock, host_addr, accept_rx) = spawn_loopback_host();
    let session = hermitix_bindings::connect(
        host_addr.clone(),
        PIN.into(),
        temp_identity_dir("media-lifecycle-2"),
    )
    .expect("回环握手应成功");
    let HostSession {
        ctx: host_ctx,
        client_addr,
    } = accept_rx.recv().expect("host accept 应完成");

    assert_eq!(session.epoch(), 1, "启动前 epoch = 握手纪元");
    let (sink_arc, rx) = FfiRecordingSink::new();
    session
        .start_media(Box::new(SharedSink(sink_arc.clone())), false)
        .expect("start_media 应成功");
    // 启动后、无轮换：活值 = 握手纪元（起点一致）。
    assert_eq!(session.epoch(), 1, "启动后无轮换 epoch 仍为 1（活值起点）");

    // 主机发起 §10 轮换：Rekey 请求（epoch=2 + 主机临时公钥）经命令通道（Result 方向）
    // 下行 → 客户端分发线程校验 → 生成临时身份派生新钥 → 回 RekeyAck → apply_switch
    // 更新活纪元（hermitix-client dispatch.rs 主机发起分支）。
    let host_eph = IdentityKeypair::generate().expect("主机轮换临时身份");
    let payload = RekeyPayload {
        epoch: 2,
        new_pub: host_eph.public_bytes(),
        switch_at_seq: 1,
    };
    let mut cmd =
        SecureCommandSender::shared(host_sock.clone(), host_ctx.clone(), CommandFlow::Result);
    cmd.send_rekey_to_client(&payload.to_hex(), &client_addr)
        .expect("发送主机 Rekey 请求");

    // 轮询等客户端切换（分发线程收包 → 应答 → apply_switch 更新活纪元）。
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.epoch() != 2 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        session.epoch(),
        2,
        "epoch() 必须随 §10 轮换漂移为活值（R4：非握手快照）",
    );

    session.stop_media().expect("收尾 stop");
    let _ = rx.try_recv();
}
