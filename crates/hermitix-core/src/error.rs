//! 统一错误类型。

use crate::error_codes;
use thiserror::Error;

/// 领域统一错误根类型（原型版，覆盖各子系统）。
#[derive(Debug, Error)]
pub enum HermitixError {
    #[error("捕获错误: {0}")]
    Capture(String),
    #[error("编码错误: {0}")]
    Encode(String),
    #[error("解码错误: {0}")]
    Decode(String),
    #[error("媒体子系统错误: {0}")]
    Media(String),
    #[error("网络错误: {0}")]
    Network(String),
    #[error("输入注入错误: {0}")]
    Input(String),
    #[error("设备发现错误: {0}")]
    Discovery(String),
    #[error("配置错误: {0}")]
    Config(String),
    #[error("协议错误: {0}")]
    Protocol(String),
    #[error("无效参数: {0}")]
    InvalidArgument(String),
    /// 配对码错误：握手期校验往返失败（两端 PIN 不一致）。
    #[error("配对码不一致，握手被拒绝")]
    PinMismatch,
    /// 配对码错误次数过多：来源已被限速锁定（F-DIS-004：5 次/60s）。
    /// `retry_after_secs` = 剩余锁定秒数，调用方据此告知用户何时可重试。
    #[error("配对码错误次数过多，已锁定（{retry_after_secs} 秒后可再试）")]
    PinLocked { retry_after_secs: u32 },
    /// 互信关系失效（v0.4.3）：对端撤销互信 / 配对码已更新，需重新配对。
    /// 与 `PinMismatch` 区分——文案指向「重新配对」而非「核对当前配对码」。
    #[error("{0}")]
    TrustRevoked(String),
}

impl HermitixError {
    /// 变体名（与 FFI 错误变体、`error_codes::ERROR_CODES` 的登记名同名）。
    pub fn variant_name(&self) -> &'static str {
        match self {
            Self::Capture(_) => "Capture",
            Self::Encode(_) => "Encode",
            Self::Decode(_) => "Decode",
            Self::Media(_) => "Media",
            Self::Network(_) => "Network",
            Self::Input(_) => "Input",
            Self::Discovery(_) => "Discovery",
            Self::Config(_) => "Config",
            Self::Protocol(_) => "Protocol",
            Self::InvalidArgument(_) => "InvalidArgument",
            Self::PinMismatch => "PinMismatch",
            Self::PinLocked { .. } => "PinLocked",
            Self::TrustRevoked(_) => "TrustRevoked",
        }
    }

    /// 稳定错误码（u16，**高 4 位为域**）。
    ///
    /// 口径见 [`crate::error_codes`]（R-12）：具体条件复用权威登记码，
    /// 泛化子系统错误用该域的泛化槽 `0xX00F`。
    ///
    /// 关键点：`TrustRevoked` 用 SEC 域的 `DeviceRevoked`（0x9002），
    /// 壳层据此区分「互信被撤销」与「其他协议错」——此前它被折进泛化协议错，
    /// 撤销与普通失败在 FFI 面上无法分辨。
    pub fn code(&self) -> u16 {
        match self {
            Self::Capture(_) => error_codes::generic(error_codes::DOMAIN_HST),
            Self::Encode(_) => error_codes::generic(error_codes::DOMAIN_HST),
            Self::Decode(_) => error_codes::generic(error_codes::DOMAIN_CLI),
            Self::Media(_) => error_codes::generic(error_codes::DOMAIN_VID),
            Self::Network(_) => error_codes::generic(error_codes::DOMAIN_NET),
            Self::Input(_) => error_codes::generic(error_codes::DOMAIN_INP),
            Self::Discovery(_) => error_codes::generic(error_codes::DOMAIN_DIS),
            Self::Config(_) => error_codes::CONFIG_INVALID,
            Self::Protocol(_) => error_codes::generic(error_codes::DOMAIN_SES),
            Self::InvalidArgument(_) => error_codes::generic(error_codes::DOMAIN_SYS),
            Self::PinMismatch => error_codes::PIN_MISMATCH,
            Self::PinLocked { .. } => error_codes::PIN_LOCKED,
            Self::TrustRevoked(_) => error_codes::DEVICE_REVOKED,
        }
    }
    /// 用户可见的失败描述：**原因 + 稳定错误码 + 变体名**（R-25 / Q23）。
    ///
    /// 为什么要在文案里带码：连接失败时用户只会看到一行提示，
    /// 没有码就无法把「这次失败」准确反馈给维护方；R-12 起错误码已是稳定契约
    /// （`error_codes::ERROR_CODES`），这里只是把它**呈现**出来，不新增语义。
    ///
    /// 形如：`配对码不一致，握手被拒绝（0x1003 PinMismatch）`。
    pub fn describe_with_code(&self) -> String {
        format!("{self}（0x{:04X} {}）", self.code(), self.variant_name())
    }
}

