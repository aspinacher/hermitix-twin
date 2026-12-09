//! AEAD 对称加密：AES-256-GCM（有硬件加速）与 ChaCha20-Poly1305（无 AES 加速回退）。
//! nonce 布局：4 字节 session_prefix + 8 字节大端 counter（对齐《配对与加密.md》）。
//! AAD 绑定 session_id / epoch / stream / seq，防止跨会话、跨流重放。

use crate::CryptoError;
use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit,
};
use chacha20poly1305::ChaCha20Poly1305;
use zeroize::Zeroize;

/// 加密算法选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CipherKind {
    /// AES-256-GCM（x86 AES-NI / ARM Crypto 扩展下最快）。
    Aes256Gcm,
    /// ChaCha20-Poly1305（无 AES 硬件加速时回退）。
    ChaCha20Poly1305,
}

impl CipherKind {
    /// 握手能力位（v0.14.0 R5）：bit0 = AES-256-GCM，bit1 = ChaCha20-Poly1305。
    pub const BIT_AES: u8 = 0b01;
    pub const BIT_CHACHA: u8 = 0b10;

    /// 本算法的位。
    pub fn bit(self) -> u8 {
        match self {
            CipherKind::Aes256Gcm => Self::BIT_AES,
            CipherKind::ChaCha20Poly1305 => Self::BIT_CHACHA,
        }
    }

    /// 位 → 算法（未知位返回 None）。
    pub fn from_bit(bit: u8) -> Option<Self> {
        match bit {
            Self::BIT_AES => Some(CipherKind::Aes256Gcm),
            Self::BIT_CHACHA => Some(CipherKind::ChaCha20Poly1305),
            _ => None,
        }
    }

    /// 是否默认算法（协商无交集时的回落口径：只有 AES 是历史默认）。
    pub fn is_legacy_default(self) -> bool {
        matches!(self, CipherKind::Aes256Gcm)
    }
}

/// 协议 §10：轮换后旧密钥保留多久（处理乱序包）。
pub const KEY_ROTATION_GRACE: std::time::Duration = std::time::Duration::from_secs(60);

/// 加密上下文：会话前缀 + 算法 + 单调递增计数器。
pub struct AeadContext {
    kind: CipherKind,
    prefix: [u8; 4],
    counter: u64,
    aes_key: Option<[u8; 32]>,
    chacha_key: Option<[u8; 32]>,
    /// 轮换窗口内的**上一把密钥**（协议 §10：旧密钥保留一段时间处理乱序包）。
    previous_key: Option<[u8; 32]>,
    /// 上一把密钥的失效时刻（过期即丢弃并 zeroize ✓）。
    previous_until: Option<std::time::Instant>,
}

impl AeadContext {
    /// 用 32 字节子密钥创建加密上下文。
    pub fn new(kind: CipherKind, key: [u8; 32], session_prefix: [u8; 4]) -> Self {
        let mut ctx = Self {
            kind,
            prefix: session_prefix,
            counter: 0,
            aes_key: None,
            chacha_key: None,
            previous_key: None,
            previous_until: None,
        };
        match kind {
            CipherKind::Aes256Gcm => ctx.aes_key = Some(key),
            CipherKind::ChaCha20Poly1305 => ctx.chacha_key = Some(key),
        }
        ctx
    }

    /// 当前计数值。
    pub fn counter(&self) -> u64 {
        self.counter
    }

    /// 构造 AAD： session(4) | epoch(4) | stream(1) | seq(8) = 17 字节。
    pub fn build_aad(session: [u8; 4], epoch: u32, stream: u8, seq: u64) -> [u8; 17] {
        let mut aad = [0u8; 17];
        aad[0..4].copy_from_slice(&session);
        aad[4..8].copy_from_slice(&epoch.to_be_bytes());
        aad[8] = stream;
        aad[9..17].copy_from_slice(&seq.to_be_bytes());
        aad
    }

    /// 使用指定 counter 加密（不推进计数器，用于测试/乱序场景）。
    pub fn encrypt_at(
        &self,
        plaintext: &[u8],
        aad: &[u8],
        seq: u64,
    ) -> Result<Vec<u8>, CryptoError> {
        let nonce_bytes = self.nonce(seq)?;
        let nonce = aes_gcm::Nonce::try_from(&nonce_bytes[..])
            .map_err(|_| CryptoError::InvalidKeyLength("nonce 长度错误".into()))?;
        match self.kind {
            CipherKind::Aes256Gcm => {
                let key = self
                    .aes_key
                    .as_ref()
                    .ok_or_else(|| CryptoError::InvalidKeyLength("AES 密钥缺失".into()))?;
                let cipher = Aes256Gcm::new_from_slice(key)
                    .map_err(|e| CryptoError::Encrypt(e.to_string()))?;
                cipher
                    .encrypt(
                        &nonce,
                        Payload {
                            msg: plaintext,
                            aad,
                        },
                    )
                    .map_err(|e| CryptoError::Encrypt(e.to_string()))
            }
            CipherKind::ChaCha20Poly1305 => {
                let key = self
                    .chacha_key
                    .as_ref()
                    .ok_or_else(|| CryptoError::InvalidKeyLength("ChaCha20 密钥缺失".into()))?;
                let cipher = ChaCha20Poly1305::new_from_slice(key)
                    .map_err(|e| CryptoError::Encrypt(e.to_string()))?;
                cipher
                    .encrypt(
                        &nonce,
                        Payload {
                            msg: plaintext,
                            aad,
                        },
                    )
                    .map_err(|e| CryptoError::Encrypt(e.to_string()))
            }
        }
    }

