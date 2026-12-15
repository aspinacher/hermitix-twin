//! 测试：认证切换。

#[cfg(windows)]
mod windows_only {
    use crate::runtime::*;
    use hermitix_crypto::IdentityKeypair;
    use hermitix_session::{PermissionBits, TrustStore};

    use super::super::tests_iso::TestHome;

    fn current_permissions(fingerprint: &str) -> u8 {
        TrustStore::load()
            .entries()
            .into_iter()
            .find(|(fp, _)| fp == fingerprint)
            .map(|(_, d)| d.permissions)
            .expect("互信记录应存在")
    }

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

        let before = current_permissions(&fp);
        let next = crate::ui::toggle_permission_bits(before, PermissionBits::INPUT, false);
        assert_ne!(next, before, "关掉键鼠后位图必须变化 ✓");
        assert!(
            crate::trust_actions::set_trust_permissions(&fp, next).expect("写入授权失败"),
            "授权写入应被接受 ✓"
        );

        assert!(
            !gate.refresh().allows_input(),
            "收回 INPUT 后主机必须拒收该设备的输入（授权开关不得形同虚设 ✓）"
        );
        assert!(gate.refresh().allows_view(), "观看位应保留 ✓");
    }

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
        assert_eq!(
            current_permissions(&fp),
            PermissionBits::ALL,
            "拒绝后不得写入 ✓"
        );
    }
}
