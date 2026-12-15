//! 采集来源为**指定窗口**时的抓帧路径（PrintWindow + GetDIBits 读回）。
//!
//! 只在配置了 `capture_window`（标题关键字）时启用；否则调用方走整屏路径。
//! 找不到/失败一律返回 None，由调用方落回整屏并告警——不静默给黑屏。

#![cfg(windows)]

use image::imageops::resize;
use image::imageops::FilterType;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible,
    PW_RENDERFULLCONTENT,
};
// PrintWindow 函数在 Win32::Storage::Xps（windows 0.58 的实际归属）。
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};

struct EnumCtx {
    needle: String,
    found: Vec<HWND>,
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut EnumCtx);
    if IsWindowVisible(hwnd).as_bool() {
        let len = GetWindowTextLengthW(hwnd);
        if len > 0 {
            let mut buf = vec![0u16; len as usize + 1];
            let copied = GetWindowTextW(hwnd, &mut buf);
            if copied > 0 {
                let title = String::from_utf16_lossy(&buf[..copied as usize]);
                if title.contains(&ctx.needle) {
                    ctx.found.push(hwnd);
                }
            }
        }
    }
    BOOL(1)
}

/// 标题包含 needle 的可见窗口（按枚举序）。
pub fn find_windows_by_title(needle: &str) -> Vec<HWND> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut ctx = EnumCtx {
        needle: needle.to_string(),
        found: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut EnumCtx as isize));
    }
    ctx.found
}

unsafe fn readback_dc(mem: HDC, bmp: HBITMAP, w: i32, h: i32) -> Option<(Vec<u8>, u32, u32)> {
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let got = GetDIBits(
        mem,
        bmp,
        0,
        h as u32,
        Some(buf.as_mut_ptr() as *mut _),
        &mut info,
        DIB_RGB_COLORS,
    );
    if got == 0 {
        return None;
    }
    let (chunks, _rest) = buf.as_chunks_mut::<4>();
    for px in chunks {
        px.swap(0, 2);
    }
    Some((buf, w as u32, h as u32))
}

fn capture_hwnd_rgba(hwnd: HWND) -> Option<(Vec<u8>, u32, u32)> {
    unsafe {
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect).ok()?;
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        // 最小化窗口的 GetWindowRect 会返回 (-32000,-32000) 一类虚坐标，宽高可达数万；
        // 不钳住就会按 w*h*4 分配 GB 级缓冲（panic / OOM）。
        // 上限 16384（远超 8K 屏 7680）；再叠加单帧 256 MiB 上限（4K 帧仅 33 MiB）。
        const MAX_DIM: i32 = 16_384;
        if w <= 0 || h <= 0 || w > MAX_DIM || h > MAX_DIM {
            return None;
        }
        if (w as i64) * (h as i64) * 4 > 256 * 1024 * 1024 {
            return None;
        }
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        if mem.is_invalid() || bmp.is_invalid() {
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return None;
        }
        let old = SelectObject(mem, bmp);
        let flags = PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT);
        let printed = PrintWindow(hwnd, mem, flags).as_bool();
        let bytes = if printed {
            readback_dc(mem, bmp, w, h)
        } else {
            None
        };
        let _ = SelectObject(mem, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        bytes
    }
}

/// 按标题关键字抓一帧；成功返回 (RGBA, w, h)。
pub fn capture_window_frame(needle: &str) -> Option<(Vec<u8>, u32, u32)> {
    for hwnd in find_windows_by_title(needle) {
        if let Some(f) = capture_hwnd_rgba(hwnd) {
            return Some(f);
        }
    }
    None
}

/// 抓帧并按目标尺寸缩放（与整屏路径同一套尺寸规则）。
pub fn capture_window_frame_scaled(
    needle: &str,
    target: (u32, u32),
) -> Option<(Vec<u8>, u32, u32)> {
    let (bytes, w, h) = capture_window_frame(needle)?;
    if (w, h) == target {
        return Some((bytes, w, h));
    }
    let image = image::RgbaImage::from_raw(w, h, bytes)?;
    let resized = resize(&image, target.0, target.1, FilterType::Triangle);
    Some((resized.into_raw(), target.0, target.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真机自测：起记事本 → 按标题抓窗口 → 断言非空且字节数=w*h*4。
    /// （CI/无头环境会失败，故 ignore；本机 `cargo test -- --ignored` 跑。）
    #[test]
    #[ignore = "需要真实桌面与可启动记事本的本机"]
    fn live_capture_target_window() {
        let _ = std::process::Command::new("notepad").spawn();
        std::thread::sleep(std::time::Duration::from_secs(3));
        let hits = find_windows_by_title("无标题");
        assert!(!hits.is_empty(), "未找到标题含「无标题」的窗口");
        let (rgba, w, h) = capture_window_frame("无标题").expect("窗口抓取失败");
        assert_eq!(rgba.len(), (w * h * 4) as usize, "RGBA 字节数不符");
        assert!(w > 100 && h > 100, "窗口尺寸异常小: {w}x{h}");
        // 缩放路径
        let (b2, w2, h2) = capture_window_frame_scaled("无标题", (640, 360)).expect("缩放抓取失败");
        assert_eq!((w2, h2), (640, 360));
        assert_eq!(b2.len(), (640 * 360 * 4) as usize);
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/IM", "notepad.exe"])
            .status();
    }
}
