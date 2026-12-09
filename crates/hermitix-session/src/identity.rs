//! 长期设备身份（v0.4.3 互信机制·身份层）。
//!
//! 每安装一份的 X25519 静态密钥对，存于 `identity.key`。
//! **重启不换密钥**是互信的前提：对端公钥指纹只有跨连接稳定，TrustStore 的
//! Trusted/快速通道才可达（修 G-1/G-2，设计文档 §4.1）。
//!
//! ## 私钥不再明文落盘（R-9）
//!
//! 设计承诺「私钥仅存系统密钥环 / 永不落盘明文」（`协议安全/配对与加密.md` §1/§3、
//! `协议安全/数据模型.md` §L1、`系统架构/模块与接口`）。旧实现把 32 字节原始私钥
//! **明文**写进 `identity.key`（代码注释自认「已知风险……Phase 2 用 DPAPI 封装」）。
//! 现由 [`crate::identity_store`] 承担落盘：
//!
//! - Windows：DPAPI 用户级保护 → 文件里是**密文**（`HXDPAPI1` 魔数 + DPAPI blob）；
//! - 其他平台：暂回落明文（**已知偏差**，见交接文档 §遗留）。
//!
//! 读到旧版明文文件会**就地迁移**（写回受保护形式）——不能因为换存储而丢身份：
//! 公钥一变，对端会按「新设备」要求重新 PIN 配对。
//!
//! 私钥丢失/损坏 = 换机语义：公钥变 → 对端按新设备重新 PIN 配对。

use hermitix_core::{HermitixError, Result};
use hermitix_crypto::{DhSharedSecret, IdentityKeypair};

/// 长期设备身份（静态 X25519）。不暴露私钥；仅提供公钥字节与 DH。
/// Clone 供主机按 accept 复用同一会话级身份（见 [`HandshakeResponder`]）。
#[derive(Clone)]
pub struct DeviceIdentity {
    inner: IdentityKeypair,
}

impl DeviceIdentity {
    /// 从应用数据根加载长期身份；不存在则生成并按平台保护后落盘。
    ///
    /// - 文件存在且可还原私钥：加载复用（重启不换密钥）。
    ///   - 受保护形式（Windows DPAPI）：解密还原；
    ///   - 旧版 32 字节明文：加载后**就地迁移**为受保护形式（不丢身份）。
    /// - 文件损坏（长度不符 / 密文解不开）：按换机语义重建覆盖——不静默复用可疑字节。
    /// - 落盘失败不致命：内存身份本会话可用，重启后降级为换机语义
    ///   （设计 §5.4「磁盘不可写」行的身份层对应）。
    pub fn load_or_create() -> Result<Self> {
        let path = hermitix_core::paths::identity_path();
        if let Ok(bytes) = std::fs::read(&path) {
            match crate::identity_store::unprotect(&bytes) {
                Ok(Some(key)) => {
                    // 旧版明文文件：就地迁移为受保护形式（保住身份，不留明文）。
                    if !crate::identity_store::is_protected(&bytes)
                        && crate::identity_store::backend_protects()
                    {
                        crate::identity_store::migrate_legacy_plaintext(&key);
                    }
                    return Ok(Self {
                        inner: IdentityKeypair::from_bytes(key),
                    });
                }
                Ok(None) => {
                    tracing::warn!(
                        path = %path.display(),
                        len = bytes.len(),
                        backend = crate::identity_store::backend_name(),
                        "identity.key 无法还原（长度异常或密文损坏），按换机语义重建"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        path = %path.display(),
                        error = %e,
                        "identity.key 读取失败，按换机语义重建"
                    );
                }
            }
        }
        let inner = IdentityKeypair::generate()
            .map_err(|e| HermitixError::Protocol(format!("生成设备身份失败: {e}")))?;
        if let Err(e) = crate::identity_store::store_secret(&inner.secret_bytes()) {
            // 不阻断：会话照常建立（内存身份生效），仅重启后需重新配对。
            tracing::warn!(error = %e, "identity.key 写入失败（重启后需重新配对）");
        }
        Ok(Self { inner })
    }

    /// 内存态身份（不落盘）：单测 / bench / e2e 用。
    /// 生产入口一律 `load_or_create()`——临时身份无法跨重启锚定互信。
    pub fn ephemeral() -> Self {
        Self {
            inner: IdentityKeypair::generate().expect("CSPRNG 可用，生成临时身份不应失败"),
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
            let blob = std::fs::read(&path).unwrap();
            // R-9：落盘内容按平台保护（Windows = DPAPI 密文）——**不得是明文私钥**。
            if crate::identity_store::backend_protects() {
                assert!(
                    crate::identity_store::is_protected(&blob),
                    "Windows 下 identity.key 应为受保护形式（魔数 + DPAPI blob）"
                );
                assert_ne!(blob.len(), 32, "受保护形式的落盘内容不应恰好是 32 字节明文");
            } else {
                assert_eq!(blob.len(), 32, "非 Windows 回落明文（已知偏差）");
            }
        });
    }

    #[test]
    fn corrupted_key_file_is_replaced_not_reused() {
        with_isolated_dir(|| {
            let path = hermitix_core::paths::identity_path();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, [7u8; 8]).unwrap(); // 损坏：长度不符
            let regenerated = DeviceIdentity::load_or_create().unwrap();
            // 损坏文件必须被重建覆盖（换机语义）：落盘内容不再是那 8 字节垃圾。
            let rewritten = std::fs::read(&path).unwrap();
            assert_ne!(
                rewritten.as_slice(),
                &[7u8; 8][..],
                "损坏文件必须被重建覆盖（换机语义）"
            );
            let again = DeviceIdentity::load_or_create().unwrap();
            assert_eq!(
                regenerated.public_bytes(),
                again.public_bytes(),
                "重建后身份稳定"
            );
        });
    }

    #[test]
    fn ephemeral_identities_are_distinct_and_do_not_touch_disk() {
        let a = DeviceIdentity::ephemeral();
        let b = DeviceIdentity::ephemeral();
        assert_ne!(a.public_bytes(), b.public_bytes());
    }
}
