//! 设备身份私钥的持久化后端（设计承诺：私钥不落盘明文）。
//!
//! ## 背景
//!
//! 设计承诺在三处独立文档里重复出现：
//!
//! - `docs/协议安全/配对与加密.md` §1 威胁模型：「设备身份私钥 | 设备被盗、恶意 App 读取 |
//!   系统密钥环存储，永不导出」；§3：`identity_priv: SecretKey, // 系统密钥环，永不落盘明文`；
//! - `docs/协议安全/数据模型.md` §L1：「L1 密钥环 | OS Keychain/**DPAPI**/Keystore/HUKS |
//!   身份私钥、master_secret、恢复票据 | 系统级，应用不可读明文」；
//! - `docs/系统架构/模块与接口-分2-10. hermitix-sessi.md`：「私钥仅存密钥环，SQLite 不存 master_secret」。
//!
//! 而实现（重构前的 `identity.rs`）把 32 字节原始私钥**明文**写进 `identity.key`，
//! 代码注释自己写着「已知风险……Phase 2 用 Windows DPAPI（`CryptProtectData`）封装」。
//! 本模块落地那个 Phase 2。
//!
//! ## 平台口径
//!
//! - **Windows**：DPAPI（`CryptProtectData` / `CryptUnprotectData`，**用户级**）→
//!   `identity.key` 里存的是**密文**（`HXDPAPI1` 魔数 + DPAPI blob），别的用户/离线拷贝
//!   拿不到明文；同用户的恶意进程仍可调 DPAPI 解开（用户级密钥环的固有边界）。
//! - **其他平台**：暂回落明文文件（**已记录的偏差**）——macOS Keychain / Linux Secret Service
//!   未实现，见交接文档 §遗留。
//!
//! ## 格式与迁移
//!
//! 落盘格式二选一，靠魔数区分：
//!
//! | 形式 | 字节 | 含义 |
//! |---|---|---|
//! | `HXDPAPI1` + DPAPI blob | 变长 | 受保护（Windows） |
//! | 原始 32 字节 | 32 | 旧版明文（迁移源） |
//!
//! 读到旧版明文时**就地迁移**（写回受保护形式）——**绝不能因为换存储而丢身份**：
//! 公钥一变，对端会按「新设备」要求重新 PIN 配对，等于把一次安全加固变成一次体验事故。

use hermitix_core::Result;

/// 身份私钥长度（X25519 原始私钥 32 字节）。
pub const SECRET_LEN: usize = 32;

/// 受保护形式的魔数（8 字节）：与旧版 32 字节明文区分。
pub const PROTECTED_MAGIC: &[u8; 8] = b"HXDPAPI1";

/// 当前平台是否提供系统级保护。
///
/// `false` = 明文落盘（其他平台尚未接系统密钥环，**已知偏差**）。
pub fn backend_protects() -> bool {
    cfg!(windows)
}

/// 后端名称（诊断/日志用）。
pub fn backend_name() -> &'static str {
    if backend_protects() {
        "Windows DPAPI（用户级）"
    } else {
        "明文文件（该平台尚未接系统密钥环）"
    }
}

/// 是否为受保护形式（带魔数）。
pub fn is_protected(blob: &[u8]) -> bool {
    blob.starts_with(PROTECTED_MAGIC)
}

/// 把私钥转成**可落盘**的字节（受保护则「魔数 + 密文」，否则明文）。
///
/// 魔数必须在这里加——落盘形式靠它区分「受保护」与「旧版明文」，
/// 少了它每次加载都会被当成无法解释 → 身份每次重建（互信全丢）。
pub fn protect(secret: &[u8; SECRET_LEN]) -> Result<Vec<u8>> {
    if !backend_protects() {
        // 非 Windows：无系统级保护，明文即原生格式（**不得**加魔数伪装成受保护）。
        return Ok(secret.to_vec());
    }
    let payload = platform::protect_payload(secret)?;
    let mut blob = Vec::with_capacity(PROTECTED_MAGIC.len() + payload.len());
    blob.extend_from_slice(PROTECTED_MAGIC);
    blob.extend_from_slice(&payload);
    Ok(blob)
}

/// 从落盘字节还原私钥。
///
/// - `Ok(Some(key))`：还原成功；
/// - `Ok(None)`：**无法解释**（不是受保护形式 / 密文损坏 / 解密失败）→ 调用方按
///   「换机语义」重建，不要把损坏当致命错误；
/// - `Err(e)`：平台后端真出错了（如 DPAPI 调用异常）。
pub fn unprotect(blob: &[u8]) -> Result<Option<[u8; SECRET_LEN]>> {
    if !is_protected(blob) {
        // 旧版明文：直接按 32 字节明文解释。
        if blob.len() == SECRET_LEN {
            let mut key = [0u8; SECRET_LEN];
            key.copy_from_slice(blob);
            return Ok(Some(key));
        }
        return Ok(None);
    }
    platform::unprotect_payload(&blob[PROTECTED_MAGIC.len()..])
}

