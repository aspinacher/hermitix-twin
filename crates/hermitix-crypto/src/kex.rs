//! X25519 密钥交换与 HKDF-SHA256 会话密钥派生。
//!
//! 对齐《配对与加密.md》：HKDF 域分隔 info 为 `hxp-v1/<用途>`，
//! 派生 5 把独立子密钥，避免跨用途复用。

use crate::CryptoError;
use hkdf::Hkdf;
use sha2::Sha256;
use x25519_dalek::{PublicKey, SharedSecret, StaticSecret};
use zeroize::Zeroize;

/// HKDF 域分隔标签（协议线格式 hxp-v1，不随 crate 重命名）。
pub const INFO_C2H: &[u8] = b"hxp-v1/c2h";
pub const INFO_H2C: &[u8] = b"hxp-v1/h2c";
pub const INFO_AV: &[u8] = b"hxp-v1/av";
pub const INFO_INPUT: &[u8] = b"hxp-v1/input";
pub const INFO_REKEY: &[u8] = b"hxp-v1/rekey";

/// 本地身份密钥对（X25519 StaticSecret）。
pub struct IdentityKeypair {
    secret: StaticSecret,
    public: PublicKey,
}

impl IdentityKeypair {
    /// 用 CSPRNG 生成新密钥对。
    pub fn generate() -> Result<Self, CryptoError> {
        let mut bytes = [0u8; 32];
        rand::fill(&mut bytes);
        let secret = StaticSecret::from(bytes);
        bytes.zeroize();
        let public = PublicKey::from(&secret);
        Ok(Self { secret, public })
    }

    /// 从固定字节恢复（用于信任库加载）。
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        let secret = StaticSecret::from(bytes);
        let public = PublicKey::from(&secret);
        Self { secret, public }
    }

    /// 公钥字节（32 字节，可安全公开）。
    pub fn public_bytes(&self) -> [u8; 32] {
        self.public.to_bytes()
    }

    /// 与对端公钥做 ECDH，返回共享秘密。
    pub fn diffie_hellman(&self, peer_public: [u8; 32]) -> SharedSecret {
        self.secret.diffie_hellman(&PublicKey::from(peer_public))
    }
}

/// 会话密钥集合（5 把 32 字节子密钥）。
#[derive(Clone)]
pub struct SessionKeys {
    pub c2h: [u8; 32],
    pub h2c: [u8; 32],
    pub av: [u8; 32],
    pub input: [u8; 32],
    pub rekey: [u8; 32],
}

impl Zeroize for SessionKeys {
    fn zeroize(&mut self) {
        self.c2h.zeroize();
        self.h2c.zeroize();
        self.av.zeroize();
        self.input.zeroize();
        self.rekey.zeroize();
    }
}
impl Drop for SessionKeys {
    fn drop(&mut self) { self.zeroize(); }
}

/// 从 ECDH 共享秘密派生会话密钥。
///
/// - `salt`: 会话前缀（双方握手交换的 16 字节随机数），强烈建议非 None。
/// - `shared`: X25519 共享秘密。
pub fn derive_session_keys(salt: &[u8], shared: &SharedSecret) -> Result<SessionKeys, CryptoError> {
    let hk = Hkdf::<Sha256>::new(Some(salt), shared.as_bytes());
    let mut keys = SessionKeys {
        c2h: [0u8; 32], h2c: [0u8; 32], av: [0u8; 32],
        input: [0u8; 32], rekey: [0u8; 32],
    };
    for (info, out) in [
        (INFO_C2H, &mut keys.c2h),
        (INFO_H2C, &mut keys.h2c),
        (INFO_AV, &mut keys.av),
        (INFO_INPUT, &mut keys.input),
        (INFO_REKEY, &mut keys.rekey),
    ] {
        hk.expand(info, out)
            .map_err(|e| CryptoError::KeyDerivation(e.to_string()))?;
    }
    Ok(keys)
}

/// 生成 16 字节会话盐（握手随机前缀）。
pub fn random_salt() -> Result<[u8; 16], CryptoError> {
    let mut salt = [0u8; 16];
    rand::fill(&mut salt);
    Ok(salt)
}

/// 生成 6 位数字配对码（主机侧自动生成并展示，客户端抄写输入）。
/// 首位非 0，避免展示成 5 位数。
pub fn random_pin6() -> Result<String, CryptoError> {
    let mut bytes = [0u8; 16];
    rand::fill(&mut bytes);
    let mut pin = String::with_capacity(6);
    pin.push((b'1' + bytes[0] % 9) as char);
    for b in &bytes[1..] {
        pin.push((b'0' + b % 10) as char);
        if pin.len() == 6 { break; }
    }
    Ok(pin)
}
