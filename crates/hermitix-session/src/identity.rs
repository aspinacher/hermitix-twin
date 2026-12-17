//! 每安装一份的 X25519 静态密钥对，存于 `identity.key`。
//! **重启不换密钥**是互信的前提：对端公钥指纹只有跨连接稳定，TrustStore 的
//! Trusted/快速通道才可达（修 G-1/G-2，设计文档 §4.1）。
//!
//! ## 私钥不再明文落盘（R-9）
//!
//! 设计承诺「私钥仅存系统密钥环 / 永不落盘明文」（`协议安全/配对与加密.md` §1/§3、
//! **明文**写进 `identity.key`（代码注释自认「已知风险……Phase 2 用 DPAPI 封装」）。
//! 现由 [`crate::identity_store`] 承担落盘：
//!
//! - Windows：DPAPI 用户级保护 → 文件里是**密文**（`HXDPAPI1` 魔数 + DPAPI blob）；
//! - 其他平台：暂回落明文（**已知偏差**，见交接文档 §遗留）。
//!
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
    /// - 文件损坏（长度不符 / 密文解不开）：按换机语义重建覆盖——不静默复用可疑字节。
    /// - 落盘失败不致命：内存身份本会话可用，重启后降级为换机语义
    ///   （设计 §5.4「磁盘不可写」行的身份层对应）。
    ///
    /// 等价于 `Self::load_or_create_at`(&hermitix_core::paths::app_data_dir())；
    /// 平台壳要注入自己的存储位时用后者。
    pub fn load_or_create() -> Result<Self> {
        Self::load_or_create_at(&hermitix_core::paths::app_data_dir())
    }

    /// 从**指定目录**加载长期身份（`dir/identity.key`）；不存在则生成并落盘。
    ///
    /// 语义与 `Self::load_or_create` 完全一致（同一容错口径），仅存储位由
    /// 调用方注入——Android（应用 files 目录）/ macOS（Application Support）
    /// 壳没有「exe 所在目录」可绑，阶段 1b 由 bindings 传入平台存储路径。
    ///
    /// - 文件存在且可还原私钥：加载复用（重启不换密钥）；
    /// - 文件损坏（长度不符 / 密文解不开）：告警并按换机语义重建覆盖——
    ///   不静默复用可疑字节，也不报错打断连接；
    /// - 目录不存在：落盘时自动创建（含嵌套）；
    /// - 落盘失败不致命：内存身份本会话可用，重启后降级为换机语义。
    pub fn load_or_create_at(dir: &std::path::Path) -> Result<Self> {
        let path = dir.join(crate::identity_store::IDENTITY_FILE);
        if let Ok(bytes) = std::fs::read(&path) {
            match crate::identity_store::unprotect(&bytes) {
                Ok(Some(key)) => {
                    if !crate::identity_store::is_protected(&bytes)
                        && crate::identity_store::backend_protects()
                    {
                        crate::identity_store::migrate_legacy_plaintext_at(dir, &key);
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
        if let Err(e) = crate::identity_store::store_secret_at(dir, &inner.secret_bytes()) {
            // 不阻断：会话照常建立（内存身份生效），仅重启后需重新配对。
            tracing::warn!(error = %e, "identity.key 写入失败（重启后需重新配对）");
        }
        Ok(Self { inner })
    }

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

    /// `load_or_create_at` 专用临时目录（按用例名区分，防并行互踩）。
    /// 该 API 不读环境变量、不触进程级全局 → 无需 TEST_DATA_DIR_LOCK。
    fn with_at_dir<T>(name: &str, f: impl FnOnce(&std::path::Path) -> T) -> T {
        let dir = std::env::temp_dir().join(format!(
            "hermitix-identity-at-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = f(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    /// round-trip + 「重启不换」：二次加载必须还原同一身份；落盘形式与
    /// load_or_create 同口径（Windows = DPAPI 受保护，其余 = 32 字节明文回落）。
    #[test]
    fn load_or_create_at_round_trip_same_key() {
        with_at_dir("roundtrip", |dir| {
            let first = DeviceIdentity::load_or_create_at(dir).unwrap();
            let second = DeviceIdentity::load_or_create_at(dir).unwrap();
            assert_eq!(
                first.public_bytes(),
                second.public_bytes(),
                "重启不换密钥：二次加载必须是同一身份"
            );
            let path = dir.join(crate::identity_store::IDENTITY_FILE);
            assert!(path.is_file(), "identity.key 应落盘: {path:?}");
            let blob = std::fs::read(&path).unwrap();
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

    /// 目录隔离：两个目录 = 两个身份，各落各的盘；删除一个不影响另一个。
    #[test]
    fn load_or_create_at_isolates_two_dirs() {
        with_at_dir("isolate", |dir| {
            let dir_a = dir.join("a");
            let dir_b = dir.join("b");
            let a = DeviceIdentity::load_or_create_at(&dir_a).unwrap();
            let b = DeviceIdentity::load_or_create_at(&dir_b).unwrap();
            assert_ne!(
                a.public_bytes(),
                b.public_bytes(),
                "两目录 = 两身份（互不串盘）"
            );
            assert!(dir_a.join(crate::identity_store::IDENTITY_FILE).is_file());
            assert!(dir_b.join(crate::identity_store::IDENTITY_FILE).is_file());
            assert!(
                !dir.join(crate::identity_store::IDENTITY_FILE).exists(),
                "父目录不得被写入"
            );
            let _ = std::fs::remove_dir_all(&dir_a);
            let b2 = DeviceIdentity::load_or_create_at(&dir_b).unwrap();
            assert_eq!(
                b.public_bytes(),
                b2.public_bytes(),
                "删除 dir_a 不得影响 dir_b 的身份"
            );
        });
    }

    /// 坏文件容错：与 load_or_create 同一口径——不报错，告警重建（换机语义），
    /// 损坏文件被覆盖，重建后身份稳定。
    #[test]
    fn load_or_create_at_corrupted_file_is_rebuilt() {
        with_at_dir("corrupt", |dir| {
            let path = dir.join(crate::identity_store::IDENTITY_FILE);
            std::fs::write(&path, [7u8; 8]).unwrap(); // 损坏：长度不符
            let regenerated = DeviceIdentity::load_or_create_at(dir).unwrap();
            let rewritten = std::fs::read(&path).unwrap();
            assert_ne!(
                rewritten.as_slice(),
                &[7u8; 8][..],
                "损坏文件必须被重建覆盖（换机语义）"
            );
            let again = DeviceIdentity::load_or_create_at(dir).unwrap();
            assert_eq!(
                regenerated.public_bytes(),
                again.public_bytes(),
                "重建后身份稳定"
            );
        });
    }

    /// 目录不存在（平台壳首次启动的常见形态）：自动创建（含嵌套）并落盘。
    #[test]
    fn load_or_create_at_creates_missing_directory() {
        with_at_dir("mkdir", |dir| {
            let nested = dir.join("platform").join("files"); // 不存在
            let ident = DeviceIdentity::load_or_create_at(&nested).unwrap();
            assert!(
                nested.join(crate::identity_store::IDENTITY_FILE).is_file(),
                "嵌套目录应被自动创建并落盘"
            );
            let again = DeviceIdentity::load_or_create_at(&nested).unwrap();
            assert_eq!(
                ident.public_bytes(),
                again.public_bytes(),
                "自动建目录后二次加载同密钥"
            );
        });
    }

    /// 委托等价：load_or_create()（HERMITIX_DATA_DIR 口径）必须与
    /// load_or_create_at(app_data_dir()) 同身份——钉死 IDENTITY_FILE 与
    /// hermitix_core::paths::identity_path() 的文件名同步。
    #[test]
    fn load_or_create_delegates_to_load_or_create_at() {
        with_isolated_dir(|| {
            let via_env = DeviceIdentity::load_or_create().unwrap();
            let via_dir =
                DeviceIdentity::load_or_create_at(&hermitix_core::paths::app_data_dir()).unwrap();
            assert_eq!(
                via_env.public_bytes(),
                via_dir.public_bytes(),
                "load_or_create 必须等价于 load_or_create_at(app_data_dir)"
            );
        });
    }
}
