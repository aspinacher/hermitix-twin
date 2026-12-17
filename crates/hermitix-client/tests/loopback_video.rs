//! 回环断言 ①：JPEG 帧 → sink 收 BGRA8 且 w/h 正确、frame_id 单调；
//! 另覆盖 frame_id 跳变丢帧计数与多分片重组（e2e_closed_loop tag_payload 合成帧模式，
//! 但走真实握手 + MediaSession 全管线，而非手搓收发）。

mod common;

use common::{
    center_pixel, distinct_values, handshake_pair, jpeg_frame, jpeg_frame_multichunk, RecordingSink,
};
use hermitix_client::MediaSession;
use hermitix_transport::secure::SecureFrameSender;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const TOL: i32 = 16; // JPEG 软编纯色区域容差（quality 90 实测远小于此）。

#[test]
fn jpeg_frames_reach_sink_with_size_and_monotonic_ids() {
    let (host_sock, host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let client_addr = client_sock
        .local_addr()
        .expect("client local_addr")
        .to_string();
    let sink = RecordingSink::new();
    let (sink_arc, rx) = sink;

    // Host：同一 socket 发 3 帧纯色 JPEG（fid 1/2/3），50ms 间隔。
    let frames = vec![
        (64u32, 48u32, 200u8, 30u8, 40u8),
        (32, 24, 40, 200, 60),
        (96, 64, 50, 60, 200),
    ];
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

    let session = MediaSession::new(client_ctx, client_sock.clone(), host_addr.clone(), false);
    session
        .start(
            Arc::clone(&sink_arc) as Arc<dyn hermitix_client::MediaSink>,
            false,
        )
        .expect("start");

    let deadline = Instant::now() + Duration::from_secs(8);
    // 帧 1：64x48 红（200,30,40）。
    let (fid1, w1, h1, bgra1) = RecordingSink::wait_video(&rx, deadline).expect("应收到第 1 帧");
    assert_eq!((w1, h1), (64, 48), "尺寸与源帧一致");
    assert_eq!(bgra1.len(), 64 * 48 * 4, "BGRA8 缓冲 = w*h*4");
    let [bb, bg, br, ba] = center_pixel(&bgra1, w1, h1);
    assert!(
        (br as i32 - 200).abs() <= TOL && (bb as i32 - 40).abs() <= TOL && (ba == 255),
        "BGRA 通道序正确（红帧 R 高 B 低 A=255）：got [{bb},{bg},{br},{ba}]"
    );
    // 帧 2：32x24 绿。
    let (fid2, w2, h2, bgra2) = RecordingSink::wait_video(&rx, deadline).expect("应收到第 2 帧");
    assert_eq!((w2, h2), (32, 24));
    let [bb2, bg2, br2, _] = center_pixel(&bgra2, w2, h2);
    assert!(
        (bg2 as i32 - 200).abs() <= TOL && (br2 as i32 - 40).abs() <= TOL,
        "帧 2 绿色中心像素：got [{bb2},{bg2},{br2}]"
    );
    // 帧 3：96x64 蓝。
    let (fid3, w3, h3, bgra3) = RecordingSink::wait_video(&rx, deadline).expect("应收到第 3 帧");
    assert_eq!((w3, h3), (96, 64));
    let [bb3, _, br3, _] = center_pixel(&bgra3, w3, h3);
    assert!(
        (bb3 as i32 - 200).abs() <= TOL && (br3 as i32 - 50).abs() <= TOL,
        "帧 3 蓝色中心像素：got [{bb3},{br3}]"
    );
    // frame_id 单调（发送器从 1 起编）。
    assert!(
        fid1 < fid2 && fid2 < fid3,
        "frame_id 单调：{fid1} < {fid2} < {fid3}"
    );
    assert_eq!((fid1, fid2, fid3), (1, 2, 3), "线帧号与发送序一致");

    let stats = session.stats();
    assert_eq!(stats.frames_decoded, 3, "解码帧计数");
    assert_eq!(stats.frames_lost, 0, "无跳变则零丢帧");
    assert!(stats.video_packets >= 3, "视频数据报计数（含分片）");

    session.stop().expect("stop");
    host.join().expect("host 线程 panic");
    let _ = rx.try_recv();
}

/// 转发代理：把收到的数据报转发给 client_addr，但**丢弃指定视频帧号的全部分片**
/// （模拟在途整帧丢失——发送器帧号自动连续，跳号只能在线路上造）。
/// 视频分片头：HXS1(4) | stream(1)=0 | fid(8 BE)。返回（代理地址, 停止标志, 线程句柄）。
fn spawn_drop_proxy(
    client_addr: String,
    drop_fid: u64,
) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let proxy = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("proxy bind"));
    let proxy_addr = proxy.local_addr().expect("proxy local_addr").to_string();
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let p = proxy.clone();
    let h = thread::spawn(move || {
        let mut buf = vec![0u8; 65535];
        let _ = p.set_read_timeout(Some(Duration::from_millis(100)));
        while !s.load(Ordering::Relaxed) {
            let (n, from) = match p.recv_from(&mut buf) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let is_video_of_drop_fid = n > 13
                && buf[..4] == *b"HXS1"
                && buf[4] == 0
                && u64::from_be_bytes(buf[5..13].try_into().expect("fid 切片")) == drop_fid;
            if is_video_of_drop_fid {
                continue; // 整帧分片全部吞掉 → 客户端重组窗超时清除 → 计丢帧。
            }
            let _ = p.send_to(&buf[..n], &client_addr);
            let _ = from; // 源地址不校验（feed_packet 不依赖来源）。
        }
    });
    (proxy_addr, stop, h)
}

