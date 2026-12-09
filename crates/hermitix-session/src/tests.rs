//! hermitix-session/src/lib.rs 的测试（按规则 22 拆出）。
//! 父模块私有项经 `use super::*` 可见。

use super::*;
use std::thread;
use std::time::Duration;

/// accept() 的完整返回（会话上下文 + 客户端设备名 + 主机声明的设备名）。
type AcceptResult = Result<(SessionContext, String, String)>;

fn spawn_host(
    host_pin: &str,
    port: u16,
) -> (thread::JoinHandle<AcceptResult>, std::sync::Arc<UdpSocket>) {
    spawn_host_with_cipher(host_pin, port, hermitix_core::CipherChoice::Auto)
}

/// 启动带指定加密策略的主机，供真实 UDP 握手矩阵测试。
fn spawn_host_with_cipher(
    host_pin: &str,
    port: u16,
    cipher: hermitix_core::CipherChoice,
) -> (thread::JoinHandle<AcceptResult>, std::sync::Arc<UdpSocket>) {
    let responder = HandshakeResponder::with_pin(host_pin)
        .unwrap()
        .with_cipher_choice(cipher);
    let host_socket = std::sync::Arc::new(UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap());
    let sock = host_socket.clone();
    let handle = thread::spawn(move || responder.accept(&sock));
    thread::sleep(Duration::from_millis(30));
    (handle, host_socket)
}

fn do_handshake(host_pin: &str, client_pin: &str, port: u16) -> (SessionContext, SessionContext) {
    let (handle, _) = spawn_host(host_pin, port);
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_pin(client_pin).unwrap();
    let client_ctx = initiator
        .handshake(&client_socket, &format!("127.0.0.1:{port}"), "测试客户端")
        .unwrap();
    (client_ctx, handle.join().unwrap().unwrap().0)
}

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

// ---- v0.4.3 互信机制（信任模式快速通道）----

/// 信任门：全部放行（单测替身，等价于「信任库命中 Mutual」）。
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

/// 加密算法协商矩阵（v0.14.0 R5）：逐组合验证，任何一格错都意味着
/// 两端实际算法不一致 → 解密必失败。
#[test]
fn negotiate_cipher_kind_covers_all_combinations() {
    use hermitix_core::CipherChoice as C;
    const AES: u8 = CipherKind::BIT_AES;
    const CHA: u8 = CipherKind::BIT_CHACHA;
    const BOTH: u8 = AES | CHA;

    // 本端 Auto：双方都支持 → 优先 AES（硬件加速）
    assert_eq!(
        negotiate_cipher_kind(C::Auto, BOTH),
        Some(CipherKind::Aes256Gcm)
    );
    assert_eq!(
        negotiate_cipher_kind(C::Auto, AES),
        Some(CipherKind::Aes256Gcm)
    );
    assert_eq!(
        negotiate_cipher_kind(C::Auto, CHA),
        Some(CipherKind::ChaCha20Poly1305)
    );

    // 本端强制 AES：对端不支持则拒绝（不降级）
    assert_eq!(
        negotiate_cipher_kind(C::Aes256Gcm, AES),
        Some(CipherKind::Aes256Gcm)
    );
    assert_eq!(
        negotiate_cipher_kind(C::Aes256Gcm, BOTH),
        Some(CipherKind::Aes256Gcm)
    );
    assert_eq!(
        negotiate_cipher_kind(C::Aes256Gcm, CHA),
        None,
        "强制 AES 而对端只支持 ChaCha 必须拒绝"
    );

    // 本端强制 ChaCha：同上反向
    assert_eq!(
        negotiate_cipher_kind(C::ChaCha20Poly1305, CHA),
        Some(CipherKind::ChaCha20Poly1305)
    );
    assert_eq!(
        negotiate_cipher_kind(C::ChaCha20Poly1305, BOTH),
        Some(CipherKind::ChaCha20Poly1305)
    );
    assert_eq!(
        negotiate_cipher_kind(C::ChaCha20Poly1305, AES),
        None,
        "强制 ChaCha 而对端只支持 AES 必须拒绝"
    );

    // 对端能力位 0 = 旧端。按只支持 AES 解释（历史行为），
    // 这样强制 ChaCha 的本端会明确拒绝而不是误判。
    assert_eq!(
        negotiate_cipher_kind(C::Auto, 0),
        Some(CipherKind::Aes256Gcm)
    );
    assert_eq!(negotiate_cipher_kind(C::ChaCha20Poly1305, 0), None);

    // 未知位（如 0x80）：不认的位忽略，只看已知位交集。
    assert_eq!(
        negotiate_cipher_kind(C::Auto, 0x80 | AES),
        Some(CipherKind::Aes256Gcm)
    );
}

