//! 端口策略（P1/P2）：自动选择 + 固定报错。
//!
//! 从 `display_profile.rs` 按规则 22 拆出。

use serde::{Deserialize, Serialize};

/// 端口策略。
///
/// 端口是**双端耦合**的：服务端监听哪个端口，客户端就要连哪个。
/// 因此自动选择时必须把实际端口记录并广播出去，否则已配对客户端连不上。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PortMode {
    /// 自动：从首选端口起找第一个空闲端口（默认）。
    #[default]
    Auto,
    /// 固定：严格使用配置端口；被占用则报错，**不静默换端口**。
    ///
    /// 静默换端口会让已配对客户端连不上，比直接报错更糟——用户至少
    /// 能看懂「端口被占用」并去处理，而不会困惑「为什么连不上」。
    Fixed,
}

impl PortMode {
    /// 用户可读标签。
    pub fn label(self) -> &'static str {
        match self {
            PortMode::Auto => "自动选择",
            PortMode::Fixed => "固定端口",
        }
    }
    /// 是否允许自动退避到其他端口。
    pub fn allows_fallback(self) -> bool {
        matches!(self, PortMode::Auto)
    }
}

/// 自动选择端口的最大试探次数（首选端口之后）。
pub const PORT_FALLBACK_RANGE: u16 = 32;

/// 端口合法范围下界（避开特权端口）。
pub const PORT_MIN: u16 = 1024;
/// 端口合法范围上界。
pub const PORT_MAX: u16 = 65535;

/// 端口是否在合法范围内。
pub fn port_in_range(port: u16) -> bool {
    (PORT_MIN..=PORT_MAX).contains(&port)
}

/// 生成自动选端口的候选序列（纯函数，不实际 bind；便于单测）。
///
/// 返回 preferred 及其后最多 PORT_FALLBACK_RANGE 个端口，
/// 跳过超出 PORT_MAX 的值。preferred 非法时从 PORT_MIN 起。
pub fn port_candidates(preferred: u16) -> Vec<u16> {
    let start = if port_in_range(preferred) {
        preferred
    } else {
        PORT_MIN
    };
    let end = ((start as u32) + (PORT_FALLBACK_RANGE as u32)).min(PORT_MAX as u32) as u16;
    (start..=end).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_candidates_start_from_preferred() {
        let c = port_candidates(5000);
        assert_eq!(c[0], 5000);
        assert_eq!(c.len(), PORT_FALLBACK_RANGE as usize + 1);
        assert!(c.windows(2).all(|w| w[1] == w[0] + 1), "必须连续");
    }

    #[test]
    fn port_candidates_clamp_at_max() {
        let c = port_candidates(65530);
        assert_eq!(c[0], 65530);
        assert_eq!(*c.last().unwrap(), PORT_MAX, "不得越过 65535");
    }

    #[test]
    fn port_candidates_fall_back_to_min_when_invalid() {
        // 80 是特权端口，非法 → 从 PORT_MIN 起
        let c = port_candidates(80);
        assert_eq!(c[0], PORT_MIN);
        // 0 非法
        assert_eq!(port_candidates(0)[0], PORT_MIN);
    }

    #[test]
    fn port_range_check() {
        assert!(!port_in_range(80));
        assert!(port_in_range(1024));
        assert!(port_in_range(65535));
        assert!(!port_in_range(0));
    }

    #[test]
    fn port_mode_semantics() {
        assert!(PortMode::Auto.allows_fallback());
        assert!(!PortMode::Fixed.allows_fallback());
        assert_eq!(PortMode::default(), PortMode::Auto);
    }
}
