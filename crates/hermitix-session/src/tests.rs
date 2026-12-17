//! hermitix-session/src/lib.rs 的测试（按规则 22 拆出）。
//! 父模块私有项经 `use super::*` 可见。

use super::tests_helpers::*;
use super::*;
use std::thread;
use std::time::Duration;

// 握手辅助（spawn_host / spawn_host_with_cipher / do_handshake）已拆到 tests_helpers.rs（规则 22）。

#[test]
fn handshake_derives_identical_keys() {
    let (c, h) = do_handshake("", "", 49211);
    assert_eq!(c.session_id, h.session_id);
    assert_eq!(c.av_key(), h.av_key());
    assert_eq!(c.input_key(), h.input_key());
}

#[test]
fn matching_pin_derives_identical_keys() {
    let (c, h) = do_handshake("123456", "123456", 49212);
    assert_eq!(c.av_key(), h.av_key());
    assert_eq!(c.input_key(), h.input_key());
}

/// v0.6 版本协商（新↔新）：双端各附版本字节，协商 = min = 当前协议版本。
#[test]
fn handshake_negotiates_current_protocol_version() {
    let (c, h) = do_handshake("", "", 49213);
    assert_eq!(c.protocol_version, PROTOCOL_VERSION);
    assert_eq!(h.protocol_version, PROTOCOL_VERSION);
}

/// v0.6 HELLO 版本解析：旧客户端（无尾字节 / 仅 flags）= LEGACY；
/// 新客户端（flags+version）= 所声称版本；声称 0 视为无效。
#[test]
fn parse_hello_version_compat() {
    let mut buf = vec![0u8; 60];
    let name_end = 54usize;
    // 旧客户端：恰 1 尾字节 flags（n = name_end+1）
    buf[name_end] = HELLO_FLAG_TRUST_REQ;
    assert_eq!(
        parse_hello_version(&buf, name_end + 1, name_end),
        PROTOCOL_VERSION_LEGACY
    );
    // 旧客户端：无尾字节
    assert_eq!(
        parse_hello_version(&buf, name_end, name_end),
        PROTOCOL_VERSION_LEGACY
    );
    // 新客户端：两尾字节 flags+version
    buf[name_end + 1] = PROTOCOL_VERSION;
    assert_eq!(
        parse_hello_version(&buf, name_end + 2, name_end),
        PROTOCOL_VERSION
    );
    // 声称 0 = 无效按 LEGACY
    buf[name_end + 1] = 0;
    assert_eq!(
        parse_hello_version(&buf, name_end + 2, name_end),
        PROTOCOL_VERSION_LEGACY
    );
}

/// v0.6 ACK 版本解析：旧主机（43 字节）= LEGACY；新主机（44 字节）= 所声称版本。
#[test]
fn parse_ack_version_compat() {
    let mut buf = vec![0u8; 48];
    assert_eq!(parse_ack_version(&buf, ACK_LEN), PROTOCOL_VERSION_LEGACY);
    assert_eq!(
        parse_ack_version(&buf, ACK_STATE_LEN),
        PROTOCOL_VERSION_LEGACY
    );
    assert_eq!(
        parse_ack_version(&buf, ACK_FLAGS_LEN),
        PROTOCOL_VERSION_LEGACY
    );
    buf[ACK_FLAGS_LEN] = PROTOCOL_VERSION;
    assert_eq!(parse_ack_version(&buf, ACK_VERSION_LEN), PROTOCOL_VERSION);
    buf[ACK_FLAGS_LEN] = 0;
    assert_eq!(
        parse_ack_version(&buf, ACK_VERSION_LEN),
        PROTOCOL_VERSION_LEGACY
    );
}