/// 真实 UDP 握手正例：客户端同时上报 HEVC 媒体能力与强制 ChaCha 套件，
/// 主机强制 ChaCha。两条能力必须各走各的字节，最终双方都必须是 ChaCha。
#[test]
fn handshake_hevc_and_forced_chacha_do_not_collide() {
    let port = 49241;
    let (handle, _) =
        spawn_host_with_cipher("", port, hermitix_core::CipherChoice::ChaCha20Poly1305);
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_pin("")
        .unwrap()
        .with_client_caps(HELLO_CAP_FLAG_HEVC)
        .with_cipher_choice(hermitix_core::CipherChoice::ChaCha20Poly1305);
    let client_ctx = initiator
        .handshake(
            &client_socket,
            &format!("127.0.0.1:{port}"),
            "HDR-ChaCha 客户端",
        )
        .expect("双方都支持 ChaCha 时握手必须成功");
    assert_eq!(client_ctx.cipher_kind(), CipherKind::ChaCha20Poly1305);

    let (host_ctx, _, _) = handle.join().unwrap().expect("主机侧握手必须成功");
    assert_eq!(host_ctx.cipher_kind(), CipherKind::ChaCha20Poly1305);
    assert!(
        host_ctx.peer_supports_hevc(),
        "HEVC 是媒体能力，必须与加密套件能力互不干扰"
    );
}

/// 真实 UDP 握手反例：客户端强制 ChaCha + HEVC，主机强制 AES。
/// 绝不能因为 HEVC bit0 被误当成 AES 支持位而静默改选 AES。
#[test]
fn handshake_forced_chacha_is_rejected_by_forced_aes_host() {
    let port = 49242;
    let (handle, _) = spawn_host_with_cipher("", port, hermitix_core::CipherChoice::Aes256Gcm);
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_pin("")
        .unwrap()
        .with_client_caps(HELLO_CAP_FLAG_HEVC)
        .with_cipher_choice(hermitix_core::CipherChoice::ChaCha20Poly1305);
    let err = match initiator.handshake(&client_socket, &format!("127.0.0.1:{port}"), "冲突客户端")
    {
        Ok(_) => panic!("强制 ChaCha 与强制 AES 无交集，必须拒绝"),
        Err(e) => e,
    };
    assert!(
        matches!(err, HermitixError::Protocol(ref m) if m.contains("加密算法协商失败")),
        "客户端必须收到明确协商失败，不得静默改用 AES：{err}"
    );

    let host_err = match handle.join().unwrap() {
        Ok(_) => panic!("主机侧也必须拒绝建立会话"),
        Err(e) => e,
    };
    assert!(
        matches!(host_err, HermitixError::Protocol(ref m) if m.contains("加密算法协商失败")),
        "主机侧必须明确拒绝：{host_err}"
    );
}

/// 旧客户端兼容反例：HELLO 不含加密套件能力字节时按历史语义只支持 AES；
/// 主机强制 ChaCha 必须拒绝，不能把缺失字节误判成「支持任何套件」。
#[test]
fn legacy_client_without_cipher_offer_cannot_use_forced_chacha_host() {
    assert_eq!(
        negotiate_cipher_from_offer(hermitix_core::CipherChoice::Aes256Gcm, None),
        Some(CipherKind::Aes256Gcm)
    );
    assert_eq!(
        negotiate_cipher_from_offer(hermitix_core::CipherChoice::ChaCha20Poly1305, None),
        None
    );
    assert_eq!(
        negotiate_cipher_from_offer(hermitix_core::CipherChoice::Auto, Some(0)),
        None,
        "明确声明不支持任何套件必须拒绝"
    );
}

/// 客户端反例：旧主机只回 AES，而客户端只声明 ChaCha 时必须拒绝，
/// 不能因为 ACK 可解密就把强制 ChaCha 静默降级成 AES。
#[test]
fn client_rejects_server_cipher_outside_declared_offer() {
    assert!(selected_cipher_is_offered(
        Some(CipherKind::BIT_CHACHA),
        CipherKind::ChaCha20Poly1305
    ));
    assert!(!selected_cipher_is_offered(
        Some(CipherKind::BIT_CHACHA),
        CipherKind::Aes256Gcm
    ));
    assert!(selected_cipher_is_offered(None, CipherKind::Aes256Gcm));
    assert!(!selected_cipher_is_offered(
        None,
        CipherKind::ChaCha20Poly1305
    ));
}

