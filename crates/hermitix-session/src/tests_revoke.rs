//! 协议 §9 撤销墓碑的单元测试（R-24）。
//!
//! 锁死墓碑语义：
//! - 正例：撤销 → 记录**保留** + 墓碑位/撤销时间落盘 + 免 PIN 快速通道失效 +
//!   握手按「未知设备」要求完整 PIN 配对；重新配对成功后墓碑清除；
//! - 反例：撤销不存在的记录 / 重复撤销 → 返回 false 且不改盘；
//! - 持久化：重新加载信任库后墓碑仍在（撤销不只活在内存）。

use super::*;

/// 隔离数据根守卫：信任库路径由 `HERMITIX_DATA_DIR` 决定（hermitix_core::paths）。
///
/// **必须用 crate 级共享锁** `crate::TEST_DATA_DIR_LOCK`（与 identity.rs / trust.rs /
/// tests_permissions.rs 同一把）：环境变量是**进程级**资源，两把互不知情的锁 =
/// 一个测试的 Drop 把另一个测试的隔离当场拔掉（2026-12-08 R-6 的实证教训）。
struct TestHome {
    data_dir: Option<std::ffi::OsString>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl TestHome {
    fn new(tag: &str) -> Self {
        let lock = crate::TEST_DATA_DIR_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let path = std::env::temp_dir().join(format!(
            "hermitix-session-revoke-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("创建隔离数据目录失败");
        let data_dir = std::env::var_os(hermitix_core::paths::DATA_DIR_ENV);
        std::env::set_var(hermitix_core::paths::DATA_DIR_ENV, &path);
        Self {
            data_dir,
            _lock: lock,
        }
    }
}

impl Drop for TestHome {
    fn drop(&mut self) {
        match self.data_dir.take() {
            Some(v) => std::env::set_var(hermitix_core::paths::DATA_DIR_ENV, v),
            None => std::env::remove_var(hermitix_core::paths::DATA_DIR_ENV),
        }
    }
}

/// 造一台设备的长期公钥（X25519 身份）。
fn device_key() -> [u8; 32] {
    let key = hermitix_crypto::IdentityKeypair::generate().expect("生成测试身份失败");
    key.public_bytes()
}

/// 正例：撤销 → 记录保留 + 墓碑落盘 + 快速通道失效 + 握手按未知设备。
#[test]
fn revoke_keeps_record_and_blocks_fast_path() {
    let _home = TestHome::new("keep");
    let pubkey = device_key();
    let fp = TrustStore::fingerprint(&pubkey);
    let mut store = TrustStore::load();
    store
        .mark_mutual(&pubkey, "待撤销设备")
        .expect("落互信记录失败");
    assert!(store.is_mutually_trusted(&pubkey), "前置：应先是互信");

    assert!(store.revoke(&fp).expect("撤销落盘失败"), "撤销必须成功");
    let entry = store
        .entries()
        .into_iter()
        .find(|(f, _)| f == &fp)
        .expect("撤销后记录必须保留（墓碑）");
    assert!(entry.1.revoked, "记录必须标记为已撤销");
    assert!(entry.1.revoked_at > 0, "墓碑必须记录撤销时间");
    assert!(
        !store.is_mutually_trusted(&pubkey),
        "墓碑记录不得再享有免 PIN 快速通道"
    );
    assert_eq!(
        store.check(&pubkey),
        TrustCheck::New,
        "墓碑记录握手必须按未知设备（要求完整 PIN 配对）"
    );
}

/// 正例：撤销**持久化** —— 重新加载信任库后墓碑仍在（不只活在内存）。
#[test]
fn revoke_survives_reload() {
    let _home = TestHome::new("reload");
    let pubkey = device_key();
    let fp = TrustStore::fingerprint(&pubkey);
    let mut store = TrustStore::load();
    store
        .mark_mutual(&pubkey, "持久化设备")
        .expect("落互信记录失败");
    store.revoke(&fp).expect("撤销落盘失败");

    let reloaded = TrustStore::load();
    let entry = reloaded
        .entries()
        .into_iter()
        .find(|(f, _)| f == &fp)
        .expect("重新加载后记录仍在");
    assert!(entry.1.revoked, "重启后墓碑必须仍生效");
    assert!(
        !reloaded.is_mutually_trusted(&pubkey),
        "重启后快速通道仍必须被拒"
    );
}

/// R-26 / 协议 §9：撤销是**黏性**的——重新配对**不**清除墓碑；
/// 只有主机主人显式「解除撤销」才恢复（设备可能已丢失、PIN 可能被旁人看到）。
#[test]
fn re_pair_does_not_clear_the_tombstone() {
    let _home = TestHome::new("re-pair");
    let pubkey = device_key();
    let fp = TrustStore::fingerprint(&pubkey);
    let mut store = TrustStore::load();
    store
        .mark_mutual(&pubkey, "恢复设备")
        .expect("落互信记录失败");
    store.revoke(&fp).expect("撤销落盘失败");
    assert!(!store.is_mutually_trusted(&pubkey), "撤销后先失效");

    store
        .mark_mutual(&pubkey, "恢复设备")
        .expect("重新配对落盘失败");
    assert!(
        !store.is_mutually_trusted(&pubkey),
        "重新配对**不得**自动清除墓碑（撤销是黏性的）"
    );
    let entry = store
        .entries()
        .into_iter()
        .find(|(f, _)| f == &fp)
        .expect("记录仍在");
    assert!(entry.1.revoked, "重新配对后墓碑必须仍在");

    // 只有显式「解除撤销」才恢复。
    assert!(
        store.unrevoke(&fp).expect("解除撤销落盘失败"),
        "解除撤销必须成功"
    );
    assert!(store.is_mutually_trusted(&pubkey), "解除撤销后必须恢复互信");
    let entry = store
        .entries()
        .into_iter()
        .find(|(f, _)| f == &fp)
        .expect("记录仍在");
    assert!(!entry.1.revoked, "解除撤销必须清掉墓碑位");
    assert_eq!(entry.1.revoked_at, 0, "墓碑时间必须一并清零");
}

/// 反例：撤销不存在的记录 → false 且不新建半条记录。
#[test]
fn revoke_unknown_fingerprint_is_a_no_op() {
    let _home = TestHome::new("unknown");
    let mut store = TrustStore::load();
    assert!(
        !store.revoke("不存在的指纹").expect("撤销不应报错"),
        "撤销不存在的记录必须返回 false"
    );
    assert!(store.entries().is_empty(), "不得凭空造出半条记录");
}

/// 反例：重复撤销 → 第二次 false（无改动不写盘）。
#[test]
fn revoke_twice_is_idempotent() {
    let _home = TestHome::new("twice");
    let pubkey = device_key();
    let fp = TrustStore::fingerprint(&pubkey);
    let mut store = TrustStore::load();
    store
        .mark_mutual(&pubkey, "重复撤销设备")
        .expect("落互信记录失败");
    assert!(store.revoke(&fp).expect("首次撤销失败"));
    assert!(
        !store.revoke(&fp).expect("重复撤销不应报错"),
        "已是墓碑的记录再次撤销必须返回 false"
    );
}

/// 反例：解除撤销不存在的记录 / 未撤销的记录 → false（不假装成功）。
#[test]
fn unrevoke_unknown_or_active_record_is_a_no_op() {
    let _home = TestHome::new("unrevoke-noop");
    let pubkey = device_key();
    let fp = TrustStore::fingerprint(&pubkey);
    let mut store = TrustStore::load();
    assert!(
        !store.unrevoke("不存在的指纹").expect("解除撤销不应报错"),
        "解除撤销不存在的记录必须返回 false"
    );
    store
        .mark_mutual(&pubkey, "未撤销设备")
        .expect("落互信记录失败");
    assert!(
        !store.unrevoke(&fp).expect("解除撤销不应报错"),
        "解除撤销未撤销的记录必须返回 false"
    );
}

/// 正例（R-26 / 协议 §9）：主机撤销门命中 → 握手在 ACK 之前被拒，
/// 客户端收到 `TrustRevoked`（SEC 域 0x9002）而不是只看到一个超时。
#[test]
fn revoked_peer_is_rejected_before_ack() {
    let host = HandshakeResponder::with_pin("123456").expect("构造握手应答方失败");
    let host = host.with_revocation_gate(|_| true);
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").expect("绑定应答端口失败");
    let addr = sock.local_addr().expect("取应答地址失败");
    let responder = std::thread::spawn(move || host.accept(&sock));
    let client_sock = std::net::UdpSocket::bind("127.0.0.1:0").expect("绑定客户端端口失败");
    let initiator = HandshakeInitiator::with_pin("123456").expect("构造握手发起方失败");
    let err = match initiator.handshake(&client_sock, &addr.to_string(), "被撤销设备") {
        Ok(_) => panic!("被撤销的设备必须被拒绝"),
        Err(e) => e,
    };
    assert!(
        matches!(err, HermitixError::TrustRevoked(_)),
        "必须是 TrustRevoked（指向重新配对/联系主机）：{err:?}"
    );
    assert_eq!(err.code(), 0x9002, "撤销拒绝必须带 SEC 域码 0x9002");
    let _ = responder.join();
}

/// 正例（R-31 / 协议 §12）：控制授权到期 → 权限降级为**只读 VIEW**（信任与快速通道不变）。
#[test]
fn expired_authorization_degrades_to_view_only() {
    let _home = TestHome::new("expiry");
    let pubkey = device_key();
    let fp = TrustStore::fingerprint(&pubkey);
    let mut store = TrustStore::load();
    store
        .mark_mutual(&pubkey, "限时设备")
        .expect("落互信记录失败");
    store.set_permissions(&fp, 0x1f).expect("设置权限失败");
    assert!(
        store.permissions_for(&pubkey).allows_input(),
        "前置：未到期时应有控制权"
    );

    // 设成 1 秒后到期（用 0 偏移表达「已经到期」→ 用 now-1）。
    let past = 1u64;
    assert!(
        store
            .set_authorization_expiry(&fp, Some(past))
            .expect("设置到期失败"),
        "设置到期必须成功"
    );
    let bits = store.permissions_for(&pubkey);
    assert!(bits.allows_view(), "到期后仍可观看（VIEW 保留）");
    assert!(!bits.allows_input(), "到期后不得再有控制权（INPUT 失效）");
    assert!(!bits.allows_admin(), "到期后不得再有管理权（ADMIN 失效）");
    assert!(
        store.is_mutually_trusted(&pubkey),
        "授权到期**不影响**互信（信任 ≠ 授权）"
    );
}

/// 反例：到期时间未变化 / 记录不存在 → false（不假装改成功、不写盘）。
#[test]
fn set_expiry_is_idempotent_and_guards_unknown() {
    let _home = TestHome::new("expiry-noop");
    let pubkey = device_key();
    let fp = TrustStore::fingerprint(&pubkey);
    let mut store = TrustStore::load();
    store.mark_mutual(&pubkey, "设备").expect("落互信记录失败");
    assert!(
        !store
            .set_authorization_expiry("不存在的指纹", Some(10))
            .expect("设置到期不应报错"),
        "记录不存在必须返回 false"
    );
    assert!(
        store
            .set_authorization_expiry(&fp, Some(10))
            .expect("设置到期失败"),
        "首次设置必须成功"
    );
    assert!(
        !store
            .set_authorization_expiry(&fp, Some(10))
            .expect("设置到期不应报错"),
        "到期时间未变化必须返回 false（无改动不写盘）"
    );
}