#[test]
fn frame_id_gap_counts_lost_and_multichunk_reassembles() {
    let (host_sock, host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let client_addr = client_sock
        .local_addr()
        .expect("client local_addr")
        .to_string();
    let (sink_arc, rx) = RecordingSink::new();

    // 丢帧代理架在 host→client 之间：fid 3 的分片全丢。
    let (proxy_addr, proxy_stop, proxy_thread) = spawn_drop_proxy(client_addr.clone(), 3);

    // 发送 fid 1、2、3（被丢）、4（多分片大帧）。
    let send_target = proxy_addr.clone();
    let host = thread::spawn(move || {
        let mut sender = SecureFrameSender::shared(host_sock.clone(), host_ctx.clone());
        for (w, h, r) in [(32u32, 32u32, 220u8), (32, 32, 30), (32, 32, 220)] {
            let payload = jpeg_frame(w, h, r, 30, 40);
            sender.send_frame(&payload, &send_target).expect("发送");
            thread::sleep(Duration::from_millis(30));
        }
        // 大帧：渐变图，载荷跨多分片 → 重组路径。
        let big = jpeg_frame_multichunk(240, 160);
        sender.send_frame(&big, &send_target).expect("发送大帧");
        thread::sleep(Duration::from_millis(400));
    });

    let session = MediaSession::new(client_ctx, client_sock.clone(), host_addr.clone(), false);
    session
        .start(
            Arc::clone(&sink_arc) as Arc<dyn hermitix_client::MediaSink>,
            false,
        )
        .expect("start");

    let deadline = Instant::now() + Duration::from_secs(8);
    let mut fids = Vec::new();
    let mut big: Option<(u64, u32, u32, Vec<u8>)> = None;
    while (fids.len() < 2 || big.is_none()) && Instant::now() < deadline {
        if let Some(v) = RecordingSink::wait_video(&rx, Instant::now() + Duration::from_millis(500))
        {
            if v.1 == 240 && v.2 == 160 {
                big = Some(v);
            } else {
                fids.push(v.0);
            }
        }
    }
    assert_eq!(fids, vec![1, 2], "fid 3 被代理丢弃，只余 1、2");
    assert!(fids.windows(2).all(|w| w[0] < w[1]), "收到的 frame_id 单调");
    let (big_fid, w, h, bgra) = big.expect("多分片大帧（fid 4）应重组成功");
    assert_eq!(big_fid, 4, "大帧线帧号 = 4（3 缺失不影响后续帧）");
    assert_eq!((w, h), (240, 160), "大帧尺寸");
    assert_eq!(bgra.len(), 240 * 160 * 4);
    assert!(
        distinct_values(&bgra) >= 8,
        "大帧内容非纯色（重组+软解有效）：distinct={}",
        distinct_values(&bgra)
    );
    let stats = session.stats();
    assert_eq!(stats.frames_lost, 1, "frame_id 跳变 2→4 计 1 次丢帧");
    assert_eq!(stats.frames_decoded, 3, "到达的 3 帧全部解码");

    session.stop().expect("stop");
    proxy_stop.store(true, Ordering::Relaxed);
    host.join().expect("host 线程 panic");
    let _ = proxy_thread.join();
    let _ = rx.try_recv();
}
