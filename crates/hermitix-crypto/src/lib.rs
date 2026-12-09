//! Hermitix Twin 加密层：X25519 + HKDF-SHA256 + AES-256-GCM / ChaCha20-Poly1305。
//! 对齐《配对与加密.md》与 D-09：端到端加密、本地信任、无中心账号。

pub mod aead;
pub mod error;
pub mod kex;

pub use aead::{AeadContext, CipherKind, KEY_ROTATION_GRACE};
pub use error::CryptoError;
pub use kex::{
    derive_session_keys, derive_session_keys_trusted, random_pin6, random_salt, DhSharedSecret,
    IdentityKeypair, SessionKeys, INFO_AV, INFO_C2H, INFO_H2C, INFO_INPUT, INFO_REKEY,
};

#[cfg(test)]
mod vectors {
    use super::*;

    /// RFC 7748 §6.1：Alice/Bob 的 X25519 共享秘密应为固定值。
    #[test]
    fn rfc7748_x25519_shared_secret() {
        let alice_priv: [u8; 32] =
            hex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let bob_priv: [u8; 32] =
            hex("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        let alice_pub_expected: [u8; 32] =
            hex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        let bob_pub_expected: [u8; 32] =
            hex("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
        let expected_shared: [u8; 32] =
            hex("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");

        let alice = IdentityKeypair::from_bytes(alice_priv);
        let bob = IdentityKeypair::from_bytes(bob_priv);
        assert_eq!(alice.public_bytes(), alice_pub_expected);
        assert_eq!(bob.public_bytes(), bob_pub_expected);
        let shared_a = alice.diffie_hellman(bob.public_bytes());
        let shared_b = bob.diffie_hellman(alice.public_bytes());
        assert_eq!(shared_a.as_bytes(), &expected_shared);
        assert_eq!(shared_b.as_bytes(), &expected_shared);
    }

    /// HKDF 确定性：相同输入派生相同会话密钥，不同 salt 不同。
    #[test]
    fn hkdf_deterministic_and_domain_separated() {
        let alice = IdentityKeypair::generate().unwrap();
        let bob = IdentityKeypair::generate().unwrap();
        let shared = alice.diffie_hellman(bob.public_bytes());
        let k1 = derive_session_keys(b"salt-000000000000", &shared).unwrap();
        let k2 = derive_session_keys(b"salt-000000000000", &shared).unwrap();
        let k3 = derive_session_keys(b"salt-111111111111", &shared).unwrap();
        assert_eq!(k1.av, k2.av);
        assert_eq!(k1.input, k2.input);
        assert_ne!(k1.av, k3.av);
        // 域分隔：五把子密钥互不相同
        assert_ne!(k1.av, k1.input);
        assert_ne!(k1.av, k1.c2h);
    }

    /// AES-256-GCM 往返 + AAD 篡改检测。
    #[test]
    fn aes_gcm_roundtrip_and_aad_tamper() {
        let key = [0x42u8; 32];
        let mut ctx = AeadContext::new(CipherKind::Aes256Gcm, key, [1, 2, 3, 4]);
        let aad = AeadContext::build_aad([9, 8, 7, 6], 1, 0, 42);
        let (ct, seq) = ctx.encrypt(b"secret-frame", &aad).unwrap();
        assert_eq!(seq, 0);
        let pt = ctx.decrypt_at(&ct, &aad, seq).unwrap();
        assert_eq!(&pt, b"secret-frame");
        // AAD 被篡改 → 解密失败
        let mut bad_aad = aad;
        bad_aad[8] = 1; // stream 从 0 改成 1
        assert!(ctx.decrypt_at(&ct, &bad_aad, seq).is_err());
    }

    /// ChaCha20-Poly1305 往返 + seq 错配检测。
    #[test]
    fn chacha20_roundtrip_and_seq_mismatch() {
        let key = [0x11u8; 32];
        let mut ctx = AeadContext::new(CipherKind::ChaCha20Poly1305, key, [7, 7, 7, 7]);
        let aad = AeadContext::build_aad([1, 2, 3, 4], 0, 1, 0);
        let (ct, seq) = ctx.encrypt(b"input-event", &aad).unwrap();
        let pt = ctx.decrypt_at(&ct, &aad, seq).unwrap();
        assert_eq!(&pt, b"input-event");
        // seq 错配 → nonce 不同 → 解密失败
        assert!(ctx.decrypt_at(&ct, &aad, seq + 1).is_err());
    }

    /// 计数器递增（每次加密 nonce 唯一）。
    #[test]
    fn counter_increments() {
        let mut ctx = AeadContext::new(CipherKind::Aes256Gcm, [0u8; 32], [0; 4]);
        let aad = [0u8; 17];
        let (_, s0) = ctx.encrypt(b"a", &aad).unwrap();
        let (_, s1) = ctx.encrypt(b"b", &aad).unwrap();
        assert_eq!((s0, s1), (0, 1));
        assert_eq!(ctx.counter(), 2);
    }

    /// 简易 hex 解析（测试用）。
    fn hex(s: &str) -> [u8; 32] {
        let mut out = [0u8; 32];
        for i in 0..32 {
            out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }
}
