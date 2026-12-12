//! 「已连接客户端」的展示口径（R-14，纯函数，便于单测）。
//!
//! ## 口径
//!
//! - **已连接按指纹判定**（对端长期公钥指纹 = 信任库键），**不按名称**——
//!   设备名可仿冒，名称只用于展示；
//! - 已连接的行明确写出「正在看本机画面」与「删除即撤销并断开」，
//!   用户不必猜删除按钮对当前会话意味着什么。

use crate::runtime::HostClientInfo;
use crate::trf; // R-166 ✓ P2 带参词条宏 ✓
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
        (true, _, false) => "已连接 · 正在看本机画面（删除即撤销并断开）",
        (true, _, true) => "已连接 · 旧版记录重连需配对码",
        (false, true, false) => "在线 · 点击选中（不离开本页）",
        (false, false, false) => "未在线 · 等对方开启共享后自动出现",
        (false, true, true) => "在线 · 旧版记录重连需配对码",
        (false, false, true) => "未在线 · 旧版记录重连需配对码",
    };
    // R-28：授权位随行展示——权限已在主机侧真实生效（R-15/R-16），
    // 用户必须能在设备页看见自己到底授了什么。
    trf!(
        "dev.row",
        &[
            ("base", base),
            ("perm", permissions_zh),
            ("expiry", expiry_zh)
        ]
    )
}

/// 撤销按钮的 tooltip（已连接时明确说明会「撤销并断开」）。
pub(crate) fn trusted_delete_tooltip(connected: bool) -> &'static str {
    if connected {
        "撤销该设备：立即断开当前会话并保留撤销记录（重新配对可恢复）；之后需重新配对"
    } else {
        "撤销该设备：保留撤销记录（重新配对可恢复）；撤销后下次连接需重新配对"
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

    /// 正例（R-28）：次行文案必须带**授权位**——权限已在主机侧真实生效，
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

    /// 正例：已连接集合按**指纹**取（同名不同设备不得混淆）。
    #[test]
    fn connected_set_is_keyed_by_fingerprint() {
        let clients = vec![client("fp-a", "客厅主机"), client("fp-b", "客厅主机")];
        let set = connected_fingerprints(&clients);
        assert!(set.contains("fp-a"));
        assert!(set.contains("fp-b"));
        assert_eq!(set.len(), 2, "同名不同指纹是两台设备");
    }

    /// 正例：已连接行的文案点明「正在看本机画面 + 删除即撤销并断开」。
    #[test]
    fn connected_row_states_the_consequence() {
        let text = trusted_row_meta_text(false, true, false, false, "观看、键鼠输入", "");
        assert!(text.contains("已连接"), "文案要说明已连接：{text}");
        assert!(text.contains("撤销"), "文案要说明删除的后果：{text}");
        assert!(trusted_delete_tooltip(true).contains("撤销"));
        assert!(trusted_delete_tooltip(false).contains("撤销"));
    }

    /// 反例：旧记录即使已连接，也必须保留「旧版记录重连需配对码」的提示。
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

    /// 正例：未连接时保持原口径（在线/未在线/旧记录四态互不串味）。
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
