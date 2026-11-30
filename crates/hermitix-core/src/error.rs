//! 统一错误类型。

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
    /// 互信关系失效（v0.4.3）：对端撤销互信 / 配对码已更新，需重新配对。
    /// 与 `PinMismatch` 区分——文案指向「重新配对」而非「核对当前配对码」。
    #[error("{0}")]
    TrustRevoked(String),
}

/// 统一结果别名。
pub type Result<T> = std::result::Result<T, HermitixError>;