/// v0.7 HELLO 能力字节解析：旧客户端（无尾字节 / 仅 flags / flags+version）
/// = 0（按 8bit SDR 推流）；新客户端（flags+version+caps）= 所上报位集。
#[test]
fn parse_hello_caps_compat() {
    let mut buf = vec![0u8; 60];
    let name_end = 54usize;
    buf[name_end] = 0; // flags
    buf[name_end + 1] = PROTOCOL_VERSION; // version
                                          // 旧客户端：至多两尾字节（无 caps）。
    assert_eq!(parse_hello_caps(&buf, name_end + 1, name_end), 0);
    assert_eq!(parse_hello_caps(&buf, name_end + 2, name_end), 0);
    assert_eq!(parse_hello_caps(&buf, name_end, name_end), 0);
    // 新客户端：三尾字节 flags+version+caps。
    buf[name_end + 2] = HELLO_CAP_FLAG_HEVC;
    assert_eq!(
        parse_hello_caps(&buf, name_end + 3, name_end),
        HELLO_CAP_FLAG_HEVC
    );
    // 未置位的 caps 字节 = 0（显式声明无 HEVC 能力）。
    buf[name_end + 2] = 0;
    assert_eq!(parse_hello_caps(&buf, name_end + 3, name_end), 0);
}

/// v0.7 握手 e2e：客户端上报 HEVC 能力位，主机侧 ctx 完整收到；
/// 未上报（默认 0）时主机侧为 0（发送门按 8bit SDR）。
#[test]
fn handshake_carries_client_caps_to_host() {
    let port = 49231;
    let (handle, _) = spawn_host("", port);
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_pin("")
        .unwrap()
        .with_client_caps(HELLO_CAP_FLAG_HEVC);
    let ctx = initiator
        .handshake(&client_socket, &format!("127.0.0.1:{port}"), "HDR 客户端")
        .expect("握手应成功");
    // 客户端视角：对端是主机，主机不上报能力位（恒 0）。
    assert!(
        !ctx.peer_supports_hevc(),
        "客户端 ctx 的对端（主机）无能力位"
    );
    let (host_ctx, _, _) = handle.join().unwrap().expect("主机侧握手应成功");
    assert!(
        host_ctx.peer_supports_hevc(),
        "主机 ctx 应带客户端 HEVC 能力位"
    );

    // 不上报能力（v0.6 语义兼容）：主机侧 ctx 为 0。
    let port2 = 49232;
    let (handle2, _) = spawn_host("", port2);
    let socket2 = UdpSocket::bind("127.0.0.1:0").unwrap();
    let plain = HandshakeInitiator::with_pin("").unwrap();
    let ctx2 = plain
        .handshake(&socket2, &format!("127.0.0.1:{port2}"), "SDR 客户端")
        .expect("握手应成功");
    assert!(!ctx2.peer_supports_hevc());
    let (host_ctx2, _, _) = handle2.join().unwrap().expect("主机侧握手应成功");
    assert!(
        !host_ctx2.peer_supports_hevc(),
        "未上报能力时主机侧必须为 0"
    );
}

// 注：原 wrong_pin_derives_different_keys（仅比较密钥不同）已被
// wrong_pin_fails_handshake_with_pin_mismatch 取代——错误 PIN 现在在
// 握手期即被校验往返拒绝，不再产生「密钥不同但握手成功」的半可用会话。

#[test]
fn wrong_pin_fails_handshake_with_pin_mismatch() {
    // 评审 B-1：错误 PIN 必须在握手期即失败，而不是等首帧 AEAD 失败。
    let (handle, _) = spawn_host("123456", 49214);
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_pin("654321").unwrap();
    let err = initiator
        .handshake(&client_socket, "127.0.0.1:49214", "坏 PIN 客户端")
        .err()
        .expect("错误 PIN 必须握手失败");
    assert!(matches!(err, HermitixError::PinMismatch), "实际错误: {err}");
    let host_err = handle.join().unwrap().err().expect("主机侧也必须拒绝");
    assert!(
        matches!(host_err, HermitixError::PinMismatch),
        "主机侧也应拒绝: {host_err}"
    );
}

#[test]
fn client_name_passes_through() {
    let (handle, _) = spawn_host("", 49215);
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::new().unwrap();
    let _ = initiator
        .handshake(&client_socket, "127.0.0.1:49215", "书房-笔记本")
        .unwrap();
    let (_, _, name) = handle.join().unwrap().unwrap();
    assert_eq!(name, "书房-笔记本");
}

#[test]
fn long_name_truncated_on_utf8_boundary() {
    let (handle, _) = spawn_host("", 49216);
    let long = "很长的设备名字符串".repeat(12); // 远超 48 字节
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::new().unwrap();
    let _ = initiator
        .handshake(&client_socket, "127.0.0.1:49216", &long)
        .unwrap();
    let (_, _, name) = handle.join().unwrap().unwrap();
    assert!(!name.is_empty());
    assert!(name.len() <= NAME_MAX);
    // 边界安全：能完整 decode
    let _ = String::from_utf8(name.clone().into_bytes()).unwrap();
}

