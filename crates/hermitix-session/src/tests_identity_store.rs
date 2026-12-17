//! F-DIS/协议安全 §9：设备身份私钥**不落盘明文**（R-9）的测试。
//!
//! 缺陷（重构前）：32 字节原始私钥**明文**写进 `identity.key`，
//! 而三处设计文档都承诺「私钥仅存系统密钥环 / 永不落盘明文」。
//!
//! 本文件锁死：
//!   非受保护形式的 32 字节内容不得被误认成密文。

use super::*;

#[test]
fn identity_write_must_be_atomic() {
    let src = include_str!("identity_store.rs");
    let at = src
        .find("pub fn store_secret_at(")
        .expect("identity_store.rs 应含 store_secret_at");
    // 切片终点必须落在 UTF-8 字符边界：源码含中文注释，固定字节偏移可能
    // 切进多字节字符内部（R203 全工作区门禁实证：fcb64f8 清注释移动偏移后
    // 终点落在「式」字中间 panic）→ floor_char_boundary 回退到边界，守卫意图不变。
    let end = src.floor_char_boundary((at + 1200).min(src.len()));
    let seg = &src[at..end];
    assert!(
        seg.contains(".tmp") && seg.contains("rename"),
        "store_secret_at 必须原子写（.tmp + rename）✓ —— 非原子写在半途崩溃时会毁掉身份文件,
             进而让全部互信设备失效 ✗"
    );
    assert!(
        !seg.contains("生产路径不走这里"),
        "store_secret_at 的注释不得再声称「生产路径不走这里」✗ —— 生产确实走这里 ✓"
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
