//! 媒体管线（M2-T02）：捕获帧的编码与解码抽象。
//!
//! 编码：`VideoEncoder` 把 RGBA8 原始帧编成 `(MediaKind, Vec<u8>)`；
//! `select_encoder` 按配置档位选择——`Auto` 做能力探测（Windows 上有 Media
//! Foundation H.264 编码器（含硬件加速）则优先硬件编码，否则回退 JPEG 软编），
//! 强制档见 `VideoEncoderChoice`。
//! 解码：`VideoDecoder` 把载荷解成 BGRA8（直接对应 gdk MemoryTexture 的
//! `B8g8r8a8` 格式，UI 无需再做颜色转换）；`select_decoder` 按档位选择。
//!
//! 纯函数（`nv12`、`annexb`）不依赖平台 API，均有单元测试。

pub mod annexb;
pub mod decoder;
pub mod encoder;
pub mod nv12;
pub mod sps;

#[cfg(windows)]
pub mod mf;

pub use decoder::{UnsupportedDecoder, VideoDecoder, select_decoder};
pub use encoder::{VideoEncoder, auto_encoder, encoder_capabilities, select_encoder};
