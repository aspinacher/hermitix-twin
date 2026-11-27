//! Hermitix Twin 共享核心：常量、错误、模型、配置。
//! 本 crate 不依赖任何 UI / 网络 / 系统库，保持纯数据层。

pub mod config;
pub mod consts;
pub mod error;
pub mod model;

pub use consts::{
    CHUNK_PAYLOAD_MAX, DEFAULT_PORT, DEFAULT_FPS, DEFAULT_JPEG_QUALITY, FRAME_HEADER_LEN,
    FRAME_MAGIC, SECURE_MAGIC, SERVICE_TYPE,
};
pub use config::Config;
pub use error::{HermitixError, Result};
pub use model::{
    tag_payload, unpack_payload, DeviceInfo, FrameHeader, InputEvent, MediaKind, RoleMode,
};