/// R5 正例：客户端请求的 HDR 模式随 HELLO 媒体字节下发，主机侧能原样读出。
#[test]
fn hdr_request_reaches_host_through_hello_media_byte() {
    let port = 49243;
    let (handle, _) = spawn_host("", port);
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_pin("")
        .unwrap()
        .with_client_caps(HELLO_CAP_FLAG_HEVC)
        .with_hdr_request(hermitix_core::HdrMode::Hdr);
    initiator
        .handshake(&client_socket, &format!("127.0.0.1:{port}"), "HDR 请求方")
        .unwrap();
    let (host_ctx, _, _) = handle.join().unwrap().unwrap();
    assert_eq!(
        host_ctx.peer_hdr_request(),
        Some(hermitix_core::HdrMode::Hdr),
        "客户端请求的 HDR 模式必须到达主机"
    );
    assert!(
        host_ctx.peer_supports_hevc(),
        "HDR 请求位不得污染 HEVC 能力位"
    );
}

/// R5 反例：客户端请求「强制 SDR」→ 主机必须读到 Sdr（不得被当成 Auto）。
#[test]
fn client_hdr_sdr_request_is_not_silently_treated_as_auto() {
    let port = 49244;
    let (handle, _) = spawn_host("", port);
    let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let initiator = HandshakeInitiator::with_pin("")
        .unwrap()
        .with_hdr_request(hermitix_core::HdrMode::Sdr);
    initiator
        .handshake(&client_socket, &format!("127.0.0.1:{port}"), "SDR 请求方")
        .unwrap();
    let (host_ctx, _, _) = handle.join().unwrap().unwrap();
    assert_eq!(
        host_ctx.peer_hdr_request(),
        Some(hermitix_core::HdrMode::Sdr)
    );
}

/// R5 兼容反例：旧客户端不发请求位（媒体字节 bit1-2 = 0）→ 按 Auto（跟随源），
/// 与接线前行为一致；且保留值不得静默折叠成 Auto。
#[test]
fn legacy_client_hdr_request_defaults_to_auto_and_reserved_is_unknown() {
    let legacy = pack_hdr_request(0, hermitix_core::HdrMode::Auto);
    assert_eq!(
        unpack_hdr_request(legacy),
        Some(hermitix_core::HdrMode::Auto)
    );
    // 保留值（bit1-2 = 11）→ None（无法识别），调用方必须显式兜底。
    let reserved = HELLO_CAP_FLAG_HEVC | (hermitix_core::HdrMode::WIRE_BITS_RESERVED << 1);
    assert_eq!(unpack_hdr_request(reserved), None);
}

/// ACK 算法字节解析兼容（v0.14.0 R5）：旧 ACK（无此字节）= AES；
/// 未知位同样回落 AES，**不因此拒绝连接**（那会让新客户端连不上旧主机）。
#[test]
fn parse_ack_cipher_compat() {
    let mut ack = vec![0u8; ACK_INPUT_LEN];
    // 旧 ACK：无第 5 段 → AES
    assert_eq!(parse_ack_cipher(&ack, ACK_INPUT_LEN), CipherKind::Aes256Gcm);
    assert_eq!(
        parse_ack_cipher(&ack, ACK_VERSION_LEN),
        CipherKind::Aes256Gcm
    );
    // 新 ACK：附 ChaCha 位
    ack.push(CipherKind::BIT_CHACHA);
    assert_eq!(
        parse_ack_cipher(&ack, ack.len()),
        CipherKind::ChaCha20Poly1305
    );
    // AES 位
    ack[ACK_INPUT_LEN] = CipherKind::BIT_AES;
    assert_eq!(parse_ack_cipher(&ack, ack.len()), CipherKind::Aes256Gcm);
    // 未知位 → 回落 AES，不拒绝
    ack[ACK_INPUT_LEN] = 0x80;
    assert_eq!(parse_ack_cipher(&ack, ack.len()), CipherKind::Aes256Gcm);
}

/// 端到端：协商出的算法必须真的被 SessionContext 带下去，
/// 且 `cipher_kind()` 是唯一取用入口（防止又出现硬编码）。
#[test]
fn session_context_carries_negotiated_cipher() {
    let keys = hermitix_crypto::SessionKeys {
        c2h: [1u8; 32],
        h2c: [2u8; 32],
        av: [3u8; 32],
        input: [4u8; 32],
        rekey: [5u8; 32],
    };
    let ctx = SessionContext {
        session_id: [9, 9, 9, 9],
        epoch: 1,
        keys,
        peer_pubkey: [0u8; 32],
        protocol_version: hermitix_core::PROTOCOL_VERSION,
        peer_caps: 0,
        cipher: CipherKind::ChaCha20Poly1305,
    };
    assert_eq!(ctx.cipher_kind(), CipherKind::ChaCha20Poly1305);
}