/// 读取本机身份私钥（明文）；`None` = 尚未创建。
///
/// 读取本机身份私钥（明文）。集成测试与换机工具用 ✓；
/// 生产读取走 `DeviceIdentity::load_or_create()` ✓（它内部也调本函数族 ✓）。
pub fn local_secret() -> Result<Option<[u8; SECRET_LEN]>> {
    let path = hermitix_core::paths::identity_path();
    match std::fs::read(&path) {
        Ok(bytes) => unprotect(&bytes),
        Err(_) => Ok(None),
    }
}

/// 写入本机身份私钥（按平台保护后落盘）。
///
/// **生产入口也走这里** ✓（`DeviceIdentity::load_or_create()` 新建身份时即调本函数 ✓）——
/// 旧注释写「生产路径不走这里」是**过时且危险**的 ✓（会让人以为这里可以随便改 ✗）。
///
/// **必须原子写** ✓（2026-12-12 修 ✓）：旧实现 `fs::write(&path, blob)` 先截断再写 ✓
/// → 崩溃/断电/磁盘满在半途 ⇒ identity.key 半截损坏 ✗ → 下次启动 `load_or_create()`
/// 按设计「不静默复用可疑字节」**重建新身份** ✓ → **全部互信设备失效** ✗（用户要逐一
/// 重新配对 ✗）✓。非原子写把「一次崩溃」变成「全量重新配对」✓ 完全可防 ✓。
///
/// 口径同 `trust::TrustStore::save()` ✓：`.tmp` **同目录**（ rename 才原子 ✓）+ rename ✓；
/// rename 失败清掉临时文件 ✓ 不留半成品 ✓。
pub fn store_secret(secret: &[u8; SECRET_LEN]) -> Result<()> {
    let path = hermitix_core::paths::identity_path();
    let blob = protect(secret)?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut tmp = path.clone().into_os_string();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, &blob).map_err(|e| {
        hermitix_core::HermitixError::Protocol(format!("写入身份私钥临时文件失败: {e}"))
    })?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(hermitix_core::HermitixError::Protocol(format!(
            "身份私钥原子替换失败: {e}"
        )));
    }
    Ok(())
}

/// 把旧版明文私钥**就地迁移**为受保护形式。
///
/// 返回是否迁移成功（失败只告警——身份仍可用，只是私钥还在明文文件里）。
pub fn migrate_legacy_plaintext(secret: &[u8; SECRET_LEN]) -> bool {
    if !backend_protects() {
        return false;
    }
    match store_secret(secret) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(
                error = %e,
                "旧版明文 identity.key 迁移到系统保护形式失败——私钥仍以明文留在磁盘"
            );
            false
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::{Result, SECRET_LEN};
    use hermitix_core::HermitixError;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    /// DPAPI 加密：明文 → 密文载荷（魔数由上层统一加）。
    pub(super) fn protect_payload(secret: &[u8; SECRET_LEN]) -> Result<Vec<u8>> {
        unsafe {
            let input = CRYPT_INTEGER_BLOB {
                cbData: SECRET_LEN as u32,
                pbData: secret.as_ptr() as *mut u8,
            };
            let mut output = CRYPT_INTEGER_BLOB {
                cbData: 0,
                pbData: std::ptr::null_mut(),
            };
            CryptProtectData(
                &input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
            .map_err(|e| HermitixError::Protocol(format!("DPAPI 加密失败: {e}")))?;
            let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            let _ = LocalFree(HLOCAL(output.pbData as *mut std::ffi::c_void));
            Ok(data)
        }
    }

    /// DPAPI 解密：密文载荷 → 明文；失败（损坏/换机/用户不匹配）返回 `Ok(None)`。
    pub(super) fn unprotect_payload(payload: &[u8]) -> Result<Option<[u8; SECRET_LEN]>> {
        if payload.is_empty() {
            return Ok(None);
        }
        unsafe {
            let input = CRYPT_INTEGER_BLOB {
                cbData: payload.len() as u32,
                pbData: payload.as_ptr() as *mut u8,
            };
            let mut output = CRYPT_INTEGER_BLOB {
                cbData: 0,
                pbData: std::ptr::null_mut(),
            };
            if CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
            .is_err()
            {
                return Ok(None);
            }
            if output.cbData as usize != SECRET_LEN || output.pbData.is_null() {
                let _ = LocalFree(HLOCAL(output.pbData as *mut std::ffi::c_void));
                return Ok(None);
            }
            let mut key = [0u8; SECRET_LEN];
            key.copy_from_slice(std::slice::from_raw_parts(output.pbData, SECRET_LEN));
            let _ = LocalFree(HLOCAL(output.pbData as *mut std::ffi::c_void));
            Ok(Some(key))
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{Result, SECRET_LEN};

    /// 非 Windows：只解释 32 字节明文（无系统级保护，已记录的偏差）。
    pub(super) fn unprotect_payload(payload: &[u8]) -> Result<Option<[u8; SECRET_LEN]>> {
        if payload.len() != SECRET_LEN {
            return Ok(None);
        }
        let mut key = [0u8; SECRET_LEN];
        key.copy_from_slice(payload);
        Ok(Some(key))
    }
}