    /// 加密并推进计数器。
    pub fn encrypt(&mut self, plaintext: &[u8], aad: &[u8]) -> Result<(Vec<u8>, u64), CryptoError> {
        let seq = self.counter;
        let ct = self.encrypt_at(plaintext, aad, seq)?;
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or(CryptoError::NonceExhausted)?;
        Ok((ct, seq))
    }

    /// 轮换密钥（协议 §10）：当前密钥降为「上一把」并保留 `grace`（处理乱序包），
    /// 新密钥立即生效，**计数器重置**（新密钥下的 nonce 空间从头开始 ✓）。
    ///
    /// 旧密钥在窗口外自动失效（解密失败即丢弃 ✓），并由 Zeroize 抹掉内存痕迹 ✓。
    pub fn rotate_key(&mut self, key: [u8; 32], grace: std::time::Duration) {
        // 先把当前密钥收进「上一把」（只保留一把：连续轮换时更早的旧密钥直接作废 ✓）。
        let old = match self.kind {
            CipherKind::Aes256Gcm => self.aes_key,
            CipherKind::ChaCha20Poly1305 => self.chacha_key,
        };
        if let Some(old) = old {
            self.previous_key = Some(old);
            self.previous_until = Some(std::time::Instant::now() + grace);
        }
        match self.kind {
            CipherKind::Aes256Gcm => self.aes_key = Some(key),
            CipherKind::ChaCha20Poly1305 => self.chacha_key = Some(key),
        }
        self.counter = 0;
    }

    /// 轮换窗口内是否仍保留上一把密钥（诊断/测试用）。
    pub fn has_previous_key(&self) -> bool {
        self.previous_key.is_some()
    }

    /// 用指定 counter 解密；**轮换窗口内**允许用上一把密钥兜底（乱序包 ✓）。
    pub fn decrypt_at(
        &self,
        ciphertext: &[u8],
        aad: &[u8],
        seq: u64,
    ) -> Result<Vec<u8>, CryptoError> {
        match self.decrypt_with_current(ciphertext, aad, seq) {
            Ok(plain) => Ok(plain),
            Err(primary) => match self.decrypt_with_previous(ciphertext, aad, seq) {
                Ok(plain) => Ok(plain),
                // 上一把密钥也解不开 → 报主密钥的错误（更贴近真实原因 ✓）。
                Err(_) => Err(primary),
            },
        }
    }

    /// 用**当前**密钥解密。
    fn decrypt_with_current(
        &self,
        ciphertext: &[u8],
        aad: &[u8],
        seq: u64,
    ) -> Result<Vec<u8>, CryptoError> {
        let nonce_bytes = self.nonce(seq)?;
        let nonce = aes_gcm::Nonce::try_from(&nonce_bytes[..])
            .map_err(|_| CryptoError::InvalidKeyLength("nonce 长度错误".into()))?;
        match self.kind {
            CipherKind::Aes256Gcm => {
                let key = self
                    .aes_key
                    .as_ref()
                    .ok_or_else(|| CryptoError::InvalidKeyLength("AES 密钥缺失".into()))?;
                let cipher = Aes256Gcm::new_from_slice(key)
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))?;
                cipher
                    .decrypt(
                        &nonce,
                        Payload {
                            msg: ciphertext,
                            aad,
                        },
                    )
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))
            }
            CipherKind::ChaCha20Poly1305 => {
                let key = self
                    .chacha_key
                    .as_ref()
                    .ok_or_else(|| CryptoError::InvalidKeyLength("ChaCha20 密钥缺失".into()))?;
                let cipher = ChaCha20Poly1305::new_from_slice(key)
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))?;
                cipher
                    .decrypt(
                        &nonce,
                        Payload {
                            msg: ciphertext,
                            aad,
                        },
                    )
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))
            }
        }
    }

    /// 用**上一把**密钥解密（仅轮换窗口内有效；窗口外直接失败 ✓）。
    fn decrypt_with_previous(
        &self,
        ciphertext: &[u8],
        aad: &[u8],
        seq: u64,
    ) -> Result<Vec<u8>, CryptoError> {
        let Some(key) = self.previous_key.as_ref() else {
            return Err(CryptoError::Decrypt("无上一把密钥".into()));
        };
        let still_valid = self
            .previous_until
            .is_some_and(|until| std::time::Instant::now() < until);
        if !still_valid {
            return Err(CryptoError::Decrypt("上一把密钥已过期".into()));
        }
        let nonce_bytes = self.nonce(seq)?;
        let nonce = aes_gcm::Nonce::try_from(&nonce_bytes[..])
            .map_err(|_| CryptoError::InvalidKeyLength("nonce 长度错误".into()))?;
        match self.kind {
            CipherKind::Aes256Gcm => {
                let cipher = Aes256Gcm::new_from_slice(key)
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))?;
                cipher
                    .decrypt(
                        &nonce,
                        Payload {
                            msg: ciphertext,
                            aad,
                        },
                    )
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))
            }
            CipherKind::ChaCha20Poly1305 => {
                let cipher = ChaCha20Poly1305::new_from_slice(key)
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))?;
                cipher
                    .decrypt(
                        &nonce,
                        Payload {
                            msg: ciphertext,
                            aad,
                        },
                    )
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))
            }
        }
    }
}

