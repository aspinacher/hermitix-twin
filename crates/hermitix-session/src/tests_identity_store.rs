//! F-DIS/协议安全 §9：设备身份私钥**不落盘明文**（R-9）的测试。
//!
//! 缺陷（重构前）：32 字节原始私钥**明文**写进 `identity.key`，
//! 而三处设计文档都承诺「私钥仅存系统密钥环 / 永不落盘明文」。
//!
//! 本文件锁死：
//! - 正例：Windows 下落盘内容是**受保护形式**（魔数 + DPAPI blob），不是明文；
//!   旧版明文文件会被**就地迁移**（身份不变 → 互信不丢）；
//! - 反例：密文损坏 / 解不开 → 按「换机语义」重建（不崩、不静默复用可疑字节）；
//!   非受保护形式的 32 字节内容不得被误认成密文。

use super::*;

/// 反例（2026-12-12 修「身份私钥非原子写」✓）：identity.key 写坏 ⇒ 下次启动
/// 按换机语义重建 ⇒ **全部互信设备失效、用户要逐一重新配对** ✗。
/// 本测试锁**源码机制** ✓（可观测行为在集成测试里已覆盖：坏文件→重建 ✓）✓：
/// `store_secret` 必须走 `.tmp` + `rename` ✓ —— 防回归成「先截断再写」✗ ✓。
#[test]
fn identity_write_must_be_atomic() {
    let src = include_str!("identity_store.rs");
    let at = src
        .find("pub fn store_secret(")
        .expect("identity_store.rs 应含 store_secret");
    let seg = &src[at..(at + 1200).min(src.len())];
    assert!(
        seg.contains(".tmp") && seg.contains("rename"),
        "store_secret 必须原子写（.tmp + rename）✓ —— 非原子写在半途崩溃时会毁掉身份文件,
             进而让全部互信设备失效 ✗"
    );
    // 过时注释也一并订正 ✓（它曾写着「生产路径不走这里」✗ 会误导后续改动 ✓）✓。
    assert!(
        !seg.contains("生产路径不走这里"),
        "store_secret 的注释不得再声称「生产路径不走这里」✗ —— 生产确实走这里 ✓"
    );
}
use crate::identity_store;
use hermitix_core::paths::DATA_DIR_ENV;

/// 隔离数据根（与 identity.rs / trust.rs 的持久化用例共用 TEST_DATA_DIR_LOCK 串行，
/// 防进程级环境变量竞态）。
fn with_isolated_dir<T>(f: impl FnOnce() -> T) -> T {
    let _guard = crate::TEST_DATA_DIR_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hermitix-idstore-ut-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var(DATA_DIR_ENV, &dir);
    let out = f();
    std::env::remove_var(DATA_DIR_ENV);
    let _ = std::fs::remove_dir_all(&dir);
    out
}

/// 正例：受保护形式与明文形式必须能**互相区分**（魔数口径）。
#[test]
fn protected_form_is_distinguishable_from_legacy_plaintext() {
    let plaintext = [0x5au8; identity_store::SECRET_LEN];
    let blob = identity_store::protect(&plaintext).unwrap();
    if identity_store::backend_protects() {
        assert!(identity_store::is_protected(&blob), "受保护形式必须带魔数");
        assert!(
            !blob.windows(plaintext.len()).any(|w| w == plaintext),
            "受保护形式的字节里不得出现明文私钥"
        );
    } else {
        assert!(
            !identity_store::is_protected(&blob),
            "非 Windows 回落明文（已知偏差），不得伪装成受保护形式"
        );
    }
    // 往返：保护 → 还原 = 原私钥。
    let restored = identity_store::unprotect(&blob).unwrap().expect("应能还原");
    assert_eq!(restored, plaintext, "保护往返必须还原出同一私钥");
}

/// 反例：32 字节明文（无魔数）按**旧版**解释；长度不对的一律「无法解释」。
#[test]
fn legacy_plaintext_is_read_but_wrong_length_is_rejected() {
    let legacy = [0x11u8; identity_store::SECRET_LEN];
    let restored = identity_store::unprotect(&legacy)
        .unwrap()
        .expect("旧版明文应可读");
    assert_eq!(restored, legacy);

    assert!(
        identity_store::unprotect(&[7u8; 8]).unwrap().is_none(),
        "长度异常必须判为无法解释（调用方按换机语义重建）"
    );
    assert!(
        identity_store::unprotect(&[]).unwrap().is_none(),
        "空内容必须判为无法解释"
    );
}

/// 正例：旧版明文文件被**就地迁移**为受保护形式，且**身份不变**（互信不丢）。
///
/// 这是本项最容易写错的一处：若迁移时重新生成密钥 → 公钥变 → 对端按「新设备」
/// 要求重新 PIN 配对，等于把一次安全加固变成一次体验事故。
#[test]
fn legacy_plaintext_file_is_migrated_without_changing_identity() {
    with_isolated_dir(|| {
        if !identity_store::backend_protects() {
            // 非 Windows：本轮无迁移（明文即原生格式）。
            return;
        }
        let path = hermitix_core::paths::identity_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let secret = [0x33u8; identity_store::SECRET_LEN];
        std::fs::write(&path, secret).unwrap();

        let _identity = DeviceIdentity::load_or_create().unwrap();

        // 迁移后：落盘内容不再是明文。
        let blob = std::fs::read(&path).unwrap();
        assert!(
            identity_store::is_protected(&blob),
            "迁移后 identity.key 应为受保护形式"
        );
        assert!(
            !blob.windows(secret.len()).any(|w| w == secret),
            "迁移后文件里不得残留明文私钥"
        );
        // 身份不变：还原出的私钥仍是原来那把。
        let restored = identity_store::local_secret().unwrap().expect("应能还原");
        assert_eq!(restored, secret, "迁移不得改变身份（否则互信全丢）");
    });
}

/// 反例：受保护内容损坏 → **按换机语义重建**，不崩溃、不静默复用可疑字节。
#[test]
fn corrupted_protected_blob_triggers_rebuild_not_crash() {
    with_isolated_dir(|| {
        if !identity_store::backend_protects() {
            return;
        }
        let path = hermitix_core::paths::identity_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // 魔数正确但密文被改 → 解不开。
        let mut blob = identity_store::protect(&[0x44u8; identity_store::SECRET_LEN]).unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 0xff;
        std::fs::write(&path, &blob).unwrap();

        let rebuilt = DeviceIdentity::load_or_create().unwrap();
        // 重建后的身份与被损坏的那把不同（没有静默复用）。
        let restored = identity_store::local_secret().unwrap().expect("应能还原");
        assert_ne!(
            restored,
            [0x44u8; identity_store::SECRET_LEN],
            "损坏的私钥不得被静默复用"
        );
        assert_eq!(
            rebuilt.public_bytes(),
            hermitix_crypto::IdentityKeypair::from_bytes(restored).public_bytes(),
            "重建后的身份应与落盘内容一致"
        );
    });
}

/// 正例：身份跨「落盘→读取→再落盘」稳定（重启不换密钥是互信的前提）。
#[test]
fn identity_survives_store_read_write_cycle() {
    with_isolated_dir(|| {
        let first = DeviceIdentity::load_or_create().unwrap();
        let secret = identity_store::local_secret().unwrap().expect("应已落盘");
        // 模拟重启：清掉内存对象，从落盘重新加载。
        let reloaded = DeviceIdentity::load_or_create().unwrap();
        assert_eq!(
            first.public_bytes(),
            reloaded.public_bytes(),
            "重启不换密钥"
        );
        assert_eq!(secret.len(), identity_store::SECRET_LEN);
    });
}
