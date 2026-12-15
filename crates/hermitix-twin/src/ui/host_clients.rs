//! ## 口径
//!
//! - **已连接按指纹判定**（对端长期公钥指纹 = 信任库键），**不按名称**——
//!   设备名可仿冒，名称只用于展示；
//! - 已连接的行明确写出「正在看本机画面」与「删除即撤销并断开」，
//!   用户不必猜删除按钮对当前会话意味着什么。

use crate::runtime::HostClientInfo;
use crate::{tr, trf};
use std::collections::BTreeSet;

/// 已连接客户端的指纹集合。
pub(crate) fn connected_fingerprints(clients: &[HostClientInfo]) -> BTreeSet<String> {
    clients.iter().map(|c| c.fingerprint.clone()).collect()
}

/// 互信设备行的次行文案（已连接 × 在线 × 旧记录 × 撤销墓碑 × 授权位）。
pub(crate) fn trusted_row_meta_text(
    online: bool,
    connected: bool,
    legacy: bool,
    revoked: bool,
    permissions_zh: &str,
    expiry_zh: &str,
) -> String {
    if revoked {
        // 墓碑态优先说明：记录保留、重新配对可恢复（协议 §9）。
        return trf!(
            "dev.revoked_row",
            &[("perm", permissions_zh), ("expiry", expiry_zh)]
        );
    }
    let base = match (connected, online, legacy) {
        (true, _, false) => tr!("dev.state_connected_watch"),
        (true, _, true) => tr!("dev.state_connected_legacy"),
        (false, true, false) => tr!("dev.state_online"),
        (false, false, false) => tr!("dev.state_offline"),
        (false, true, true) => tr!("dev.state_online_legacy"),
        (false, false, true) => tr!("dev.state_offline_legacy"),
    };
    // 用户必须能在设备页看见自己到底授了什么。
    trf!(
        "dev.row",
        &[
            ("base", &base),
            ("perm", permissions_zh),
            ("expiry", expiry_zh)
        ]
    )
}

/// 撤销按钮的 tooltip（已连接时明确说明会「撤销并断开」）。
pub(crate) fn trusted_delete_tooltip(connected: bool) -> String {
    if connected {
        tr!("tip.revoke_connected")
    } else {
        tr!("tip.revoke")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(fp: &str, name: &str) -> HostClientInfo {
        HostClientInfo {
            fingerprint: fp.into(),
            name: name.into(),
            addr: "192.168.1.9:48010".into(),
        }
    }

    /// 用户必须能在设备页看见自己授了什么。
    #[test]
    fn row_meta_shows_permission_bits() {
        let text = trusted_row_meta_text(false, true, false, false, "观看、键鼠输入", "");
        assert!(
            text.contains("权限：观看、键鼠输入"),
            "次行必须展示授权位：{text}"
        );
        let revoked = trusted_row_meta_text(false, true, false, true, "观看", "");
        assert!(
            revoked.contains("已撤销"),
            "墓碑行优先显示撤销态：{revoked}"
        );
        assert!(
            revoked.contains("权限：观看"),
            "墓碑行也要能看到授权位：{revoked}"
        );
    }

    #[test]
    fn connected_set_is_keyed_by_fingerprint() {
        let clients = vec![client("fp-a", "客厅主机"), client("fp-b", "客厅主机")];
        let set = connected_fingerprints(&clients);
        assert!(set.contains("fp-a"));
        assert!(set.contains("fp-b"));
        assert_eq!(set.len(), 2, "同名不同指纹是两台设备");
    }

    #[test]
    fn connected_row_states_the_consequence() {
        let text = trusted_row_meta_text(false, true, false, false, "观看、键鼠输入", "");
        assert!(text.contains("已连接"), "文案要说明已连接：{text}");
        assert!(text.contains("撤销"), "文案要说明删除的后果：{text}");
        assert!(trusted_delete_tooltip(true).contains("撤销"));
        assert!(trusted_delete_tooltip(false).contains("撤销"));
    }

    #[test]
    fn legacy_rows_keep_the_legacy_hint() {
        assert!(
            trusted_row_meta_text(true, true, true, false, "观看、键鼠输入", "")
                .contains("旧版记录")
        );
        assert!(
            trusted_row_meta_text(true, false, true, false, "观看、键鼠输入", "")
                .contains("旧版记录")
        );
    }

    #[test]
    fn disconnected_rows_keep_previous_wording() {
        assert!(
            trusted_row_meta_text(true, false, false, false, "观看、键鼠输入", "").contains("在线")
        );
        assert!(
            trusted_row_meta_text(false, false, false, false, "观看、键鼠输入", "")
                .contains("未在线")
        );
        assert!(
            !trusted_row_meta_text(false, false, false, false, "观看、键鼠输入", "")
                .contains("已连接")
        );
    }
}