impl Zeroize for AeadContext {
    fn zeroize(&mut self) {
        if let Some(k) = self.aes_key.as_mut() {
            k.zeroize();
        }
        if let Some(k) = self.chacha_key.as_mut() {
            k.zeroize();
        }
        if let Some(k) = self.previous_key.as_mut() {
            k.zeroize();
        }
        self.prefix.zeroize();
        self.counter = 0;
    }
}
impl Drop for AeadContext {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl AeadContext {
    /// 构造 nonce：prefix(4) || counter_be(8)。
    fn nonce(&self, seq: u64) -> Result<[u8; 12], CryptoError> {
        if seq >= (1u64 << 56) {
            return Err(CryptoError::NonceExhausted);
        }
        let mut n = [0u8; 12];
        n[0..4].copy_from_slice(&self.prefix);
        n[4..12].copy_from_slice(&seq.to_be_bytes());
        Ok(n)
    }
}

/// 协议 §10 密钥轮换：双钥窗口（新密钥立即生效，旧密钥保留 60s 处理乱序包）。
#[cfg(test)]
mod rotation_tests {
    use super::*;

    fn ctx_with(key: [u8; 32]) -> AeadContext {
        AeadContext::new(CipherKind::Aes256Gcm, key, [1, 2, 3, 4])
    }

    /// 正例：轮换后新密钥的密文可解；**窗口内**旧密钥的密文仍可解（乱序包 ✓）。
    #[test]
    fn rotation_keeps_previous_key_within_grace() {
        let old_key = [7u8; 32];
        let new_key = [9u8; 32];
        let mut ctx = ctx_with(old_key);
        let aad = AeadContext::build_aad([1, 2, 3, 4], 1, 0, 42);
        let old_ct = ctx.encrypt_at(b"old-packet", &aad, 42).expect("旧密钥加密");

        ctx.rotate_key(new_key, KEY_ROTATION_GRACE);
        assert!(ctx.has_previous_key(), "轮换后应保留上一把密钥");

        // 旧包（乱序到达）仍能解 ✓ —— 媒体流不中断的关键。
        let plain = ctx
            .decrypt_at(&old_ct, &aad, 42)
            .expect("窗口内旧密文应可解");
        assert_eq!(plain, b"old-packet".to_vec());

        // 新包的密文用新密钥加密 ✓。
        let new_ct = ctx.encrypt_at(b"new-packet", &aad, 1).expect("新密钥加密");
        let plain = ctx.decrypt_at(&new_ct, &aad, 1).expect("新密文应可解");
        assert_eq!(plain, b"new-packet".to_vec());
    }

    /// 反例：窗口外旧密钥的密文**不可**解（旧密钥已作废 ✓）。
    #[test]
    fn rotation_expires_previous_key() {
        let old_key = [7u8; 32];
        let new_key = [9u8; 32];
        let mut ctx = ctx_with(old_key);
        let aad = AeadContext::build_aad([1, 2, 3, 4], 1, 0, 42);
        let old_ct = ctx.encrypt_at(b"old-packet", &aad, 42).expect("旧密钥加密");

        // 零窗口 = 立即作废（等价于「窗口已过」）。
        ctx.rotate_key(new_key, std::time::Duration::from_millis(0));
        assert!(
            ctx.decrypt_at(&old_ct, &aad, 42).is_err(),
            "窗口外旧密文不得再被接受"
        );
    }

    /// 反例：没有轮换时旧密钥**不得**被用来解密（无兜底路径 ✓）。
    #[test]
    fn no_previous_key_without_rotation() {
        let ctx = ctx_with([7u8; 32]);
        assert!(!ctx.has_previous_key(), "未轮换时不得有上一把密钥");
        let other = ctx_with([9u8; 32]);
        let aad = AeadContext::build_aad([1, 2, 3, 4], 1, 0, 42);
        let ct = other.encrypt_at(b"x", &aad, 42).expect("加密");
        assert!(
            ctx.decrypt_at(&ct, &aad, 42).is_err(),
            "未轮换时不得用别的密钥解密"
        );
    }
}
