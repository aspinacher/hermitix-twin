//! X25519 密钥交换与 HKDF-SHA256 会话密钥派生。
//!
//! 对齐《配对与加密.md》：HKDF 域分隔 info 为 `hxp-v1/<用途>`，
//! 派生 5 把独立子密钥，避免跨用途复用。

use crate::CryptoError;
use hkdf::Hkdf;
use sha2::Sha256;
use x25519_dalek::{PublicKey, SharedSecret, StaticSecret};
use zeroize::Zeroize;

/// 转导出 DH 共享秘密类型：`hermitix_session::identity` 的方法签名需要命名它，
/// 而调用方 crate 不直接依赖 x25519-dalek（经本 crate 传出即可）。
pub use x25519_dalek::SharedSecret as DhSharedSecret;

/// HKDF 域分隔标签（协议线格式 hxp-v1，不随 crate 重命名）。
pub const INFO_C2H: &[u8] = b"hxp-v1/c2h";
pub const INFO_H2C: &[u8] = b"hxp-v1/h2c";
pub const INFO_AV: &[u8] = b"hxp-v1/av";
pub const INFO_INPUT: &[u8] = b"hxp-v1/input";
pub const INFO_REKEY: &[u8] = b"hxp-v1/rekey";

/// 信任模式（互信免 PIN 快速通道）HKDF 域分隔标签组（v0.4.3 互信机制）。
/// 与 PIN 路径 `hxp-v1/*` **密码学隔离**：同一对端同一会话，两条路径派生出
/// 不同密钥——PIN 会话录音无法在快速通道重放，反之亦然（设计文档 §4.3/§6.2-4）。
pub const INFO_T_C2H: &[u8] = b"hxp-v1t/c2h";
pub const INFO_T_H2C: &[u8] = b"hxp-v1t/h2c";
pub const INFO_T_AV: &[u8] = b"hxp-v1t/av";
pub const INFO_T_INPUT: &[u8] = b"hxp-v1t/input";
pub const INFO_T_REKEY: &[u8] = b"hxp-v1t/rekey";

/// 本地身份密钥对（X25519 StaticSecret）。
///
/// Clone：主机会话级一次加载长期身份后按 accept 复用（v0.4.3），
/// 私钥仅在进程内传递、不新增落盘点。
#[derive(Clone)]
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

    /// 私钥原始字节（32 字节，仅供 `identity.key` 落盘；调用方负责保密/zeroize）。
    pub fn secret_bytes(&self) -> [u8; 32] {
        self.secret.to_bytes()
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
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// 从 ECDH 共享秘密派生会话密钥。
///
/// - `salt`: 会话前缀（双方握手交换的 16 字节随机数），强烈建议非 None。
/// - `shared`: X25519 共享秘密。
pub fn derive_session_keys(salt: &[u8], shared: &SharedSecret) -> Result<SessionKeys, CryptoError> {
    derive_with_labels(
        salt,
        shared,
        [INFO_C2H, INFO_H2C, INFO_AV, INFO_INPUT, INFO_REKEY],
    )
}

/// 信任模式（快速通道，互信免 PIN）会话密钥派生：标签组换成 `hxp-v1t/*`，
/// **不掺入 PIN**——同一对端同一会话与 PIN 路径产出不同密钥（跨模式重放隔离）。
pub fn derive_session_keys_trusted(
    salt: &[u8],
    shared: &SharedSecret,
) -> Result<SessionKeys, CryptoError> {
    derive_with_labels(
        salt,
        shared,
        [
            INFO_T_C2H,
            INFO_T_H2C,
            INFO_T_AV,
            INFO_T_INPUT,
            INFO_T_REKEY,
        ],
    )
}

/// 标签组可插拔的派生实现（PIN 路径与信任路径共用的唯一出口）。
fn derive_with_labels(
    salt: &[u8],
    shared: &SharedSecret,
    labels: [&[u8]; 5],
) -> Result<SessionKeys, CryptoError> {
    let hk = Hkdf::<Sha256>::new(Some(salt), shared.as_bytes());
    let mut keys = SessionKeys {
        c2h: [0u8; 32],
        h2c: [0u8; 32],
        av: [0u8; 32],
        input: [0u8; 32],
        rekey: [0u8; 32],
    };
    for (info, out) in [
        (labels[0], &mut keys.c2h),
        (labels[1], &mut keys.h2c),
        (labels[2], &mut keys.av),
        (labels[3], &mut keys.input),
        (labels[4], &mut keys.rekey),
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
        if pin.len() == 6 {
            break;
        }
    }
    Ok(pin)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两个稳定密钥对做一次 DH，返回共享秘密（模拟握手双方）。
    fn shared_secret() -> SharedSecret {
        let client = IdentityKeypair::generate().unwrap();
        let host = IdentityKeypair::generate().unwrap();
        host.diffie_hellman(client.public_bytes())
    }

    #[test]
    fn pin_and_trust_labels_derive_different_keys() {
        // 跨模式隔离：同一对端同一会话，PIN 路径与信任路径必须产出不同密钥
        //（否则 PIN 会话录音可重放到快速通道，反之亦然）。
        let shared = shared_secret();
        let salt = *b"0123456789abcdef";
        let pin_keys = derive_session_keys(&salt, &shared).unwrap();
        let trust_keys = derive_session_keys_trusted(&salt, &shared).unwrap();
        assert_ne!(pin_keys.c2h, trust_keys.c2h);
        assert_ne!(pin_keys.h2c, trust_keys.h2c);
        assert_ne!(pin_keys.av, trust_keys.av);
        assert_ne!(pin_keys.input, trust_keys.input);
        assert_ne!(pin_keys.rekey, trust_keys.rekey);
        // 同标签组派生确定可复现（双方各自派生一致的前提）。
        let again = derive_session_keys_trusted(&salt, &shared).unwrap();
        assert_eq!(trust_keys.input, again.input);
    }

    #[test]
    fn identity_keypair_secret_bytes_roundtrip() {
        let kp = IdentityKeypair::generate().unwrap();
        let restored = IdentityKeypair::from_bytes(kp.secret_bytes());
        assert_eq!(
            kp.public_bytes(),
            restored.public_bytes(),
            "私钥字节往返必须还原同一公钥"
        );
    }
}
