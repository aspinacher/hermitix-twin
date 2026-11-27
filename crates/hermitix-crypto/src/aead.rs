//! AEAD 对称加密：AES-256-GCM（有硬件加速）与 ChaCha20-Poly1305（无 AES 加速回退）。
//! nonce 布局：4 字节 session_prefix + 8 字节大端 counter（对齐《配对与加密.md》）。
//! AAD 绑定 session_id / epoch / stream / seq，防止跨会话、跨流重放。

use crate::CryptoError;
use aes_gcm::{Aes256Gcm, KeyInit, aead::{Aead, Payload}};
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

/// 加密上下文：会话前缀 + 算法 + 单调递增计数器。
pub struct AeadContext {
    kind: CipherKind,
    prefix: [u8; 4],
    counter: u64,
    aes_key: Option<[u8; 32]>,
    chacha_key: Option<[u8; 32]>,
}

impl AeadContext {
    /// 用 32 字节子密钥创建加密上下文。
    pub fn new(kind: CipherKind, key: [u8; 32], session_prefix: [u8; 4]) -> Self {
        let mut ctx = Self {
            kind, prefix: session_prefix, counter: 0,
            aes_key: None, chacha_key: None,
        };
        match kind {
            CipherKind::Aes256Gcm => ctx.aes_key = Some(key),
            CipherKind::ChaCha20Poly1305 => ctx.chacha_key = Some(key),
        }
        ctx
    }

    /// 当前计数值。
    pub fn counter(&self) -> u64 { self.counter }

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
    pub fn encrypt_at(&self, plaintext: &[u8], aad: &[u8], seq: u64) -> Result<Vec<u8>, CryptoError> {
        let nonce_bytes = self.nonce(seq)?;
        let nonce = aes_gcm::Nonce::try_from(&nonce_bytes[..])
            .map_err(|_| CryptoError::InvalidKeyLength("nonce 长度错误".into()))?;
        match self.kind {
            CipherKind::Aes256Gcm => {
                let key = self.aes_key.as_ref()
                    .ok_or_else(|| CryptoError::InvalidKeyLength("AES 密钥缺失".into()))?;
                let cipher = Aes256Gcm::new_from_slice(key)
                    .map_err(|e| CryptoError::Encrypt(e.to_string()))?;
                cipher.encrypt(&nonce, Payload { msg: plaintext, aad })
                    .map_err(|e| CryptoError::Encrypt(e.to_string()))
            }
            CipherKind::ChaCha20Poly1305 => {
                let key = self.chacha_key.as_ref()
                    .ok_or_else(|| CryptoError::InvalidKeyLength("ChaCha20 密钥缺失".into()))?;
                let cipher = ChaCha20Poly1305::new_from_slice(key)
                    .map_err(|e| CryptoError::Encrypt(e.to_string()))?;
                cipher.encrypt(&nonce, Payload { msg: plaintext, aad })
                    .map_err(|e| CryptoError::Encrypt(e.to_string()))
            }
        }
    }

    /// 加密并推进计数器。
    pub fn encrypt(&mut self, plaintext: &[u8], aad: &[u8]) -> Result<(Vec<u8>, u64), CryptoError> {
        let seq = self.counter;
        let ct = self.encrypt_at(plaintext, aad, seq)?;
        self.counter = self.counter.checked_add(1)
            .ok_or(CryptoError::NonceExhausted)?;
        Ok((ct, seq))
    }

    /// 用指定 counter 解密。
    pub fn decrypt_at(&self, ciphertext: &[u8], aad: &[u8], seq: u64) -> Result<Vec<u8>, CryptoError> {
        let nonce_bytes = self.nonce(seq)?;
        let nonce = aes_gcm::Nonce::try_from(&nonce_bytes[..])
            .map_err(|_| CryptoError::InvalidKeyLength("nonce 长度错误".into()))?;
        match self.kind {
            CipherKind::Aes256Gcm => {
                let key = self.aes_key.as_ref()
                    .ok_or_else(|| CryptoError::InvalidKeyLength("AES 密钥缺失".into()))?;
                let cipher = Aes256Gcm::new_from_slice(key)
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))?;
                cipher.decrypt(&nonce, Payload { msg: ciphertext, aad })
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))
            }
            CipherKind::ChaCha20Poly1305 => {
                let key = self.chacha_key.as_ref()
                    .ok_or_else(|| CryptoError::InvalidKeyLength("ChaCha20 密钥缺失".into()))?;
                let cipher = ChaCha20Poly1305::new_from_slice(key)
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))?;
                cipher.decrypt(&nonce, Payload { msg: ciphertext, aad })
                    .map_err(|e| CryptoError::Decrypt(e.to_string()))
            }
        }
    }
}

impl Zeroize for AeadContext {
    fn zeroize(&mut self) {
        if let Some(k) = self.aes_key.as_mut() { k.zeroize(); }
        if let Some(k) = self.chacha_key.as_mut() { k.zeroize(); }
        self.prefix.zeroize();
        self.counter = 0;
    }
}
impl Drop for AeadContext {
    fn drop(&mut self) { self.zeroize(); }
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
