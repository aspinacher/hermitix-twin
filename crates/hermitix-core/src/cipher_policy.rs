//! 加密算法策略（C1/C2）：本地选择 + 握手协商，绝不降级明文。
//!
//! 从 `display_profile.rs` 按规则 22 拆出。

use serde::{Deserialize, Serialize};

/// 加密算法策略。
///
/// 算法**必须两端一致**，否则解密必然失败。因此强制档只在协商成功后
/// 生效；无共同算法时**拒绝连接**，绝不降级到明文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CipherChoice {
    /// 自动：按 CPU 能力选（有 AES-NI 用 AES-GCM，否则 ChaCha20）。
    #[default]
    Auto,
    /// 强制 AES-256-GCM。
    Aes256Gcm,
    /// 强制 ChaCha20-Poly1305。
    ChaCha20Poly1305,
}

impl CipherChoice {
    /// 用户可读标签。
    pub fn label(self) -> &'static str {
        match self {
            CipherChoice::Auto => "自动",
            CipherChoice::Aes256Gcm => "AES-256-GCM",
            CipherChoice::ChaCha20Poly1305 => "ChaCha20-Poly1305",
        }
    }

    /// 握手位图：bit0 = AES-GCM，bit1 = ChaCha20。
    ///
    /// Auto 表示两种都支持（由对端与 CPU 决定实际用哪个）。
    pub fn bitmap(self) -> u8 {
        match self {
            CipherChoice::Auto => 0b11,
            CipherChoice::Aes256Gcm => 0b01,
            CipherChoice::ChaCha20Poly1305 => 0b10,
        }
    }

    /// 是否强制某一种算法（非 Auto）。
    pub fn is_forced(self) -> bool {
        !matches!(self, CipherChoice::Auto)
    }
}

/// 协商加密算法（纯函数，单测覆盖）。
///
/// local = 本端策略，peer_bitmap = 对端支持的算法位图。
///
/// 规则：
/// 1. 本端强制且对端支持 → 用强制的那个
/// 2. 本端强制但对端不支持 → None（拒绝连接，不降级）
/// 3. 本端 Auto → 取双方共同支持里本端偏好的（AES 优先，硬件加速更快）
/// 4. 无交集 → None
pub fn negotiate_cipher(local: CipherChoice, peer_bitmap: u8) -> Option<CipherChoice> {
    const AES: u8 = 0b01;
    const CHACHA: u8 = 0b10;

    match local {
        CipherChoice::Aes256Gcm => {
            if peer_bitmap & AES != 0 {
                Some(CipherChoice::Aes256Gcm)
            } else {
                None
            }
        }
        CipherChoice::ChaCha20Poly1305 => {
            if peer_bitmap & CHACHA != 0 {
                Some(CipherChoice::ChaCha20Poly1305)
            } else {
                None
            }
        }
        CipherChoice::Auto => {
            let common = local.bitmap() & peer_bitmap;
            if common & AES != 0 {
                Some(CipherChoice::Aes256Gcm)
            } else if common & CHACHA != 0 {
                Some(CipherChoice::ChaCha20Poly1305)
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cipher_bitmaps_are_correct() {
        assert_eq!(CipherChoice::Auto.bitmap(), 0b11);
        assert_eq!(CipherChoice::Aes256Gcm.bitmap(), 0b01);
        assert_eq!(CipherChoice::ChaCha20Poly1305.bitmap(), 0b10);
    }

    #[test]
    fn negotiate_auto_prefers_aes_when_both_available() {
        // 双方都支持两种 → 选 AES（硬件加速更快）
        assert_eq!(
            negotiate_cipher(CipherChoice::Auto, 0b11),
            Some(CipherChoice::Aes256Gcm)
        );
        // 对端只支持 ChaCha → 退而求其次
        assert_eq!(
            negotiate_cipher(CipherChoice::Auto, 0b10),
            Some(CipherChoice::ChaCha20Poly1305)
        );
    }

    #[test]
    fn negotiate_forced_requires_peer_support() {
        // 强制 AES，对端支持 → OK
        assert_eq!(
            negotiate_cipher(CipherChoice::Aes256Gcm, 0b01),
            Some(CipherChoice::Aes256Gcm)
        );
        // 强制 AES，对端只支持 ChaCha → 拒绝（不降级）
        assert_eq!(negotiate_cipher(CipherChoice::Aes256Gcm, 0b10), None);
        // 强制 ChaCha，对端只支持 AES → 拒绝
        assert_eq!(negotiate_cipher(CipherChoice::ChaCha20Poly1305, 0b01), None);
    }

    #[test]
    /// 正例：有交集时必须协商出算法（返回 None = 两端永远连不上）。
    /// 正例：有交集时必须协商出算法（返回 None = 两端永远连不上）。
    fn negotiate_never_returns_none_for_valid_overlap() {
        // 遍历所有组合，确保有交集时必出结果
        let choices = [
            CipherChoice::Auto,
            CipherChoice::Aes256Gcm,
            CipherChoice::ChaCha20Poly1305,
        ];
        for local in choices {
            for peer in 0u8..=3 {
                let r = negotiate_cipher(local, peer);
                let overlap = local.bitmap() & peer;
                if overlap != 0 {
                    assert!(r.is_some(), "{local:?} vs {peer:#b} 有交集却返回 None");
                } else {
                    assert!(r.is_none(), "{local:?} vs {peer:#b} 无交集却返回 Some");
                }
            }
        }
    }

    #[test]
    fn negotiate_with_zero_peer_always_fails() {
        // 对端位图 0 = 不支持任何算法 → 必须拒绝，绝不降级
        for local in [
            CipherChoice::Auto,
            CipherChoice::Aes256Gcm,
            CipherChoice::ChaCha20Poly1305,
        ] {
            assert_eq!(negotiate_cipher(local, 0), None);
        }
    }
}
