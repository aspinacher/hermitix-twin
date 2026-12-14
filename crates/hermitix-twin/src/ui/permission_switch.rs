//!
//!
//! ## 成熟案例的共通做法（参考）
//!
//!

use crate::tr;
use hermitix_session::PermissionBits;

pub const PERMISSION_SWITCHES: [(u8, &str, &str); 4] = [
    (
        PermissionBits::VIEW,
        "观看",
        "允许该设备观看本机画面（关闭后它看不到画面）",
    ),
    (
        PermissionBits::INPUT,
        "键鼠",
        "允许该设备向本机注入键鼠输入",
    ),
    (PermissionBits::AUDIO, "音频", "允许该设备收听本机音频"),
    (
        PermissionBits::ADMIN,
        "管理",
        "允许该设备改本机配置、撤销其他设备",
    ),
];

pub fn switchable_mask() -> u8 {
    PERMISSION_SWITCHES
        .iter()
        .fold(0u8, |mask, (bit, _, _)| mask | bit)
}

/// 切换某个能力位后的新权限位。
///
pub fn toggle_permission_bits(current: u8, bit: u8, enabled: bool) -> u8 {
    let preserved = current & !switchable_mask();
    let mut next = preserved;
    for (sw_bit, _, _) in PERMISSION_SWITCHES {
        if sw_bit == bit {
            if enabled {
                next |= sw_bit;
            }
            continue;
        }
        if current & sw_bit == sw_bit {
            next |= sw_bit;
        }
    }
    next
}

pub fn capability_enabled(current: u8, bit: u8) -> bool {
    current & bit == bit
}

/// 能否修改该互信记录的授权位。
///
pub fn ensure_permission_editable(entry_revoked: bool) -> Result<(), String> {
    if entry_revoked {
        return Err(tr!("perm.revoked_hint"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_all_capabilities_enabled() {
        let bits = PermissionBits::ALL;
        for (bit, _, _) in PERMISSION_SWITCHES {
            assert!(capability_enabled(bits, bit), "默认应全部授权 ✓");
        }
    }

    #[test]
    fn toggling_view_keeps_other_capabilities() {
        let next = toggle_permission_bits(PermissionBits::ALL, PermissionBits::VIEW, false);
        assert!(
            !capability_enabled(next, PermissionBits::VIEW),
            "观看应被关闭 ✓"
        );
        assert!(
            capability_enabled(next, PermissionBits::INPUT),
            "键鼠应保留 ✓"
        );
        assert!(
            capability_enabled(next, PermissionBits::AUDIO),
            "音频应保留 ✓"
        );
        assert!(
            capability_enabled(next, PermissionBits::ADMIN),
            "管理应保留 ✓"
        );
    }

    #[test]
    fn toggling_preserves_non_exposed_bits() {
        let current = PermissionBits::ALL | PermissionBits::CLIPBOARD;
        let next = toggle_permission_bits(current, PermissionBits::AUDIO, false);
        assert!(
            next & PermissionBits::CLIPBOARD == PermissionBits::CLIPBOARD,
            "未暴露的剪贴板位必须保留（不得静默清掉）",
        );
        assert!(
            !capability_enabled(next, PermissionBits::AUDIO),
            "音频应被关闭 ✓"
        );
    }

    #[test]
    fn revoked_entry_cannot_change_permissions() {
        assert!(ensure_permission_editable(false).is_ok(), "正常记录可改 ✓");
        assert!(
            ensure_permission_editable(true).is_err(),
            "已撤销记录必须拒绝改授权（不得顺带复活）",
        );
    }
}