#[test]
fn invalid_pin_rejected() {
    assert!(HandshakeInitiator::with_pin("12345").is_err());
    assert!(HandshakeResponder::with_pin("abcdef").is_err());
}

/// 第3a步：REJECT detail 字节解析——8 字节帧（带 detail）取到 detail；旧 7 字节帧与非拒绝帧 → None。
#[test]
fn parse_reject_detail_reads_eighth_byte() {
    let pending = reject_frame_with_detail(0x900F, REJECT_DETAIL_APPROVAL_PENDING);
    assert_eq!(
        parse_reject_detail(&pending, pending.len()),
        Some(REJECT_DETAIL_APPROVAL_PENDING)
    );
    let rejected = reject_frame_with_detail(0x900F, REJECT_DETAIL_HOST_REJECTED);
    assert_eq!(
        parse_reject_detail(&rejected, rejected.len()),
        Some(REJECT_DETAIL_HOST_REJECTED)
    );
    let old = reject_frame(0x9002);
    assert_eq!(parse_reject_detail(&old, old.len()), None);
    assert_eq!(parse_reject_detail(b"notarejectframe!", 18), None);
}

/// 第3a步：detail → 错误映射。pending/rejected 各映射到可区分的 Protocol 消息（客户端据以
/// 重试/停止）；无 detail（旧帧）回落 reject_to_error（行为不变）；DEVICE_REVOKED 仍 TrustRevoked。
#[test]
fn reject_detail_maps_to_distinct_errors() {
    let pending = reject_to_error_with_detail(0x900F, Some(REJECT_DETAIL_APPROVAL_PENDING));
    let rejected = reject_to_error_with_detail(0x900F, Some(REJECT_DETAIL_HOST_REJECTED));
    match (&pending, &rejected) {
        (HermitixError::Protocol(p), HermitixError::Protocol(r)) => {
            assert!(p.contains("待主机批准"), "pending 应含『待主机批准』：{p}");
            assert!(r.contains("主机已拒绝"), "rejected 应含『主机已拒绝』：{r}");
        }
        _ => panic!("pending/rejected 都应映射为 Protocol"),
    }
    let no_detail = reject_to_error_with_detail(0x900F, None);
    let plain = reject_to_error(0x900F);
    match (&no_detail, &plain) {
        (HermitixError::Protocol(a), HermitixError::Protocol(b)) => assert_eq!(a, b),
        _ => panic!("无 detail 应回落 Protocol（与 reject_to_error 一致）"),
    }
    let revoked = reject_to_error_with_detail(hermitix_core::error_codes::DEVICE_REVOKED, None);
    assert!(matches!(revoked, HermitixError::TrustRevoked(_)));
}

