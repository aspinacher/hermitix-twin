//! 长期设备身份（v0.4.3 互信机制·身份层）。
//!
//! 每安装一份的 X25519 静态密钥对，落盘 `identity.key`（32 字节原始私钥，
//! 与 `trust.json` 同目录同权限策略）。**重启不换密钥**是互信的前提：
//! 对端公钥指纹只有跨连接稳定，TrustStore 的 Trusted/快速通道才可达
//! （修 G-1/G-2，设计文档 §4.1）。
//!
//! 已知风险（文档与代码双处明示）：私钥明文落盘，防护等同「信任库被读取
//! 即等价于设备被冒充」；Phase 2 用 Windows DPAPI（`CryptProtectData`）
//! 封装，macOS/鸿蒙走 Keychain/KeyStore。私钥丢失/损坏 = 换机语义：
//! 公钥变 → 对端按新设备重新 PIN 配对。

use hermitix_core::{HermitixError, Result};
use hermitix_crypto::{DhSharedSecret, IdentityKeypair};

/// 长期设备身份（静态 X25519）。不暴露私钥；仅提供公钥字节与 DH。
/// Clone 供主机按 accept 复用同一会话级身份（见 [`HandshakeResponder`]）。
#[derive(Clone)]
pub struct DeviceIdentity {
    inner: IdentityKeypair,
}

impl DeviceIdentity {
    /// 从应用数据根加载长期身份；不存在则生成并落盘 `identity.key`。
    ///
    /// - 文件存在且恰为 32 字节：加载复用（重启不换密钥）。
    /// - 文件损坏（长度不符）：按换机语义重建覆盖——不静默复用可疑字节。
    /// - 落盘失败不致命：内存身份本会话可用，重启后降级为换机语义
    ///   （设计 §5.4「磁盘不可写」行的身份层对应）。
    pub fn load_or_create() -> Result<Self> {
        let path = hermitix_core::paths::identity_path();
        if let Ok(bytes) = std::fs::read(&path) {
            if bytes.len() == 32 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&bytes);
                return Ok(Self {
                    inner: IdentityKeypair::from_bytes(key),
                });
            }
            tracing::warn!(
                path = %path.display(),
                len = bytes.len(),
                "identity.key 长度异常（期望 32），按换机语义重建"
            );
        }
        let inner = IdentityKeypair::generate()
            .map_err(|e| HermitixError::Protocol(format!("生成设备身份失败: {e}")))?;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, inner.secret_bytes()) {
            // 不阻断：会话照常建立（内存身份生效），仅重启后需重新配对。
            tracing::warn!(path = %path.display(), "identity.key 写入失败（重启后需重新配对）: {e}");
        }
        Ok(Self { inner })
    }

    /// 内存态身份（不落盘）：单测 / bench / e2e 用。
    /// 生产入口一律 `load_or_create()`——临时身份无法跨重启锚定互信。
    pub fn ephemeral() -> Self {
        Self {
            inner: IdentityKeypair::generate()
                .expect("CSPRNG 可用，生成临时身份不应失败"),
        }
    }

    /// 公钥字节（32 字节，可安全公开；指纹 = SHA256 前 16 字节 hex）。
    pub fn public_bytes(&self) -> [u8; 32] {
        self.inner.public_bytes()
    }

    /// 与对端公钥做 ECDH，返回共享秘密。
    pub fn diffie_hellman(&self, peer_public: [u8; 32]) -> DhSharedSecret {
        self.inner.diffie_hellman(peer_public)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermitix_core::paths::DATA_DIR_ENV;

    /// 隔离数据根（与 trust.rs 持久化用例共用 TEST_DATA_DIR_LOCK 串行，
    /// 防进程级环境变量竞态）。
    fn with_isolated_dir<T>(f: impl FnOnce() -> T) -> T {
        let _guard = crate::TEST_DATA_DIR_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("hermitix-identity-ut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var(DATA_DIR_ENV, &dir);
        let out = f();
        std::env::remove_var(DATA_DIR_ENV);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    #[test]
    fn load_or_create_is_stable_across_calls_in_isolated_dir() {
        with_isolated_dir(|| {
            let first = DeviceIdentity::load_or_create().unwrap();
            let second = DeviceIdentity::load_or_create().unwrap();
            assert_eq!(
                first.public_bytes(),
                second.public_bytes(),
                "重启不换密钥：二次加载必须是同一身份"
            );
            let path = hermitix_core::paths::identity_path();
            assert!(path.is_file(), "identity.key 应落盘: {path:?}");
            assert_eq!(std::fs::read(&path).unwrap().len(), 32, "原始私钥 32 字节");
        });
    }

    #[test]
    fn corrupted_key_file_is_replaced_not_reused() {
        with_isolated_dir(|| {
            let path = hermitix_core::paths::identity_path();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, [7u8; 8]).unwrap(); // 损坏：长度不符
            let regenerated = DeviceIdentity::load_or_create().unwrap();
            assert_eq!(
                std::fs::read(&path).unwrap().len(),
                32,
                "损坏文件必须被重建覆盖（换机语义）"
            );
            let again = DeviceIdentity::load_or_create().unwrap();
            assert_eq!(regenerated.public_bytes(), again.public_bytes(), "重建后身份稳定");
        });
    }

    #[test]
    fn ephemeral_identities_are_distinct_and_do_not_touch_disk() {
        let a = DeviceIdentity::ephemeral();
        let b = DeviceIdentity::ephemeral();
        assert_ne!(a.public_bytes(), b.public_bytes());
    }
}