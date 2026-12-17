//! bindings 级 FFI 投递补测（P2，M3-T05 后续）：三个壳回调通道的回环投递断言——
//! ① on_audio_frame：1920B 定长帧、seq 连续、PCM 逐字节一致、停发欠载=全零静音；
//! ② on_input_nack：主机 Nack → 壳回调收 seq/reason/code；
//! ③ on_session_lost：主机关 socket → 回调恰一次、码属 NET 域（0x8xxx）。
//!
//! 夹具与 hermitix-client/tests 同源（见 tests/common/mod.rs 头注）：真握手 +
//! 合成帧/合成音频图案；本文件只新增 tests/ 文件，不改 src 与 Cargo.toml——
//! 音频图案因此本地复刻（hermitix-audio format.rs 契约：960 i16 LE = 1920B）。

mod common;

use common::{
    spawn_loopback_host, temp_identity_dir, FfiRecordingSink, HostSession, SharedSink, SinkEvent,
    PIN,
};
use hermitix_bindings::{InputDto, InputKind};
use hermitix_core::error_codes;
use hermitix_transport::secure::{SecureAudioSender, SecureNackSender};
use std::thread;
use std::time::{Duration, Instant};

/// 音频传输帧契约（hermitix-audio format.rs 同源）：48kHz 立体声 i16 × 10ms。
const AUDIO_FRAME_SAMPLES: usize = 960;
const AUDIO_FRAME_BYTES: usize = AUDIO_FRAME_SAMPLES * 2; // 1920B