/// 激活路径验证（⑤ 激活的前置）：批准模式主机（**PIN 空**——阶段2a 契约：审批路由
/// 仅对已移除 PIN 的主机生效）配了批准策略（仅策略钩子、无挂起注册表=twin 现状）后，
/// 陌生设备（临时身份、信任库不认）连接 → 进待批准：主机 accept_from 单次返回
/// 「新设备待主机批准」+ 发 REJECT+detail=0x01；客户端 handshake_full 在等 ACK 处
/// （③a detail 解析）收到 REJECT → 「待主机批准」。
/// 证明主机批准路由真能端到端工作（不只是休眠编译过）；twin 侧 approval_mode 门控注入另由接线覆盖。
/// 挂起协议（approve/reject/超时）的回环验收见 tests_approval.rs。
#[test]
fn approval_policy_pending_rejects_unknown_device() {
    let policy: ApprovalPolicy =
        std::sync::Arc::new(|_pubkey, _name, _peer| ApprovalDecision::Pending);
    // 批准模式主机：PIN 空（阶段2a 契约——PIN 非空则审批路由不激活，PIN 流程原样）。
    let responder = HandshakeResponder::with_pin("")
        .unwrap()
        .with_approval_policy(policy);
    // 绑 0 端口（OS 分配空闲口）再取实际端口——避免固定端口被占/冲突（49231 实测绑失败）。
    let host_socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let host_port = host_socket.local_addr().unwrap().port();
    let sock = host_socket.clone();
    let handle = thread::spawn(move || responder.accept(&sock));
    thread::sleep(Duration::from_millis(30));

    // 客户端：空 PIN（批准模式语义）+ 临时身份（陌生设备）。
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_identity(DeviceIdentity::ephemeral(), "").unwrap();
    // HandshakeOutcome 不实现 Debug（含密钥材料）——用 match 取 Err 分支，panic 不打印 Ok 值。
    let client_err = match initiator.handshake_full(
        &client_socket,
        &format!("127.0.0.1:{host_port}"),
        "陌生设备",
    ) {
        Ok(_) => panic!("陌生设备应被拒（进待批准），却成功建了会话"),
        Err(e) => e,
    };
    match &client_err {
        HermitixError::Protocol(m) => {
            assert!(m.contains("待主机批准"), "客户端应收到『待主机批准』：{m}")
        }
        other => panic!("客户端应得 Protocol(待主机批准)，实得：{other:?}"),
    }
    // 主机侧：accept 单次（UdpSource + accept_from）返回「新设备待主机批准」，不循环不挂起。
    let host_err = match handle.join().unwrap() {
        Ok(_) => panic!("主机 accept 应返回待批准错误，却成功了"),
        Err(e) => e,
    };
    match &host_err {
        HermitixError::Protocol(m) => assert!(
            m.contains("新设备待主机批准"),
            "主机应返回『新设备待主机批准』：{m}"
        ),
        other => panic!("主机应得 Protocol(新设备待主机批准)，实得：{other:?}"),
    }
}

/// M4-A 状态字节编解码：三值往返一致；约定外字节一律 Unknown
/// （宁可多引导，不把探测失败/恶意字节误报成"可用"）。
#[test]
fn host_session_state_byte_roundtrip() {
    for s in [
        HostSessionState::Available,
        HostSessionState::RdpRemote,
        HostSessionState::SecureDesktop,
        HostSessionState::Unknown,
    ] {
        assert_eq!(
            HostSessionState::from_byte(s.to_byte()),
            s,
            "字节 {:02x}",
            s.to_byte()
        );
    }
    for junk in [0x04u8, 0x7f, 0xff] {
        assert_eq!(
            HostSessionState::from_byte(junk),
            HostSessionState::Unknown,
            "垃圾字节 {junk:#04x}"
        );
    }
    assert!(!HostSessionState::Available.needs_guidance());
    assert!(HostSessionState::RdpRemote.needs_guidance());
    assert!(HostSessionState::SecureDesktop.needs_guidance());
    assert!(HostSessionState::Unknown.needs_guidance());
    for s in [
        HostSessionState::Available,
        HostSessionState::RdpRemote,
        HostSessionState::SecureDesktop,
        HostSessionState::Unknown,
    ] {
        assert!(!s.reason().is_empty(), "{s:?} 缺引导原因文案");
    }
}

/// M4-A ACK 解析：旧主机 41 字节 ACK（无尾字节）= Available（旧行为不回归）；
/// 42 字节 = 读尾部状态字节。
#[test]
fn ack_state_parsing_prefers_legacy_compat() {
    // 旧格式 ACK：magic + tag + host_pub + session，正好 ACK_LEN。
    let mut legacy = vec![0u8; ACK_LEN];
    legacy[..4].copy_from_slice(&FRAME_MAGIC);
    legacy[4] = ACK_TAG;
    assert_eq!(
        parse_ack_state(&legacy, legacy.len()),
        HostSessionState::Available
    );
    // 41 字节但尾部是垃圾（不应被读作状态——长度不够）。
    assert_eq!(
        parse_ack_state(&legacy, ACK_LEN - 1),
        HostSessionState::Available
    );
    // 新格式：尾部 0x01（RdpRemote）。
    let mut extended = legacy.clone();
    extended.push(0x01);
    assert_eq!(
        parse_ack_state(&extended, extended.len()),
        HostSessionState::RdpRemote
    );
    // 新格式尾部未知字节 → Unknown（保守引导）。
    extended[ACK_LEN] = 0x09;
    assert_eq!(
        parse_ack_state(&extended, extended.len()),
        HostSessionState::Unknown
    );
}

