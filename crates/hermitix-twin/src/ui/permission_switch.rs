//! 协议 §12 授权位的**可选能力开关**（设备页 ✓）。
//!
//! ## 决策口径（R-52 ✓，用户拍板 ✓）
//!
//! - **默认全位**：正常授权即为**可信** ✓（`PermissionBits::ALL` ✓）——本系统
//!   不做「默认受限」的姿态 ✓；授权位是**可选的额外限制** ✓。
//! - **能力即开关**：观看 / 键鼠 / 音频 / 管理各自一个独立开关 ✓；
//!   **观看也可单独关闭** ✓（主人随时收回观看权 ✓）。
//! - **CLIPBOARD 不暴露** ✓：尚无剪贴板通道 ✓ → 给了也是假能力 ✗；
//!   但 CLI 设过的该位**必须保留** ✓（见 [`toggle_permission_bits`] ✓）。
//!
//! ## 成熟案例的共通做法（参考）
//!
//! - 向日葵 / ToDesk：访问模式做成**显式可选**（仅观看 / 远程控制 ✓）→
//!   默认信任 ✓、可随时降级 ✓；
//! - Windows 远程桌面：按对象列出权限等级（完全控制 / 更改会话 / 查看 ✓）→
//!   **看得见、改得动** ✓；
//! - RustDesk：会话内对键鼠 / 剪贴板 / 文件做**独立开关** ✓。
//!
//! 共通点：**默认信任 + 能力开关可见可控** ✓ —— 本模块按此落地 ✓。

use crate::{tr, trf}; // R-186 ✓
use hermitix_session::PermissionBits;

/// 可在设备页切换的能力（位 ✓、按钮文案 ✓、提示 ✓）。
///
/// `CLIPBOARD` **不在此列** ✓（无通道 ✓ → 不给假能力 ✓）。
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

/// UI 暴露的能力位掩码（= 四个可切换位 ✓）。
pub fn switchable_mask() -> u8 {
    PERMISSION_SWITCHES
        .iter()
        .fold(0u8, |mask, (bit, _, _)| mask | bit)
}

/// 切换某个能力位后的新权限位。
///
/// **保留 UI 未暴露的位** ✓（如 CLI 设置的 `CLIPBOARD` ✓）→
/// 用户在设备页动一下开关，不会静默清掉别的能力 ✓。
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
        // 其余可切换位：原样保留 ✓（只动用户点的那一个 ✓）。
        if current & sw_bit == sw_bit {
            next |= sw_bit;
        }
    }
    next
}

/// 某能力当前是否已授权（按钮初始态 ✓）。
pub fn capability_enabled(current: u8, bit: u8) -> bool {
    current & bit == bit
}

/// 能否修改该互信记录的授权位。
///
/// **已撤销的设备不能改授权** ✓：撤销是主人的显式决定 ✓，授权编辑不应
/// 顺带把它「复活」✓（复活路径只有「解除撤销」✓）。
pub fn ensure_permission_editable(entry_revoked: bool) -> Result<(), String> {
    if entry_revoked {
        return Err(tr!("perm.revoked_hint").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 正例：默认全位（授权即可信 ✓）→ 四个开关全亮 ✓。
    #[test]
    fn default_is_all_capabilities_enabled() {
        let bits = PermissionBits::ALL;
        for (bit, _, _) in PERMISSION_SWITCHES {
            assert!(capability_enabled(bits, bit), "默认应全部授权 ✓");
        }
    }

    /// 正例：关掉「观看」→ 其余能力保留 ✓（只动用户点的那一个 ✓）。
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

    /// 反例：**UI 未暴露的位不得被静默清掉** ✓（CLI 设的剪贴板位要活下来 ✓）。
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

    /// 反例：已撤销的设备不能改授权 ✓（撤销需显式解除 ✓）。
    #[test]
    fn revoked_entry_cannot_change_permissions() {
        assert!(ensure_permission_editable(false).is_ok(), "正常记录可改 ✓");
        assert!(
            ensure_permission_editable(true).is_err(),
            "已撤销记录必须拒绝改授权（不得顺带复活）",
        );
    }
}