/// 统一结果别名。
pub type Result<T> = std::result::Result<T, HermitixError>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error_codes;

    /// 全部变体各造一个，用于校验「变体名 ↔ 码」的登记关系。
    /// R-25：失败文案必须带上稳定错误码与变体名（用户可据此准确反馈）。
    #[test]
    fn describe_with_code_carries_code_and_variant() {
        let text = HermitixError::PinMismatch.describe_with_code();
        assert!(text.contains("0x1003"), "文案必须含稳定错误码：{text}");
        assert!(text.contains("PinMismatch"), "文案必须含变体名：{text}");
        let revoked = HermitixError::TrustRevoked("x".into()).describe_with_code();
        assert!(
            revoked.contains("0x9002"),
            "撤销文案必须含 SEC 域码：{revoked}"
        );
    }

    fn all_variants() -> Vec<HermitixError> {
        vec![
            HermitixError::Capture("x".into()),
            HermitixError::Encode("x".into()),
            HermitixError::Decode("x".into()),
            HermitixError::Media("x".into()),
            HermitixError::Network("x".into()),
            HermitixError::Input("x".into()),
            HermitixError::Discovery("x".into()),
            HermitixError::Config("x".into()),
            HermitixError::Protocol("x".into()),
            HermitixError::InvalidArgument("x".into()),
            HermitixError::PinMismatch,
            HermitixError::PinLocked {
                retry_after_secs: 42,
            },
            HermitixError::TrustRevoked("x".into()),
        ]
    }

    /// 正例：每个变体的码必须与登记表一致（表与实现不许漂）。
    #[test]
    fn error_codes_match_the_registry() {
        for err in all_variants() {
            let name = err.variant_name();
            let entry = error_codes::entry_of(name)
                .unwrap_or_else(|| panic!("变体 {name} 未在 error_codes::ERROR_CODES 登记"));
            assert_eq!(
                err.code(),
                entry.code,
                "{name} 的实现码与登记码不一致（表与实现漂了）"
            );
        }
    }

    /// 反例锚点：三个关键码必须是对齐后的口径值（撞号/错域的直接回归防线）。
    #[test]
    fn key_codes_use_the_aligned_numbers() {
        assert_eq!(HermitixError::PinMismatch.code(), 0x1003);
        assert_eq!(
            HermitixError::PinLocked {
                retry_after_secs: 1
            }
            .code(),
            0x1004
        );
        assert_eq!(HermitixError::TrustRevoked("x".into()).code(), 0x9002);
        assert_eq!(HermitixError::InvalidArgument("x".into()).code(), 0xA00F);
        assert_eq!(HermitixError::Protocol("x".into()).code(), 0x200F);
        assert_eq!(HermitixError::Discovery("x".into()).code(), 0x100F);
    }

    /// 正例：每个码的高 4 位必须落在已登记的域内。
    #[test]
    fn every_code_is_inside_a_known_domain() {
        for err in all_variants() {
            let code = err.code();
            assert!(
                (0x1000..=0xB000).contains(&error_codes::domain_of(code)),
                "{} 的码 {code:#06X} 不在任一域内",
                err.variant_name()
            );
        }
    }
}