/// M4-A 端到端：探针回报的状态经 ACK 尾字节完整送达客户端；
/// 未配置探针 = Available（bench/e2e 宿主不弹引导卡片）。
#[test]
fn host_state_reaches_client_via_ack_tail() {
    // 主机探针回报 RdpRemote。
    let responder = HandshakeResponder::new()
        .unwrap()
        .with_state_probe(|| HostSessionState::RdpRemote);
    let host_socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:49217").unwrap());
    let sock = host_socket.clone();
    let handle = thread::spawn(move || responder.accept(&sock));
    thread::sleep(Duration::from_millis(30));
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::new().unwrap();
    let (_, state) = initiator
        .handshake_with_state(&client_socket, "127.0.0.1:49217", "引导测试客户端")
        .unwrap();
    assert_eq!(
        state,
        HostSessionState::RdpRemote,
        "客户端应收到主机回报的 RDP 状态"
    );
    handle.join().unwrap().unwrap();

    // 未配置探针：客户端收到的状态 = Available（不误弹引导）。
    let (handle2, _) = spawn_host("", 49218);
    let client2 = UdpSocket::bind("127.0.0.1:0").unwrap();
    let init2 = HandshakeInitiator::new().unwrap();
    let (_, state2) = init2
        .handshake_with_state(&client2, "127.0.0.1:49218", "无探针客户端")
        .unwrap();
    assert_eq!(state2, HostSessionState::Available);
    handle2.join().unwrap().unwrap();
}

/// v0.8 输入能力位 ACK 解析（组合工具条预提示）：41/42/43/44 字节
/// （旧主机/无 caps）= 0（无预置不支持，全部可发）；45 字节才读尾位。
#[test]
fn ack_input_caps_parsing_prefers_legacy_compat() {
    // 旧格式 ACK：magic + tag + host_pub + session，正好 ACK_LEN。
    let mut legacy = vec![0u8; ACK_LEN];
    legacy[..4].copy_from_slice(&FRAME_MAGIC);
    legacy[4] = ACK_TAG;
    // 41/42/43/44 字节（state/flags/version 各补一位后仍无 input caps）：
    // 一律 0——旧主机对组合工具条没有预置不支持，客户端全部可发。
    for n in [ACK_LEN, ACK_STATE_LEN, ACK_FLAGS_LEN, ACK_VERSION_LEN] {
        assert_eq!(
            parse_ack_input_caps(&legacy, n),
            0,
            "长度 {n} 不应读出能力位"
        );
    }
    // 45 字节完整新格式：state/flags/version 补齐后附能力位。
    let mut extended = legacy.clone();
    extended.push(HostSessionState::Available.to_byte());
    extended.push(0);
    extended.push(PROTOCOL_VERSION);
    extended.push(ACK_INPUT_CAP_FLAG_NO_WIN);
    assert_eq!(
        parse_ack_input_caps(&extended, extended.len()),
        ACK_INPUT_CAP_FLAG_NO_WIN,
        "45 字节应读出主机输入能力位"
    );
    // 45 字节但尾部位 0 = 无预置不支持。
    extended[ACK_VERSION_LEN] = 0;
    assert_eq!(parse_ack_input_caps(&extended, extended.len()), 0);
}

/// v0.8 输入能力位端到端：主机探针回报 NO_WIN → 客户端
/// `HandshakeOutcome.host_input_caps` 如实收到；未配置探针 = 0
/// （bench/e2e 宿主无预置禁用，组合工具条按钮全部可点）。
#[test]
fn host_input_caps_reach_client_via_ack_tail() {
    let responder = HandshakeResponder::new()
        .unwrap()
        .with_input_caps_probe(|| ACK_INPUT_CAP_FLAG_NO_WIN);
    let host_socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:49239").unwrap());
    let sock = host_socket.clone();
    let handle = thread::spawn(move || responder.accept(&sock));
    thread::sleep(Duration::from_millis(30));
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::new().unwrap();
    let outcome = initiator
        .handshake_full(&client_socket, "127.0.0.1:49239", "能力位客户端")
        .unwrap();
    assert_eq!(
        outcome.host_input_caps, ACK_INPUT_CAP_FLAG_NO_WIN,
        "客户端应收到主机回报的输入能力位（Win 不可注入）"
    );
    handle.join().unwrap().unwrap();

    // 未配置探针：客户端收到 0（无预置禁用）。
    let (handle2, _) = spawn_host("", 49240);
    let client2 = UdpSocket::bind("127.0.0.1:0").unwrap();
    let init2 = HandshakeInitiator::new().unwrap();
    let outcome2 = init2
        .handshake_full(&client2, "127.0.0.1:49240", "无探针客户端")
        .unwrap();
    assert_eq!(outcome2.host_input_caps, 0);
    handle2.join().unwrap().unwrap();
}

