//! 回环断言 ②：音频帧按 10ms 节拍到达（欠载 = 全零静音帧）。
//! 合成 Host 经 SecureAudioSender 发 5 帧定长 PCM → 客户端 MediaSession
//! 音频线程抖动缓冲起播后按 10ms 节拍投递；host 停发后欠载补静音。
//! 另断言 seq 连续（投递时钟 = 首帧 seq + 投递序号）与 PCM 内容逐字节一致。

mod common;

use common::{audio_frame_bytes, handshake_pair, RecordingSink, SinkEvent};
use hermitix_audio::{frame_to_bytes, AUDIO_FRAME_BYTES, AUDIO_FRAME_SAMPLES};
use hermitix_client::MediaSession;
use hermitix_transport::secure::SecureAudioSender;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const HOST_FRAMES: usize = 5;

#[test]
fn audio_frames_arrive_at_10ms_tick_with_silence_underrun() {
    let (host_sock, host_ctx, client_sock, client_ctx, host_addr) = handshake_pair();
    let client_addr = client_sock
        .local_addr()
        .expect("client local_addr")
        .to_string();
    let (sink_arc, rx) = RecordingSink::new();

    // Host：10ms 节拍发 5 帧（marker 0..4），随后停发（客户端应欠载补静音）。
    let host = thread::spawn(move || {
        let mut sender = SecureAudioSender::shared(host_sock.clone(), host_ctx.clone());
        for i in 0..HOST_FRAMES {
            let pcm = audio_frame_bytes(i as i16);
            assert_eq!(pcm.len(), AUDIO_FRAME_BYTES, "音频帧定长 1920B");
            let (seq, _chunks) = sender.send_frame(&pcm, &client_addr).expect("发送音频帧");
            assert_eq!(seq, i as u64 + 1, "音频线 seq 从 1 起编");
            thread::sleep(Duration::from_millis(10));
        }
        // 在途余量：等客户端把欠载静音也投出来。
        thread::sleep(Duration::from_millis(500));
    });

    let session = MediaSession::new(client_ctx, client_sock.clone(), host_addr.clone(), false);
    session
        .start(
            Arc::clone(&sink_arc) as Arc<dyn hermitix_client::MediaSink>,
            true,
        )
        .expect("start");

    // 收 450ms：预填充 30ms + 5 真帧 + 欠载静音若干。
    let collect_until = Instant::now() + Duration::from_millis(450);
    let mut audio: Vec<(u64, Vec<u8>, Instant)> = Vec::new();
    while Instant::now() < collect_until {
        let timeout = collect_until.saturating_duration_since(Instant::now());
        if timeout.is_zero() {
            break;
        }
        match rx.recv_timeout(timeout.min(Duration::from_millis(50))) {
            Ok(SinkEvent::AudioFrame { seq, pcm, at }) => audio.push((seq, pcm, at)),
            Ok(SinkEvent::SessionLost { code, message }) => {
                panic!("音频回环不应终断: 0x{code:04X} {message}")
            }
            Ok(_) => {}
            Err(_) => {}
        }
    }
    session.stop().expect("stop");
    // 排空收尾窗（收集循环结束 → stop 之间可能又投了几帧）：
    // stop 后线程已 join，channel 内容即全量投递记录，统计对比才一致。
    for ev in RecordingSink::drain(&rx) {
        if let SinkEvent::AudioFrame { seq, pcm, at } = ev {
            audio.push((seq, pcm, at));
        }
    }
    host.join().expect("host 线程 panic");
    assert!(!audio.is_empty(), "应收到音频帧");

    // seq 连续：从首帧线 seq（=1）起，逐帧 +1（欠载/空洞补静音也前进）。
    for (i, (seq, _, _)) in audio.iter().enumerate() {
        assert_eq!(*seq, 1 + i as u64, "投递 seq 连续（第 {i} 拍）");
    }

    // 真帧（非全零）与欠载静音（全零）分界。
    let is_silence = |pcm: &Vec<u8>| pcm.iter().all(|&b| b == 0);
    let real: Vec<&(u64, Vec<u8>, Instant)> =
        audio.iter().filter(|(_, p, _)| !is_silence(p)).collect();
    let silent: Vec<&(u64, Vec<u8>, Instant)> =
        audio.iter().filter(|(_, p, _)| is_silence(p)).collect();
    assert_eq!(
        real.len(),
        HOST_FRAMES,
        "host 发的 {} 真帧全部到达（实际 {}，静音帧不计）",
        HOST_FRAMES,
        real.len()
    );
    assert!(
        !silent.is_empty(),
        "host 停发后应欠载补静音（实得 {} 帧静音）",
        silent.len()
    );
    // 静音帧必须在真帧之后（停发之后才欠载）。
    let last_real_at = real.last().expect("有真帧").2;
    assert!(
        silent.iter().all(|(_, _, at)| *at >= last_real_at),
        "欠载静音不早于末真帧"
    );

    // 真帧内容逐字节一致（抖动缓冲不改样本；乱序/空洞在 5 帧连发下不触发）。
    for (i, (_, pcm, _)) in real.iter().enumerate() {
        let expected = frame_to_bytes(
            &(0..AUDIO_FRAME_SAMPLES)
                .map(|j| (((j as i32 % 512) - 256) as i16).wrapping_add(i as i16))
                .collect::<Vec<i16>>(),
        );
        assert_eq!(pcm.len(), AUDIO_FRAME_BYTES, "投递帧定长 1920B");
        assert_eq!(pcm, &expected, "真帧 {i} PCM 内容与源一致");
    }

    // 10ms 节拍：相邻投递间隔 ≥7ms（10ms tick 的调度容差），
    // 且总跨度 ≈ 帧数 × 10ms（不多投也不少投）。
    for w in audio.windows(2) {
        let gap = w[1].2.duration_since(w[0].2);
        assert!(
            gap >= Duration::from_millis(7),
            "相邻投递间隔应 ≈10ms（实得 {gap:?}）"
        );
    }
    let span = audio.last().expect("有帧").2.duration_since(audio[0].2);
    let per_frame = span.as_secs_f64() / (audio.len() - 1) as f64 * 1000.0;
    assert!(
        (8.0..=16.0).contains(&per_frame),
        "平均节拍应 ≈10ms/帧（实得 {per_frame:.2}ms，{} 帧跨 {span:?}）",
        audio.len()
    );

    // 统计：投递帧数与欠载/水位一致。
    let stats = session.stats();
    assert_eq!(
        stats.audio_frames as usize,
        audio.len(),
        "统计 audio_frames"
    );
    assert!(
        stats.audio_underruns >= silent.len() as u64,
        "欠载计数覆盖静音帧"
    );
}
