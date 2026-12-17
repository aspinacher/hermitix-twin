//! 采集来源为**指定窗口**时的抓帧路径（PrintWindow + GetDIBits 读回）。
//!
//! 只在配置了 `capture_window`（标题关键字）时启用；否则调用方走整屏路径。
//! 找不到/失败一律返回 None，由调用方落回整屏并告警——不静默给黑屏。

#![cfg(windows)]

use image::imageops::resize;
use image::imageops::FilterType;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, PW_RENDERFULLCONTENT,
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

// ---------- ②c：采集源状态（桌面 vs 指定应用窗口） ----------

/// 当前采集源：0 = 桌面（默认态）；>0 = 窗口句柄 + 1。
///
/// 线程口径：指令循环写（hostcmd::respond_capture_target），帧循环**每帧边界**读
/// （runtime/frame.rs capture_cpu_frame）——切换于下一帧边界生效，不拆管线、
/// 不重建编码器（任务②c 设计契约第 4 条的最小方案；现有 capture_window 配置
/// 同样只作用 CPU 采集路径，GPU(DXGI) 桌面复制不做逐窗采集）。
/// AtomicUsize 无锁无数据竞争；句柄按整数存储（HWND 本身非 Send/Sync，不跨线程）。
/// 窗口随时可能被关闭：读帧失败由帧循环落回桌面链（与 capture_window 落回同口径）。
static CAPTURE_TARGET: AtomicUsize = AtomicUsize::new(0);

/// 采集源切回桌面（默认态）。
pub fn set_capture_desktop() {
    CAPTURE_TARGET.store(0, Ordering::Release);
}

/// 采集源切到指定窗口。
pub fn set_capture_window(hwnd: HWND) {
    CAPTURE_TARGET.store(hwnd.0 as usize + 1, Ordering::Release);
}

/// 真 = 当前采集指定应用窗口。
pub fn capture_target_is_window() -> bool {
    CAPTURE_TARGET.load(Ordering::Acquire) != 0
}

/// 当前采集窗口句柄（None = 桌面）。
pub fn current_capture_hwnd() -> Option<HWND> {
    let v = CAPTURE_TARGET.load(Ordering::Acquire);
    if v == 0 {
        None
    } else {
        Some(HWND((v - 1) as *mut std::ffi::c_void))
    }
}

/// 从当前采集源窗口抓一帧并按目标尺寸缩放（②c 帧循环入口）。
/// None = 无窗口源 / 句柄已失效 / 窗口已关闭或 PrintWindow 失败——调用方落回
/// 桌面链（VDD/锁屏/GDI），不静默给黑屏。
pub fn capture_app_frame_scaled(target: (u32, u32)) -> Option<(Vec<u8>, u32, u32)> {
    let hwnd = current_capture_hwnd()?;
    let (bytes, w, h) = capture_hwnd_rgba(hwnd)?;
    if (w, h) == target {
        return Some((bytes, w, h));
    }
    let image = image::RgbaImage::from_raw(w, h, bytes)?;
    let resized = resize(&image, target.0, target.1, FilterType::Triangle);
    Some((resized.into_raw(), target.0, target.1))
}

/// 落回日志节流（窗口源抓帧失败）：至多每秒一条——窗口已关时帧循环 30~60fps，
/// 不节流会刷爆日志面板（tracing 与 UI 日志面板同源）。
pub fn should_log_window_fallback() -> bool {
    static LAST_LOG_MS: AtomicU64 = AtomicU64::new(0);
    let now = std::time::UNIX_EPOCH
        .elapsed()
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if now.saturating_sub(LAST_LOG_MS.load(Ordering::Acquire)) >= 1000 {
        LAST_LOG_MS.store(now, Ordering::Release);
        true
    } else {
        false
    }
}

// ---------- ②c：窗口匹配（exe_path → 进程 → 可见窗口） ----------

/// 候选窗口（②c 窗口匹配枚举结果；title 可为空串）。
pub struct WindowCandidate {
    pub hwnd: HWND,
    pub title: String,
    pub pid: u32,
}

struct EnumVisibleCtx {
    found: Vec<WindowCandidate>,
}

unsafe extern "system" fn enum_visible_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut EnumVisibleCtx);
    if IsWindowVisible(hwnd).as_bool() {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let len = GetWindowTextLengthW(hwnd);
        let mut title = String::new();
        if len > 0 {
            let mut buf = vec![0u16; len as usize + 1];
            let copied = GetWindowTextW(hwnd, &mut buf);
            if copied > 0 {
                title = String::from_utf16_lossy(&buf[..copied as usize]);
            }
        }
        ctx.found.push(WindowCandidate { hwnd, title, pid });
    }
    BOOL(1)
}

