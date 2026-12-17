//! 回环断言 ②+③（M3-T05 P1b）：send_input 往返（主机侧 SecureInputReceiver 真解密，
//! 逐字段比对 InputEvent + 线 seq 严格递增）；InputDto 六 kind 映射字段级正确；
//! 映射失败（必填缺失/未知修饰位）→ InvalidArgument。
//!
//! 夹具复制自 hermitix-client/tests（真握手 + 主机输入回声），见 tests/common/mod.rs 头注。

mod common;

use common::{
    spawn_host_input, spawn_loopback_host, temp_identity_dir, FfiRecordingSink, HostSession,
    RecvInput, PIN,
};
use hermitix_bindings::{HermitixFfiError, InputDto, InputKind, InputPhaseDto, InputTouchPhaseDto};
use hermitix_core::error_codes;
use hermitix_core::{InputEvent, Mods, Phase, TouchPhase};
use std::thread;
use std::time::{Duration, Instant};

/// 全零 DTO 起点（各用例只填关心的字段）。
fn dto() -> InputDto {
    InputDto {
        kind: InputKind::mouse_move,
        nx: 0.0,
        ny: 0.0,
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
fn send_input_roundtrips_six_kinds_with_monotonic_seq() {
    let (host_sock, host_addr, accept_rx) = spawn_loopback_host();
    let session = hermitix_bindings::connect(
        host_addr.clone(),
        PIN.into(),
        temp_identity_dir("input-mapping-1"),
    )
    .expect("回环握手应成功");
    let HostSession { ctx: host_ctx, .. } = accept_rx.recv().expect("host accept 应完成");

    // Host 回声接收限时 5s（覆盖 keepalive 首个 2s 心跳，防其抢占序号断言）。
    let host_rx = spawn_host_input(host_sock.clone(), host_ctx.clone(), Duration::from_secs(5));

    let (sink_arc, rx) = FfiRecordingSink::new();
    session
        .start_media(Box::new(common::SharedSink(sink_arc.clone())), false)
        .expect("start_media 应成功");

    // 六 kind 全覆盖 + 裸修饰 chord（key=None）：逐字段可回比对。
    let cases: Vec<(InputDto, InputEvent)> = vec![
        (
            {
                let mut d = dto();
                d.kind = InputKind::mouse_move;
                d.nx = 0.25;
                d.ny = 0.75;
                d
            },
            InputEvent::MouseMove { nx: 0.25, ny: 0.75 },
        ),
        (
            {
                let mut d = dto();
                d.kind = InputKind::mouse_button;
                d.button = 1;
                d.down = true;
                d
            },
            InputEvent::MouseButton {
                button: 1,
                down: true,
            },
        ),
        (
            {
                let mut d = dto();
                d.kind = InputKind::scroll;
                d.dx = -3;
                d.dy = 2;
                d
            },
            InputEvent::Scroll { dx: -3, dy: 2 },
        ),
        (
            {
                let mut d = dto();
                d.kind = InputKind::key;
                d.key = Some("F5".into());
                d.down = true;
                d
            },
            InputEvent::Key {
                key: "F5".into(),
                down: true,
            },
        ),
        (
            {
                let mut d = dto();
                d.kind = InputKind::chord;
                d.mods = Mods::CTRL.bits() | Mods::SHIFT.bits();
                d.key = Some("S".into());
                d.phase = Some(InputPhaseDto::tap);
                d
            },
            InputEvent::Chord {
                mods: Mods::CTRL.union(Mods::SHIFT),
                key: Some("S".into()),
                phase: Phase::Tap,
            },
        ),
        (
            {
                let mut d = dto();
                d.kind = InputKind::chord;
                d.mods = Mods::ALT.bits();
                d.key = None;
                d.phase = Some(InputPhaseDto::down);
                d
            },
            InputEvent::Chord {
                mods: Mods::ALT,
                key: None,
                phase: Phase::Down,
            },
        ),
        (
            {
                let mut d = dto();
                d.kind = InputKind::touch;
                d.touch_id = 7;
                d.touch_phase = Some(InputTouchPhaseDto::move_finger);
                d.nx = 0.5;
                d.ny = 0.5;
                d.pressure = 0.8;
                d
            },
            InputEvent::Touch {
                id: 7,
                phase: TouchPhase::Move,
                nx: 0.5,
                ny: 0.5,
                pressure: 0.8,
            },
        ),
    ];

    let mut sent_seqs = Vec::new();
    for (dto, _expected) in &cases {
        let seq = session.send_input(dto.clone()).expect("send_input 应成功");
        sent_seqs.push(seq);
        thread::sleep(Duration::from_millis(20));
    }

    // 主机侧回声：逐字段一致 + seq 严格递增 + epoch = 会话纪元。
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut echoed: Vec<RecvInput> = Vec::new();
    let mut keepalive_seen: Option<RecvInput> = None;
    while Instant::now() < deadline {
        let timeout = deadline.saturating_duration_since(Instant::now());
        if let Ok(rec) = host_rx.recv_timeout(timeout.min(Duration::from_millis(100))) {
            match rec.event {
                InputEvent::Keepalive => {
                    keepalive_seen.get_or_insert(rec);
                }
                _ => echoed.push(rec),
            }
        }
        if echoed.len() >= cases.len() && keepalive_seen.is_some() {
            break;
        }
    }
    assert_eq!(
        echoed.len(),
        cases.len(),
        "全部输入事件应回声（实得 {}）",
        echoed.len(),
    );
    for (i, rec) in echoed.iter().enumerate() {
        assert_eq!(rec.event, cases[i].1, "事件 {i}（kind 判别）逐字段一致");
        assert_eq!(
            rec.seq, sent_seqs[i],
            "事件 {i} 线 seq 与 send_input 返回一致"
        );
    }
    assert!(
        sent_seqs.windows(2).all(|w| w[1] > w[0]),
        "send_input 返回的线 seq 严格递增：{sent_seqs:?}",
    );
    // keepalive 核心自送（2s 心跳），续接输入 seq（不与显式发送抢号）。
    let ka = keepalive_seen.expect("keepalive 应自送（2s 心跳）");
    assert!(
        ka.seq >= sent_seqs.len() as u64,
        "keepalive 续接 seq：{}",
        ka.seq
    );

    session.stop_media().expect("收尾 stop");
    let _ = rx.try_recv();
}

#[test]
fn input_dto_mapping_failures_are_invalid_argument() {
    let (_host_sock, host_addr, _accept_rx) = spawn_loopback_host();
    // 映射失败发生在 transport 之前——无需 start_media（connect 即可）。
    let session = hermitix_bindings::connect(
        host_addr.clone(),
        PIN.into(),
        temp_identity_dir("input-mapping-2"),
    )
    .expect("回环握手应成功");

    // key 缺键名。
    let mut d = dto();
    d.kind = InputKind::key;
    d.down = true;
    let err = session.send_input(d).unwrap_err();
    assert!(
        matches!(err, HermitixFfiError::InvalidArgument { .. })
            && err.code() == error_codes::generic(error_codes::DOMAIN_SYS),
        "key 缺键名 → InvalidArgument：{err}",
    );

    // chord 缺 phase。
    let mut d = dto();
    d.kind = InputKind::chord;
    d.mods = Mods::CTRL.bits();
    d.key = Some("A".into());
    let err = session.send_input(d).unwrap_err();
    assert!(
        matches!(err, HermitixFfiError::InvalidArgument { .. }),
        "chord 缺 phase → InvalidArgument：{err}",
    );

    // touch 缺 touch_phase。
    let mut d = dto();
    d.kind = InputKind::touch;
    d.touch_id = 1;
    let err = session.send_input(d).unwrap_err();
    assert!(
        matches!(err, HermitixFfiError::InvalidArgument { .. }),
        "touch 缺 touch_phase → InvalidArgument：{err}",
    );

    // chord 未知修饰位（0x10 未登记）→ InvalidArgument（不静默丢位）。
    let mut d = dto();
    d.kind = InputKind::chord;
    d.mods = 0x10;
    d.phase = Some(InputPhaseDto::tap);
    let err = session.send_input(d).unwrap_err();
    assert!(
        matches!(err, HermitixFfiError::InvalidArgument { .. }) && err.message().contains("0x10"),
        "未知修饰位 → InvalidArgument 且文案带位值：{err}",
    );
}
