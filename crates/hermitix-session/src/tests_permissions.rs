//! R-13：权限位（协议 §12）数据模型的测试。
//!
//! 锁死：
//! - 正例：旧信任库**无 permissions 字段** → 默认全位（既有互信不破坏）；
//!   设置权限位 → 落盘生效；重新配对（mark_mutual）**不重置**用户已收回的权限；
//! - 反例：未知指纹 → **无任何权限**（fail closed，不是默认放行）；
//!   给不存在的记录设权限 → 返回 false（不假装改成功，也不新建半条记录）。

use crate::permissions::PermissionBits;
use crate::trust::{TrustLevel, TrustStore};
use hermitix_core::paths::DATA_DIR_ENV;

fn pubkey(seed: u8) -> [u8; 32] {
    [seed; 32]
}

/// 隔离数据根（进程级环境变量是全局，必须**整个用例期间**持锁——
/// 只在构造时持锁会让并行用例互相覆盖 DATA_DIR，表现为「写盘找不到路径」）。
struct IsolatedHome {
    _guard: std::sync::MutexGuard<'static, ()>,
    dir: std::path::PathBuf,
}

impl IsolatedHome {
    fn new(tag: &str) -> Self {
        let guard = crate::TEST_DATA_DIR_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "hermitix-perm-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var(DATA_DIR_ENV, &dir);
        Self { _guard: guard, dir }
    }
}

impl Drop for IsolatedHome {
    fn drop(&mut self) {
        std::env::remove_var(DATA_DIR_ENV);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 正例 + 向后兼容：旧信任库（无 permissions 字段）→ 默认**全位**。
#[test]
fn legacy_trust_file_without_permissions_defaults_to_all() {
    let _home = IsolatedHome::new("legacy");
    let k = pubkey(11);
    let fp = TrustStore::fingerprint(&k);
    std::fs::write(
        TrustStore::path(),
        format!(
            r#"{{"devices":{{"{fp}":{{"fingerprint":"{fp}","name":"旧设备","first_seen":100,"level":"Mutual"}}}}}}"#
        ),
    )
    .unwrap();

    let store = TrustStore::load();
    let perms = store.permissions_for(&k);
    assert_eq!(
        perms.bits(),
        PermissionBits::ALL,
        "旧库缺字段必须按全位处理（否则既有互信会被突然削权）"
    );
    assert!(perms.allows_input(), "旧库默认应允许输入（向后兼容）");
}

/// 正例：设置权限位 → 落盘 → 重新加载后生效。
#[test]
fn set_permissions_persists_to_disk() {
    let _home = IsolatedHome::new("set");
    let k = pubkey(12);
    let fp = TrustStore::fingerprint(&k);
    let mut store = TrustStore::load();
    store.mark_mutual(&k, "只读设备").unwrap();

    let read_only = PermissionBits::parse("view").unwrap();
    assert!(store.set_permissions(&fp, read_only.bits()).unwrap());

    let reloaded = TrustStore::load();
    let perms = reloaded.permissions_for(&k);
    assert!(perms.allows_view(), "VIEW 位应保留");
    assert!(!perms.allows_input(), "INPUT 位应已被收回");
    assert_eq!(perms.describe(), "VIEW");
}

/// 正例：重新配对（mark_mutual）**不得**把用户收回的权限悄悄恢复成全位。
#[test]
fn reconnect_does_not_reset_permissions() {
    let _home = IsolatedHome::new("reconnect");
    let k = pubkey(13);
    let fp = TrustStore::fingerprint(&k);
    let mut store = TrustStore::load();
    store.mark_mutual(&k, "访客").unwrap();
    store
        .set_permissions(&fp, PermissionBits::parse("view").unwrap().bits())
        .unwrap();

    // 模拟重连：主机握手成功后无条件 mark_mutual（runtime.rs 的 host_mark_peer_mutual）。
    TrustStore::load().mark_mutual(&k, "访客").unwrap();

    let perms = TrustStore::load().permissions_for(&k);
    assert!(
        !perms.allows_input(),
        "重连不得把只读授权恢复成全位（授权必须扛得住一次重连）"
    );
    assert!(perms.allows_view());
}

/// 反例：未知指纹 → 无任何权限（fail closed）。
#[test]
fn unknown_fingerprint_has_no_permissions() {
    let _home = IsolatedHome::new("unknown");
    let store = TrustStore::load();
    let perms = store.permissions_for(&pubkey(14));
    assert_eq!(
        perms.bits(),
        0,
        "信任库里没有的设备 = 未授权（不是默认放行）"
    );
    assert!(!perms.allows_input());
    assert!(!perms.allows_view());
}

/// 反例：给不存在的记录设权限 → 返回 false（不假装改成功，也不新建记录）。
#[test]
fn set_permissions_on_unknown_record_reports_no_change() {
    let _home = IsolatedHome::new("miss");
    let mut store = TrustStore::load();
    assert!(
        !store
            .set_permissions("不存在的指纹", PermissionBits::ALL)
            .unwrap(),
        "不存在的记录必须返回 false"
    );
    assert!(
        TrustStore::load().entries().is_empty(),
        "不得因为设权限而凭空建出半条互信记录"
    );
}

/// 正例：权限位与信任等级互不干扰（只读访客仍是 Mutual，可走免 PIN 快速通道）。
#[test]
fn permissions_and_trust_level_are_independent() {
    let _home = IsolatedHome::new("level");
    let k = pubkey(15);
    let fp = TrustStore::fingerprint(&k);
    let mut store = TrustStore::load();
    store.mark_mutual(&k, "只读访客").unwrap();
    store
        .set_permissions(&fp, PermissionBits::parse("view").unwrap().bits())
        .unwrap();

    let reloaded = TrustStore::load();
    assert_eq!(reloaded.entries()[0].1.level, TrustLevel::Mutual);
    assert!(reloaded.is_mutually_trusted(&k));
    assert!(!reloaded.permissions_for(&k).allows_input());
}
