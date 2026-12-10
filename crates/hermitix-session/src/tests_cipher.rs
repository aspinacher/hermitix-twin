//! 加密算法协商矩阵测试（规则 22 从 tests.rs 拆出）。
//!
//! 任何一格错都意味着两端实际算法不一致 → 解密必失败，故单独成册。
//! 握手辅助在兄弟模块 tests_helpers ✓；母件 tests.rs 的测试辅助按需导出。

use super::tests_helpers::*;
use super::*;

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
