//! 安全桌面（Winlogon 登录/锁屏画面）截图（v0.12.0）。
//!
//! 用户裁决（Sunshine 模型）：「登录的时候先看到 Windows 的登录画面，然后在这
//! 个界面输入用户名密码」。登录/锁屏态下控制台会话的输入桌面是 Winlogon 安全
//! 桌面，普通权限进程既看不到也抓不到（本产品的 DXGI 采集路径在 RDP 会话里时
//! 抓的甚至是 RDP 虚拟屏——用户报障「抓错屏幕」的根因）。
//!
//! 通道：**本进程内直接抓**（用户裁决：不允许外部独立进程）。
//! SetThreadDesktop 切入当前输入桌面（登录态即 Winlogon）→ BitBlt 屏幕 DC →
//! GetDIBits 取帧 → JPEG 落盘，由 UI 直接展示（本次为单帧；连续帧流化为后续增量）。
//!
//! 权限事实（本机实测）：进程需在**交互会话**内且对桌面有访问权——普通权限
//! 进程对 Winlogon 桌面会被拒（0x80070005），因此入口要求进程为提权态
//! （首运行一次 runas 自提权，见 main.rs 的授权标记逻辑）。
//!
//! 诚实边界：GDI 截图无法覆盖硬件叠加层（视频/全屏 DirectX 应用的画面可能
//! 缺失），登录界面本身不受影响；DXGI 在高权限下能否跨会话抓 Winlogon 未在本机
//! 验证——故取 GDI 这条已被广泛使用的路径。

use crate::{tr, trf}; // R-185 ✓ 安全桌面文案走词条 ✓
use std::path::{Path, PathBuf};

/// 安全桌面截图的临时目录（应用 tmp 目录下；随会话清理）。
pub fn shot_dir() -> PathBuf {
    hermitix_core::paths::tmp_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("secure-shot")
}

/// 当前进程所在会话与主机物理控制台会话是否一致。
/// 不一致时（例如本进程跑在 RDP 会话里）抓到的只会是 RDP 自己的桌面，
/// 绝非主机本机的锁屏——必须拒绝，不能把错的图当"主机画面"展示。
#[cfg(windows)]
pub fn in_console_session() -> Result<bool, String> {
    use windows::Win32::System::RemoteDesktop::{
        ProcessIdToSessionId, WTSGetActiveConsoleSessionId,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    let console = unsafe { WTSGetActiveConsoleSessionId() };
    let mut mine = 0u32;
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut mine) }.is_err() {
        return Err(tr!("sd.no_session").into());
    }
    Ok(mine == console)
}

#[cfg(not(windows))]
pub fn in_console_session() -> Result<bool, String> {
    Ok(false)
}

/// 抓当前输入桌面（登录/锁屏态即 Winlogon 安全桌面）的原始 BGRA 帧。
/// 会话隔离硬门 + 输入桌面切换 + BitBlt + 复原桌面，是 JPEG/RGBA 两个出口的共享底座。
#[cfg(windows)]
fn grab_input_desktop_bgra() -> Result<(i32, i32, Vec<u8>), String> {
    use windows::Win32::Foundation::GetLastError;
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetThreadDesktop, OpenInputDesktop, SetThreadDesktop, DESKTOP_ACCESS_FLAGS,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;

    // 会话隔离硬门：RDP 会话里的进程抓不到物理控制台锁屏——
    // 与其把错图当"主机画面"骗人，不如明确拒绝（用户报障「抓错屏幕」的根因）。
    match in_console_session() {
        Ok(true) => {}
        Ok(false) => {
            return Err(
                "本进程在远程(RDP)会话中——GDI 只能抓本会话桌面，抓不到主机控制台的锁屏。\n\
                        要看主机本机画面：让主机以控制台会话身份启动本程序（设置→开机自启），\n\
                        由那个实例抓屏并推流；远程端只做观看。"
                    .into(),
            );
        }
        Err(e) => return Err(trf!("sd.session_fail", &[("e", &e.to_string())])),
    }

    let thread = unsafe { GetCurrentThreadId() };
    // GetThreadDesktop 返回 Result<HDESK>：拿不到原桌面就不切（避免回不去）。
    let orig = unsafe { GetThreadDesktop(thread) }
        .map_err(|e| trf!("sd.thread_desktop_fail", &[("e", &e.to_string())]))?;
    // GENERIC_ALL（0x10000000）：读屏 + SetThreadDesktop 所需的最大权限。
    let desk = unsafe {
        OpenInputDesktop(
            windows::Win32::System::StationsAndDesktops::DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_ACCESS_FLAGS(0x1000_0000), // GENERIC_ALL
        )
    }
    .map_err(|e| trf!("sd.open_input_fail", &[("e", &e.to_string())]))?;
    if unsafe { SetThreadDesktop(desk) }.is_err() {
        let err = unsafe { GetLastError() };
        unsafe {
            let _ = CloseDesktop(desk);
        }
        return Err(trf!("sd.switch_fail", &[("e", &format!("{err:?}"))]));
    }
    let capture = grab_screen();
    let _ = unsafe { SetThreadDesktop(orig) };
    unsafe {
        let _ = CloseDesktop(desk);
    }
    capture
}

/// 抓一张当前输入桌面的 JPEG（引导卡/单帧回执用）。
#[cfg(windows)]
pub fn capture_to_jpeg(out: &Path) -> Result<String, String> {
    let (w, h, bgra) = grab_input_desktop_bgra()?;
    encode_jpeg(out, w, h, &bgra)?;
    Ok(trf!(
        "sd.shot_ok",
        &[("w", &w.to_string()), ("h", &h.to_string())]
    ))
}

