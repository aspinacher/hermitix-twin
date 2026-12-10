//! secure 测试的公共辅助（规则 22 从 tests.rs 拆出）。
//!
//! 供帧/输入/显示/音频/指令等各类用例共享，不在各主题里各写一遍。
//! 父模块私有项经 `use super::*` 可见。

use super::*;
use hermitix_crypto::{derive_session_keys, IdentityKeypair};

/// 构造一对相同的测试会话上下文（跳过网络握手，直接固定密钥）。
pub(crate) fn paired_sessions() -> (SessionContext, SessionContext) {
    let alice = IdentityKeypair::generate().unwrap();
    let bob = IdentityKeypair::generate().unwrap();
    let shared = alice.diffie_hellman(bob.public_bytes());
    let keys = derive_session_keys(b"test-salt-000000", &shared).unwrap();
    let mk = || SessionContext {
        session_id: [1, 2, 3, 4],
        epoch: 1,
        keys: keys.clone(),
        peer_pubkey: [0u8; 32],
        protocol_version: hermitix_core::PROTOCOL_VERSION,
        peer_caps: 0,
        cipher: hermitix_crypto::CipherKind::Aes256Gcm,
    };
    (mk(), mk())
}

/// 通过真实发送器生成线格式分片，但不依赖接收端重组顺序。
pub(crate) fn capture_video_packets(
    session: SessionContext,
    frames: &[Vec<u8>],
) -> Vec<(u64, Vec<Vec<u8>>)> {
    let raw = UdpSocket::bind("127.0.0.1:0").unwrap();
    raw.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let target = raw.local_addr().unwrap().to_string();
    let mut tx = SecureFrameSender::bind("127.0.0.1:0", session).unwrap();
    let mut result = Vec::new();
    for frame in frames {
        let (fid, chunks) = tx.send_frame(frame, &target).unwrap();
        let mut packets = Vec::new();
        for _ in 0..chunks {
            let mut buf = vec![0u8; 65535];
            let (n, _) = raw.recv_from(&mut buf).unwrap();
            buf.truncate(n);
            packets.push(buf);
        }
        result.push((fid, packets));
    }
    result
}
