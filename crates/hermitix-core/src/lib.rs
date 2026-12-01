//! Hermitix Twin 共享核心：常量、错误、模型、配置。
//! 本 crate 不依赖任何 UI / 网络 / 系统库，保持纯数据层。

pub mod config;
pub mod consts;
pub mod error;
pub mod model;
pub mod paths;

pub use config::{clamp_update_interval_min, CaptureBackend, Config, ThemeChoice};
pub use consts::{
    CHUNK_PAYLOAD_MAX, DEFAULT_FPS, DEFAULT_JPEG_QUALITY, DEFAULT_PORT, FRAME_HEADER_LEN,
    FRAME_MAGIC, SECURE_MAGIC, SERVICE_TYPE,
};
pub use error::{HermitixError, Result};
pub use model::{
    DeviceInfo, DisplayInfo, DisplayMode, DisplayReport, FrameHeader, HostCredential, InputEvent,
    LoginOutcome, LoginReport, MediaKind, RoleMode, TrustedAuth, tag_payload, unpack_payload,
};