fn gate_all(_pubkey: &[u8; 32]) -> bool {
    true
}
/// 信任门：全部拒绝（等价于「未互信/已撤销」）。
fn gate_none(_pubkey: &[u8; 32]) -> bool {
    false
}

/// 快速通道端到端：主机侧配信任门，客户端请求免验——**双方 PIN 完全不同
/// 也能建会话**（证明全程未接触配对码）；ACK 确认位置位、fast_path=true。
#[test]
fn trust_fast_path_establishes_without_pin() {
    let responder = HandshakeResponder::with_pin("999999")
        .unwrap()
        .with_trust_gate(gate_all);
    let host_socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:49221").unwrap());
    let sock = host_socket.clone();
    let handle = thread::spawn(move || responder.accept(&sock));
    thread::sleep(Duration::from_millis(30));

    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    // 客户端 PIN 为空——若错误地走了 PIN 路径，密钥必然不一致、握手必败。
    let initiator = HandshakeInitiator::with_identity(DeviceIdentity::ephemeral(), "")
        .unwrap()
        .with_trust_fast(true);
    let outcome = initiator
        .handshake_full(&client_socket, "127.0.0.1:49221", "互信客户端")
        .unwrap();
    assert!(outcome.fast_path, "主机确认了快速通道");
    let host_ctx = handle.join().unwrap().unwrap().0;
    assert_eq!(outcome.ctx.session_id, host_ctx.session_id);
    assert_eq!(
        outcome.ctx.av_key(),
        host_ctx.av_key(),
        "同路径派生密钥一致"
    );
    assert_eq!(outcome.ctx.input_key(), host_ctx.input_key());
}

/// 未互信回落：信任门拒绝 → 主机不置确认位 → 客户端自动回落 PIN + VERIFY，
/// 两端 PIN 一致时照常建会话（互连矩阵「新客户端（已互信标记但主机未认）」行）。
#[test]
fn trust_fast_denied_falls_back_to_pin_path() {
    let responder = HandshakeResponder::with_pin("123456")
        .unwrap()
        .with_trust_gate(gate_none);
    let host_socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:49222").unwrap());
    let sock = host_socket.clone();
    let handle = thread::spawn(move || responder.accept(&sock));
    thread::sleep(Duration::from_millis(30));

    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_pin("123456")
        .unwrap()
        .with_trust_fast(true); // 请求了，但主机不认
    let outcome = initiator
        .handshake_full(&client_socket, "127.0.0.1:49222", "回落客户端")
        .unwrap();
    assert!(!outcome.fast_path, "主机未确认 → 必须回落 PIN 路径");
    let host_ctx = handle.join().unwrap().unwrap().0;
    assert_eq!(outcome.ctx.av_key(), host_ctx.av_key(), "PIN 路径密钥一致");
}

/// 旧主机兼容：responder 未配信任门时，客户端的请求标志被忽略，
/// 按 PIN 路径完整握手（尾字节被旧主机安全忽略的对称面）。
#[test]
fn trust_req_is_ignored_without_gate() {
    let (handle, _) = spawn_host("246813", 49223);
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_pin("246813")
        .unwrap()
        .with_trust_fast(true);
    let outcome = initiator
        .handshake_full(&client_socket, "127.0.0.1:49223", "旧主机客户端")
        .unwrap();
    assert!(!outcome.fast_path);
    handle.join().unwrap().unwrap();
}