/// BGRA → RGBA 纯转换（与 capture_cpu_frame 的编码器输入同序：R=src[2],G=src[1],B=src[0],A=255）。
/// 像素数 = len/4；非 4 倍数长度按整像素处理（尾部余字节忽略）。
#[cfg(any(windows, test))]
pub fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = vec![0u8; bgra.len()];
    for (d, s) in rgba
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(bgra.as_chunks::<4>().0)
    {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = 255;
    }
    rgba
}

/// 抓当前输入桌面的 RGBA 帧（**推流回退源**：主机锁屏时喂给编码器，
/// 远端看到的就是主机控制台锁屏画面）。返回 (rgba, w, h)。
#[cfg(windows)]
pub fn capture_to_rgba() -> Result<(Vec<u8>, u32, u32), String> {
    let (w, h, bgra) = grab_input_desktop_bgra()?;
    let rgba = bgra_to_rgba(&bgra);
    Ok((rgba, w as u32, h as u32))
}

/// 非 Windows：无 Winlogon 概念，明确报不可用。
#[cfg(not(windows))]
pub fn capture_to_rgba() -> Result<(Vec<u8>, u32, u32), String> {
    Err(tr!("sd.win_only").into())
}

/// BitBlt 当前线程桌面的整屏（32bpp BGRA）。
#[cfg(windows)]
fn grab_screen() -> Result<(i32, i32, Vec<u8>), String> {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    if w <= 0 || h <= 0 {
        return Err(tr!("sd.size_fail").into());
    }
    let screen = unsafe { GetDC(None) };
    if screen.is_invalid() {
        return Err(tr!("sd.dc_fail").into());
    }
    let mem = unsafe { CreateCompatibleDC(screen) };
    let bmp = unsafe { CreateCompatibleBitmap(screen, w, h) };
    if mem.is_invalid() || bmp.is_invalid() {
        unsafe {
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
        }
        return Err(tr!("sd.bitmap_fail").into());
    }
    let old = unsafe { SelectObject(mem, bmp) };
    let blitted = unsafe { BitBlt(mem, 0, 0, w, h, screen, 0, 0, SRCCOPY) };
    if blitted.is_err() {
        unsafe {
            let _ = SelectObject(mem, old);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
        }
        return Err(tr!("sd.bitblt_fail").into());
    }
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
    let got = unsafe {
        GetDIBits(
            mem,
            bmp,
            0,
            h as u32,
            Some(buf.as_mut_ptr() as *mut _),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    unsafe {
        let _ = SelectObject(mem, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
    if got == 0 {
        return Err(tr!("sd.dibits_fail").into());
    }
    Ok((w, h, buf))
}

/// BGRA 转 RGB，JPEG 落盘（image crate）。
#[cfg(windows)]
fn encode_jpeg(out: &Path, w: i32, h: i32, bgra: &[u8]) -> Result<(), String> {
    let mut rgb = image::RgbImage::new(w as u32, h as u32);
    for (dst, src) in rgb.pixels_mut().zip(bgra.as_chunks::<4>().0) {
        *dst = image::Rgb([src[2], src[1], src[0]]);
    }
    image::DynamicImage::ImageRgb8(rgb)
        .save(out)
        .map_err(|e| trf!("sd.jpeg_fail", &[("e", &e.to_string())]))
}

/// 非 Windows：无 Winlogon 概念，明确报不可用。
#[cfg(not(windows))]
pub fn capture_to_jpeg(_out: &Path) -> Result<String, String> {
    Err(tr!("sd.shot_win_only").into())
}

#[cfg(test)]
mod tests {
    use super::bgra_to_rgba;

    /// BGRA→RGBA：通道序必须是 R=src[2]、G=src[1]、B=src[0]、A=255（编码器吃 RGBA 的约定）。
    #[test]
    fn bgra_to_rgba_swaps_channels_and_forces_opaque() {
        // 单像素：B=0x10 G=0x20 R=0x30 A=0x40 → R=0x30 G=0x20 B=0x10 A=255
        let out = bgra_to_rgba(&[0x10, 0x20, 0x30, 0x40]);
        assert_eq!(out, vec![0x30, 0x20, 0x10, 0xFF]);
    }

    /// 多像素逐像素转换，长度不变、每像素独立。
    #[test]
    fn bgra_to_rgba_multi_pixel_length_preserved() {
        let bgra = vec![
            0x01, 0x02, 0x03, 0x04, // px0
            0x05, 0x06, 0x07, 0x08, // px1
        ];
        let out = bgra_to_rgba(&bgra);
        assert_eq!(out.len(), 8);
        assert_eq!(&out[0..4], &[0x03, 0x02, 0x01, 0xFF]);
        assert_eq!(&out[4..8], &[0x07, 0x06, 0x05, 0xFF]);
    }

    /// 空输入 → 空输出（不 panic）。
    #[test]
    fn bgra_to_rgba_empty_input_is_empty() {
        assert!(bgra_to_rgba(&[]).is_empty());
    }

    /// 非 4 倍数长度：只转整像素，尾部余字节忽略（不越界、不 panic）。
    #[test]
    fn bgra_to_rgba_trailing_bytes_ignored() {
        let out = bgra_to_rgba(&[0x10, 0x20, 0x30, 0x40, 0xAA, 0xBB, 0xCC]); // 7 字节 = 1 整像素 + 3 余
        assert_eq!(out.len(), 7);
        assert_eq!(&out[0..4], &[0x30, 0x20, 0x10, 0xFF]);
    }

    /// 全透明像素（A=0）→ 仍强制 A=255（编码器约定：始终不透明）。
    #[test]
    fn bgra_to_rgba_alpha_always_255() {
        let out = bgra_to_rgba(&[0x00, 0x00, 0x00, 0x00]);
        assert_eq!(out[3], 0xFF);
    }
}
