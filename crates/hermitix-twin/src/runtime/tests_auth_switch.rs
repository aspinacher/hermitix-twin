//! R-52：设备页「授权能力开关」的**端到端**链路用例。
//!
//! 覆盖：设备页动作（`toggle_permission_bits` ✓ → `set_trust_permissions` ✓）→
//! 信任库落盘 ✓ → 主机侧权限门 `PermissionGate` **立即**改判 ✓（不必重连 ✓）。
//!
//! 为什么要端到端：按钮只是「算出位图 + 落库」两步 ✓，任一步口径错都会让
//! 「用户以为收回了权限、实际主机仍在放行」✓ —— 这类缺陷单测看不出来 ✓。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_crypto::IdentityKeypair;
    use hermitix_session::{PermissionBits, TrustStore};

    /// 隔离数据根（与 runtime/tests_iso.rs 共用同一把锁 + 同一份实现 ✓）。
    use super::super::tests_iso::TestHome;

    fn current_permissions(fingerprint: &str) -> u8 {
        TrustStore::load()
            .entries()
            .into_iter()
            .find(|(fp, _)| fp == fingerprint)
            .map(|(_, d)| d.permissions)
            .expect("互信记录应存在")
    }

    /// 正例：设备页把「键鼠」关掉 → 落库 → 主机侧权限门**立刻**拒绝输入 ✓。
    #[test]
    fn switch_off_input_bit_takes_effect_on_host_gate() {
        let _home = TestHome::new();
        let key = IdentityKeypair::generate().expect("生成测试身份失败");
        let pubkey = key.public_bytes();
        let fp = TrustStore::fingerprint(&pubkey);

        let mut store = TrustStore::load();
        store
            .mark_mutual(&pubkey, "可改授权设备")
            .expect("写入互信记录失败");

        let gate = PermissionGate::new(&pubkey);
        assert!(gate.allows_input(), "默认全位 → 允许输入 ✓");

        // 设备页动作：关掉键鼠（位图计算 ✓）。
        let before = current_permissions(&fp);
        let next = crate::ui::toggle_permission_bits(before, PermissionBits::INPUT, false);
        assert_ne!(next, before, "关掉键鼠后位图必须变化 ✓");
        assert!(
            crate::trust_actions::set_trust_permissions(&fp, next).expect("写入授权失败"),
            "授权写入应被接受 ✓"
        );

        // 主机侧权限门**立即**改判（不必重连 ✓）。
        assert!(
            !gate.refresh().allows_input(),
            "收回 INPUT 后主机必须拒收该设备的输入（授权开关不得形同虚设 ✓）"
        );
        assert!(gate.refresh().allows_view(), "观看位应保留 ✓");
    }

    /// 反例：UI 未暴露的位（CLI 设的剪贴板位 ✓）**不得**被开关动作清掉 ✓。
    #[test]
    fn switch_action_keeps_non_exposed_clipboard_bit() {
        let _home = TestHome::new();
        let key = IdentityKeypair::generate().expect("生成测试身份失败");
        let pubkey = key.public_bytes();
        let fp = TrustStore::fingerprint(&pubkey);

        let mut store = TrustStore::load();
        store
            .mark_mutual(&pubkey, "带剪贴板位设备")
            .expect("写入互信记录失败");
        // CLI 设置过剪贴板位（UI 不暴露 ✓）。
        let with_clip = PermissionBits::ALL | PermissionBits::CLIPBOARD;
        store.set_permissions(&fp, with_clip).expect("设置权限失败");

        let next = crate::ui::toggle_permission_bits(with_clip, PermissionBits::AUDIO, false);
        assert_eq!(
            next & PermissionBits::CLIPBOARD,
            PermissionBits::CLIPBOARD,
            "未暴露的剪贴板位必须保留（不得被 UI 动作静默清掉 ✓）"
        );
        assert!(
            !crate::ui::capability_enabled(next, PermissionBits::AUDIO),
            "音频位应被关闭 ✓"
        );
    }

    /// 反例：已撤销的设备改授权 → **拒绝**（撤销需显式解除 ✓，不得顺带复活 ✓）。
    #[test]
    fn revoked_device_permission_change_is_rejected() {
        let _home = TestHome::new();
        let key = IdentityKeypair::generate().expect("生成测试身份失败");
        let pubkey = key.public_bytes();
        let fp = TrustStore::fingerprint(&pubkey);

        let mut store = TrustStore::load();
        store
            .mark_mutual(&pubkey, "已撤销设备")
            .expect("写入互信记录失败");
        store.revoke(&fp).expect("撤销失败");

        let next =
            crate::ui::toggle_permission_bits(PermissionBits::ALL, PermissionBits::INPUT, false);
        let err = crate::trust_actions::set_trust_permissions(&fp, next)
            .expect_err("已撤销设备改授权必须被拒绝 ✓");
        assert!(err.contains("撤销"), "错误文案须说明是撤销导致: {err}");
        // 旧权限位未被改动 ✓。
        assert_eq!(
            current_permissions(&fp),
            PermissionBits::ALL,
            "拒绝后不得写入 ✓"
        );
    }
}