/// 伪造信任令牌：对端声称走快速通道（HELLO 置 REQ，主机确认了 ACK 标志），
/// 却用 PIN 路径密钥发 VERIFY——主机等的是 TRUST_OK 令牌，解不开即超时拒绝，
/// **不建立会话**（§6.2-2 伪造标志无意义 + 验收标准 5）。
#[test]
fn forged_trust_token_is_rejected() {
    let responder = HandshakeResponder::with_pin("111111")
        .unwrap()
        .with_trust_gate(gate_all);
    let host_socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:49224").unwrap());
    let sock = host_socket.clone();
    let handle = thread::spawn(move || responder.accept(&sock));
    thread::sleep(Duration::from_millis(30));

    // 手工构造 HELLO（置 REQ 标志）——绕过任何高层 API，模拟恶意客户端。
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let id = DeviceIdentity::ephemeral();
    let salt = hermitix_crypto::random_salt().unwrap();
    let name = b"Forger";
    let mut hello = Vec::with_capacity(HELLO_NAMED_MIN + name.len() + 1);
    hello.extend_from_slice(&FRAME_MAGIC);
    hello.push(HELLO_TAG);
    hello.extend_from_slice(&id.public_bytes());
    hello.extend_from_slice(&salt);
    hello.push(name.len() as u8);
    hello.extend_from_slice(name);
    hello.push(HELLO_FLAG_TRUST_REQ);
    client_socket.send_to(&hello, "127.0.0.1:49224").unwrap();

    // 读 ACK：主机确认了快速通道（否则本用例不成立）。
    client_socket
        .set_read_timeout(Some(Duration::from_millis(HANDSHAKE_TIMEOUT_MS)))
        .unwrap();
    let mut buf = [0u8; 256];
    let (n, _) = client_socket.recv_from(&mut buf).unwrap();
    assert_eq!(
        parse_ack_flags(&buf, n) & ACK_FLAG_TRUST_ACK,
        ACK_FLAG_TRUST_ACK,
        "主机应确认快速通道"
    );

    // 伪造者用 PIN 路径密钥（111111）封一个 VERIFY 帧发出去——主机在信任
    // 分支只认 TRUST_OK，VERIFY 包被无视 → 超时拒绝。
    let shared = id.diffie_hellman({
        let mut host_pub = [0u8; 32];
        host_pub.copy_from_slice(&buf[5..37]);
        host_pub
    });
    let keys = derive_session_keys(&pin_salt(&salt, "111111"), &shared).unwrap();
    let mut session_id = [0u8; 4];
    session_id.copy_from_slice(&salt[0..4]);
    let mut vctx = verify_ctx(keys.input, session_id, CipherKind::Aes256Gcm);
    let (ct, _) = vctx.encrypt(VERIFY_PLAINTEXT, VERIFY_AAD).unwrap();
    let mut verify = Vec::with_capacity(6 + ct.len());
    verify.extend_from_slice(&FRAME_MAGIC);
    verify.push(VERIFY_TAG);
    verify.extend_from_slice(&ct);
    client_socket.send_to(&verify, "127.0.0.1:49224").unwrap();

    let host_result = handle.join().unwrap();
    // 不碰 Ok 值：SessionContext 含密钥材料，按设计不派生 Debug。
    let err = match host_result {
        Ok(_) => panic!("伪造令牌不得建立会话"),
        Err(e) => e,
    };
    let msg = err.to_string();
    assert!(
        msg.contains("超时"),
        "应因等不到合法 TRUST_OK 而超时: {msg}"
    );
}

/// ACK flags 解析：41/42 字节（旧主机/无 flags）= 0；43 字节读标志位。
#[test]
fn ack_flags_parsing_prefers_legacy_compat() {
    let mut legacy = vec![0u8; ACK_STATE_LEN];
    legacy[..4].copy_from_slice(&FRAME_MAGIC);
    legacy[4] = ACK_TAG;
    assert_eq!(
        parse_ack_flags(&legacy, legacy.len()),
        0,
        "42 字节 ACK（无 flags）= 0"
    );
    assert_eq!(parse_ack_flags(&legacy, ACK_LEN), 0, "41 字节旧 ACK = 0");
    let mut extended = legacy.clone();
    extended.push(ACK_FLAG_TRUST_ACK);
    assert_eq!(
        parse_ack_flags(&extended, extended.len()),
        ACK_FLAG_TRUST_ACK
    );
    extended[ACK_STATE_LEN] = 0x02; // 约定外位：仅 bit0 有意义
    assert_eq!(
        parse_ack_flags(&extended, extended.len()) & ACK_FLAG_TRUST_ACK,
        0
    );
}