/// 枚举全部可见顶层窗口（枚举序；含无标题窗口——hint 过滤归纯匹配函数）。
pub fn list_visible_windows() -> Vec<WindowCandidate> {
    let mut ctx = EnumVisibleCtx { found: Vec::new() };
    unsafe {
        let _ = EnumWindows(
            Some(enum_visible_proc),
            LPARAM(&mut ctx as *mut EnumVisibleCtx as isize),
        );
    }
    ctx.found
}

/// pid → exe 全路径映射（只为候选 pid 建，避免全系统逐进程开句柄）：
/// OpenProcess(QUERY_LIMITED_INFORMATION) + QueryFullProcessImageNameW(WIN32)。
/// 打不开/查失败的 pid 跳过（等价「该 pid 无候选窗口」，不猜）。
///
/// 缓冲口径（实测锁定，temp 诊断 2026-12-17）：NULL 缓冲探针**不会**把所需
/// 长度写进 lpdwsize（Err INSUFFICIENT_BUFFER 但 len 保持 0）——两段式探针
/// 不可用。直接给 1024 u16（2 KiB，覆盖扩展长路径）一次取；若失败且 API
/// 回填了更大 len 再补一次（防极端长路径），否则跳过该 pid。
pub fn exe_paths_for(pids: &[u32]) -> std::collections::HashMap<u32, String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    const PROBE_U16: usize = 1024;
    let mut map = std::collections::HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for pid in pids {
        if !seen.insert(*pid) {
            continue;
        }
        let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, *pid) })
        else {
            continue;
        };
        let mut len = PROBE_U16 as u32;
        let mut buf = vec![0u16; PROBE_U16];
        let mut ok = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok()
        };
        // 缓冲太小且 API 回填了所需长度 → 按真实长度补一次。
        if !ok && len as usize > PROBE_U16 {
            buf = vec![0u16; len as usize];
            ok = unsafe {
                QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_WIN32,
                    windows::core::PWSTR(buf.as_mut_ptr()),
                    &mut len,
                )
                .is_ok()
            };
        }
        if ok {
            map.insert(*pid, String::from_utf16_lossy(&buf[..len as usize]));
        }
        let _ = unsafe { CloseHandle(handle) };
    }
    map
}