/// 合成音频帧：与 hermitix-client/tests/loopback_audio.rs 的 audio_frame_bytes 同图案
/// （锯齿基波 + marker 整体偏移，每帧可区分）；i16 LE 序列化同 frame_to_bytes。
fn synthetic_audio_frame(marker: i16) -> Vec<u8> {
    let mut out = Vec::with_capacity(AUDIO_FRAME_BYTES);
    for i in 0..AUDIO_FRAME_SAMPLES {
        let s = (((i as i32 % 512) - 256) as i16).wrapping_add(marker);
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// 全零 DTO 起点（各用例只填关心的字段；与 input_mapping.rs 同款）。
fn mouse_dto(nx: f32, ny: f32) -> InputDto {
    InputDto {
        kind: InputKind::mouse_move,
        nx,
        ny,
        button: 0,
        down: false,
        dx: 0,
        dy: 0,
        key: None,
        mods: 0,
        phase: None,
        touch_id: 0,
        touch_phase: None,
        pressure: 0.0,
    }
}

#[test]
fn on_audio_frame_delivers_1920b_pcm_contiguous_seq_and_silence_underrun() {
    // 门面路径：connect（真握手）→ start_media(audio=true) → 主机发合成音频帧。
    let (host_sock, host_addr, accept_rx) = spawn_loopback_host();
    let session = hermitix_bindings::connect(
        host_addr.clone(),
        PIN.into(),
        temp_identity_dir("ffi-delivery-1"),
    )
    .expect("回环握手应成功");
    let HostSession {
        ctx: host_ctx,
        client_addr,
    } = accept_rx.recv().expect("host accept 应完成");

    // Host：10ms 节拍发 5 帧（marker 0..4），随后停发（客户端应欠载补静音）。
    const HOST_FRAMES: usize = 5;
    let host = thread::spawn(move || {
        let mut sender = SecureAudioSender::shared(host_sock.clone(), host_ctx.clone());
        for i in 0..HOST_FRAMES {
            let pcm = synthetic_audio_frame(i as i16);
            assert_eq!(pcm.len(), AUDIO_FRAME_BYTES, "音频帧定长 1920B");
            let (seq, _chunks) = sender.send_frame(&pcm, &client_addr).expect("发送音频帧");
            assert_eq!(seq, i as u64 + 1, "音频线 seq 从 1 起编");
            thread::sleep(Duration::from_millis(10));
        }
        // 在途余量：等客户端把欠载静音也投出来。
        thread::sleep(Duration::from_millis(500));
    });

    let (sink_arc, rx) = FfiRecordingSink::new();
    session
        .start_media(Box::new(SharedSink(sink_arc.clone())), true)
        .expect("start_media 应成功");

    // 收 450ms：预填充 30ms + 5 真帧 + 欠载静音若干（loopback_audio.rs 同口径）。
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
    session.stop_media().expect("收尾 stop");
    // 排空收尾窗（收集循环结束 → stop 之间可能又投了几帧）：stop 后线程已 join，
    // channel 内容即全量投递记录。
    for ev in FfiRecordingSink::drain(&rx) {
        if let SinkEvent::AudioFrame { seq, pcm, at } = ev {
            audio.push((seq, pcm, at));
        }
    }
    host.join().expect("host 线程 panic");
    assert!(!audio.is_empty(), "应收到音频帧");

    // ① 定长：每条投递帧都是 1920B。
    for (seq, pcm, _) in &audio {
        assert_eq!(
            pcm.len(),
            AUDIO_FRAME_BYTES,
            "投递帧定长 1920B（seq {seq}）",
        );
    }
    // ② seq 连续：从首帧线 seq（=1）起，逐帧 +1（欠载/空洞补静音也前进）。
    for (i, (seq, _, _)) in audio.iter().enumerate() {
        assert_eq!(*seq, 1 + i as u64, "投递 seq 连续（第 {i} 拍）");
    }

    // ③ 内容：真帧（非全零）逐字节与源一致；欠载 = 全零静音帧且晚于末真帧。
    let is_silence = |pcm: &Vec<u8>| pcm.iter().all(|&b| b == 0);
    let real: Vec<&(u64, Vec<u8>, Instant)> =
        audio.iter().filter(|(_, p, _)| !is_silence(p)).collect();
    let silent: Vec<&(u64, Vec<u8>, Instant)> =
        audio.iter().filter(|(_, p, _)| is_silence(p)).collect();
    assert_eq!(
        real.len(),
        HOST_FRAMES,
        "host 发的 {HOST_FRAMES} 真帧全部到达（实际 {}，静音帧不计）",
        real.len(),
    );
    for (i, (_, pcm, _)) in real.iter().enumerate() {
        assert_eq!(
            *pcm,
            synthetic_audio_frame(i as i16),
            "真帧 {i} PCM 内容与源逐字节一致",
        );
    }
    assert!(
        !silent.is_empty(),
        "host 停发后应欠载补静音（实得 {} 帧静音）",
        silent.len(),
    );
    let last_real_at = real.last().expect("有真帧").2;
    assert!(
        silent.iter().all(|(_, _, at)| *at >= last_real_at),
        "欠载静音不早于末真帧",
    );
}

#[test]
fn on_input_nack_delivers_seq_reason_and_code() {
    let (host_sock, host_addr, accept_rx) = spawn_loopback_host();
    let session = hermitix_bindings::connect(
        host_addr.clone(),
        PIN.into(),
        temp_identity_dir("ffi-delivery-2"),
    )
    .expect("回环握手应成功");
    let HostSession {
        ctx: host_ctx,
        client_addr,
    } = accept_rx.recv().expect("host accept 应完成");

    let (sink_arc, rx) = FfiRecordingSink::new();
    session
        .start_media(Box::new(SharedSink(sink_arc.clone())), false)
        .expect("start_media 应成功");

    // 先发一条真实输入（线 seq 从 0 起）——Nack 的 seq 要有真实关联对象。
    let wire_seq = session
        .send_input(mouse_dto(0.5, 0.5))
        .expect("send_input 应成功");
    assert_eq!(wire_seq, 0, "首条显式输入线 seq 从 0 起");

    // 主机拒收回 Nack（loopback_input.rs 同款构造：权限拒收域码 0xA002）。
    let mut nack = SecureNackSender::shared(host_sock.clone(), host_ctx.clone());
    nack.send_nack_with_code(wire_seq, 0xA002, "权限拒收（测试）", &client_addr)
        .expect("发送 Nack");

    // 等 FFI 回调收 InputNack（分发线程 av 域解密后经 SinkForwarder 投递）。
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut nack_ev = None;
    while Instant::now() < deadline && nack_ev.is_none() {
        let timeout = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(timeout.min(Duration::from_millis(100))) {
            Ok(SinkEvent::InputNack { seq, reason, code }) => {
                nack_ev = Some((seq, reason, code));
            }
            Ok(SinkEvent::SessionLost { code, message }) => {
                panic!("nack 回环不应终断: 0x{code:04X} {message}")
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let (seq, reason, code) = nack_ev.expect("客户端应收 Nack");
    assert_eq!(seq, 0, "Nack 关联被拒输入 seq（线 seq 截断 u32）");
    assert_eq!(code, 0xA002, "Nack 码透传（权限拒收域）");
    assert!(reason.contains("权限拒收"), "Nack 文案透传：{reason}",);

    session.stop_media().expect("收尾 stop");
}

#[test]
fn on_session_lost_fires_exactly_once_with_net_domain_code() {
    let (host_sock, host_addr, accept_rx) = spawn_loopback_host();
    let session = hermitix_bindings::connect(
        host_addr.clone(),
        PIN.into(),
        temp_identity_dir("ffi-delivery-3"),
    )
    .expect("回环握手应成功");
    let HostSession {
        ctx: _host_ctx,
        client_addr: _client_addr,
    } = accept_rx.recv().expect("host accept 应完成");

    let (sink_arc, rx) = FfiRecordingSink::new();
    session
        .start_media(Box::new(SharedSink(sink_arc.clone())), false)
        .expect("start_media 应成功");

    // 等分发线程就绪（首个 recv 超时窗过去），再关主机 socket。
    thread::sleep(Duration::from_millis(300));
    drop(host_sock); // 主机 socket 关闭：此后对端包 → ICMP 端口不可达。

    // 戳一下：发包触发 ICMP 回声（keepalive 2s 兜底也会戳）。
    let _ = session.send_input(mouse_dto(0.5, 0.5));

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
    // 「恰一次」强断言：首条之后再加收 500ms，不得有第二条（分发线程唯一出口）。
    let extra_deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < extra_deadline {
        let timeout = extra_deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(timeout.min(Duration::from_millis(100))) {
            Ok(SinkEvent::SessionLost { .. }) => lost_count += 1,
            Ok(_) => {}
            Err(_) => {}
        }
    }
    assert_eq!(lost_count, 1, "on_session_lost 恰一次（实得 {lost_count}）");
    assert_eq!(
        error_codes::domain_of(code),
        error_codes::DOMAIN_NET,
        "终断码属网络域 0x8xxx：0x{code:04X}",
    );
    assert!(!message.is_empty(), "终断文案非空");

    // 终断后管线线程已随 session_done 退出；stop 仍幂等收尾。
    session.stop_media().expect("终断后 stop 仍 Ok");
}
