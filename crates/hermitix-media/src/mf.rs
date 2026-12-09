//! Media Foundation 编解码器（H264/HEVC 编码与解码）。
//! 实现按规则 22（单代码文件 ≤800 行）拆到 `mf/` 子模块，公开路径不变。

mod common;
pub use self::common::*;
mod h264;
pub use self::h264::*;
mod hevc_enc;
pub use self::hevc_enc::*;
mod hevc_dec;
pub use self::hevc_dec::*;
#[cfg(test)]
mod tests;
