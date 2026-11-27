//! 加密子系统错误。

use thiserror::Error;

/// 加密错误。
#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("密钥派生失败: {0}")]
    KeyDerivation(String),
    #[error("加密失败: {0}")]
    Encrypt(String),
    #[error("解密失败（认证标签不匹配或数据损坏）: {0}")]
    Decrypt(String),
    #[error("nonce 计数器耗尽，须轮换会话密钥")]
    NonceExhausted,
    #[error("无效的密钥长度: {0}")]
    InvalidKeyLength(String),
    #[error("随机数生成失败: {0}")]
    Random(String),
}
