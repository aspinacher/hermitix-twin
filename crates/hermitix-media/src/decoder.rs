//! 视频解码抽象：载荷 → BGRA8（直接对应 gdk MemoryTexture 的 B8g8r8a8）。

use hermitix_core::{HermitixError, MediaKind, Result};
use image::RgbaImage;

/// 视频解码器。
pub trait VideoDecoder {
    /// 解一帧载荷；返回 (width, height, BGRA8 bytes)。
    /// 解码器内部缓冲未就绪（如需等关键帧）时返回 None。
    fn decode(&mut self, data: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>>;

    /// 解码器名称（日志/UI）。
    fn name(&self) -> String;
}

/// JPEG 解码（软编回退路径）：image crate 解出 RGBA 后交换 R/B 得 BGRA。
pub struct JpegDecoder;

impl VideoDecoder for JpegDecoder {
    fn decode(&mut self, data: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>> {
        let img = image::load_from_memory(data)
            .map_err(|e| HermitixError::Decode(format!("JPEG 解码失败: {e}")))?;
        let rgba: RgbaImage = img.to_rgba8();
        let (w, h) = (rgba.width(), rgba.height());
        let mut bgra = rgba.into_raw();
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2); // RGBA → BGRA
        }
        Ok(Some((w, h, bgra)))
    }

    fn name(&self) -> String { "JPEG（image 软解）".into() }
}

/// 不支持的解码器：跨平台软解（FFmpeg/GStreamer）属 M2-T03+ 范围。
pub struct UnsupportedDecoder;

impl VideoDecoder for UnsupportedDecoder {
    fn decode(&mut self, _data: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>> {
        Err(HermitixError::Decode(
            "当前平台无此媒体类型的解码器（H.264 解码目前仅 Windows Media Foundation 路径）".into(),
        ))
    }

    fn name(&self) -> String { "不支持".into() }
}

/// 按 MediaKind 选择解码器（能力探测：优先平台硬件解码）。
pub fn auto_decoder(kind: MediaKind) -> Box<dyn VideoDecoder> {
    match kind {
        MediaKind::Jpeg => Box::new(JpegDecoder),
        MediaKind::H264 => {
            #[cfg(windows)]
            {
                match crate::mf::H264Decoder::new() {
                    Ok(d) => { tracing::info!("使用 MF H.264 解码器"); return Box::new(d); }
                    Err(e) => tracing::warn!("MF H.264 解码器不可用，回退报错路径: {e}"),
                }
            }
            let _ = kind;
            Box::new(UnsupportedDecoder)
        }
    }
}