/// Windows 路径等价：大小写不敏感 + 分隔符归一（/ ↔ \）+ 尾分隔符容忍；
/// 空路径不匹配。已知局限：不做 8.3 短名展开与符号链接解析——目录记录的是
/// 全路径，按字面匹配（跨机拷路径容忍由②a 口径保证，匹配不做二次解释）。
fn paths_equal(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let norm = |s: &str| {
        s.trim()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// 纯匹配（②c 窗口匹配的可单测核；无 Win32 依赖）：候选 = (标题, 所属进程 exe
/// 全路径) 序列，选目标窗口。规则：
/// 1. exe 路径必须与 target_exe 等价（paths_equal）；
/// 2. title_hint 是**次级偏好**：exe 命中里优先标题含 hint 的第一个；无人含 hint
///    回落第一个 exe 命中（hint 不排除——应用改版标题时不至于匹配不到）；
/// 3. 多窗取枚举序第一个。
///
/// 返回候选序列下标；None = 无匹配（「应用未运行或无可见窗口」）。
pub fn pick_window(
    candidates: &[(String, String)],
    target_exe: &str,
    title_hint: Option<&str>,
) -> Option<usize> {
    let mut fallback = None;
    for (i, (title, exe)) in candidates.iter().enumerate() {
        if !paths_equal(exe, target_exe) {
            continue;
        }
        if let Some(hint) = title_hint {
            if !hint.is_empty() && title.contains(hint) {
                return Some(i);
            }
        }
        if fallback.is_none() {
            fallback = Some(i);
        }
    }
    fallback
}

/// 按 exe 路径匹配可见窗口（②c 窗口匹配入口）：枚举可见窗口 → 解析所属进程
/// exe 路径 → 纯匹配（pick_window）。None = 该 exe 无可见窗口（应用未运行 /
/// 无窗口 / 进程句柄打不开）。title_hint 为目录条目的次级偏好（可 None）。
pub fn find_window_for_exe(exe_path: &str, title_hint: Option<&str>) -> Option<HWND> {
    if exe_path.trim().is_empty() {
        return None;
    }
    let windows = list_visible_windows();
    if windows.is_empty() {
        return None;
    }
    let mut pids: Vec<u32> = windows.iter().map(|w| w.pid).collect();
    pids.sort_unstable();
    pids.dedup();
    let exes = exe_paths_for(&pids);
    let mut pairs: Vec<(String, String)> = Vec::with_capacity(windows.len());
    let mut hwnds: Vec<HWND> = Vec::with_capacity(windows.len());
    for w in &windows {
        if let Some(exe) = exes.get(&w.pid) {
            pairs.push((w.title.clone(), exe.clone()));
            hwnds.push(w.hwnd);
        }
    }
    pick_window(&pairs, exe_path, title_hint).map(|i| hwnds[i])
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

    // ---------- ②c：exe_path → 窗口匹配（纯函数 + 本机进程解析） ----------

    /// 纯匹配：多窗取第一个 exe 命中；title_hint 次级优先（命中 hint 的先取，
    /// 无人命中 hint 回落第一个 exe 命中——hint 是偏好不是硬过滤）。
    #[test]
    fn pick_window_multi_hint_and_fallback() {
        let cands = vec![
            ("浏览器".to_string(), r"C:\App\browser.exe".to_string()),
            ("主窗口 - 游戏".to_string(), r"C:\Game\game.exe".to_string()),
            ("设置".to_string(), r"C:\Game\game.exe".to_string()),
        ];
        // 无 hint：第一个 exe 命中。
        assert_eq!(pick_window(&cands, r"C:\Game\game.exe", None), Some(1));
        // hint 命中更靠后的窗口：hint 优先（哪怕不是第一个 exe 命中）。
        assert_eq!(
            pick_window(&cands, r"C:\Game\game.exe", Some("设置")),
            Some(2)
        );
        // hint 无人命中：回落第一个 exe 命中（hint 不排除）。
        assert_eq!(
            pick_window(&cands, r"C:\Game\game.exe", Some("不存在的标题")),
            Some(1)
        );
        // 空 hint 等价无 hint。
        assert_eq!(pick_window(&cands, r"C:\Game\game.exe", Some("")), Some(1));
        // exe 无命中 / 空候选：None（「应用未运行或无可见窗口」分支）。
        assert_eq!(pick_window(&cands, r"C:\None\none.exe", None), None);
        assert_eq!(pick_window(&[], r"C:\a.exe", None), None);
    }

    /// 路径等价：大小写不敏感 + 分隔符归一（/ ↔ \）+ 尾分隔符容忍；空路径不匹配。
    #[test]
    fn paths_equal_normalizes_case_and_separators() {
        assert!(paths_equal(r"C:\Game\Game.exe", r"c:\game\game.EXE"));
        assert!(paths_equal(r"C:\Game\Game.exe", r"C:/Game/Game.exe"));
        assert!(paths_equal(r"C:\Game\", r"c:\game"));
        assert!(!paths_equal(r"C:\Game\a.exe", r"C:\Game\b.exe"));
        assert!(!paths_equal("", r"C:\a.exe"));
        assert!(!paths_equal(r"C:\a.exe", ""));
    }

    /// 本机进程解析（无窗口依赖，无头可跑）：测试自身进程 pid → exe 全路径。
    #[test]
    fn exe_paths_resolve_current_process() {
        let pid = std::process::id();
        let map = exe_paths_for(&[pid]);
        let got = map.get(&pid).expect("自身进程必须可解析");
        let expect = std::env::current_exe().expect("current_exe");
        assert!(
            paths_equal(got, &expect.to_string_lossy()),
            "解析路径必须与 current_exe 一致：{got} vs {expect:?}"
        );
    }

    /// 无可见窗口的 exe → None（「应用未运行」分支的组合端，无头可跑）。
    #[test]
    fn find_window_for_missing_exe_is_none() {
        assert!(find_window_for_exe(r"C:\__hermitix_test_missing__\nope.exe", None).is_none());
        // 空路径同样拒绝（目录条目 exe_path 为空属数据损坏，不猜）。
        assert!(find_window_for_exe("", None).is_none());
    }

    /// 真机全链路（②c）：起记事本 → exe_path 匹配窗口 → 切采集源 → 抓帧 → 回桌面。
    /// （CI/无头环境会失败，故 ignore；本机 `cargo test -- --ignored` 跑。）
    #[test]
    #[ignore = "需要真实桌面与可启动记事本的本机"]
    fn live_window_capture_via_exe_path() {
        let notepad = r"C:\Windows\System32\notepad.exe";
        let _ = std::process::Command::new(notepad).spawn();
        // 等窗口出现（最多 10s）。
        let mut hwnd = None;
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(200));
            if let Some(h) = find_window_for_exe(notepad, None) {
                hwnd = Some(h);
                break;
            }
        }
        let hwnd = hwnd.expect("未找到记事本窗口");
        set_capture_window(hwnd);
        assert!(capture_target_is_window(), "采集源必须已切到窗口");
        let (rgba, w, h) = capture_app_frame_scaled((640, 360)).expect("窗口抓取失败");
        assert_eq!((w, h), (640, 360));
        assert_eq!(rgba.len(), (640 * 360 * 4) as usize, "RGBA 字节数不符");
        set_capture_desktop();
        assert!(!capture_target_is_window(), "回桌面后采集源必须复位");
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/IM", "notepad.exe"])
            .status();
    }
}
