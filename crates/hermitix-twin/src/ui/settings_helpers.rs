//! settings_helpers（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 公开路径经母文件 `pub(crate) use` re-export 不变（调用方无需改路径）。

use super::*;
pub(crate) fn setting_row(form: &Box, label: &str, widget: &impl IsA<gtk4::Widget>) -> Box {
    let row = Box::new(Orientation::Horizontal, 10);
    let caption = Label::new(Some(label));
    caption.set_width_request(170);
    caption.set_xalign(0.0);
    widget.set_hexpand(true);
    row.append(&caption);
    row.append(widget);
    form.append(&row);
    row
}

/// 用系统默认浏览器打开 URL（gio AppInfo；失败仅记日志，不弹错误框打扰）。
/// 用系统默认程序打开 URL（发布页/关于页链接）。
/// Windows 用 `ShellExecuteW("open")`——GIO 的 `launch_default_for_uri` 依赖
/// gio-win32 注册表后端解析 https 默认浏览器，GTK4 便携包环境下常见解析
/// 失败导致点击无反应（用户报障「发布页打不开」）；ShellExecuteW 走
/// Shell 关联机制，与「开始菜单运行框打开 URL」同链路，任何有默认浏览器的
/// 系统上都可用。非 Windows（开发环境）回落 GIO。
pub(crate) fn open_url(url: &str) {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        let operation = wide("open");
        let target = wide(url);
        let result = unsafe {
            ShellExecuteW(
                None,
                PCWSTR(operation.as_ptr()),
                PCWSTR(target.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        // ShellExecuteW 返回值 > 32 = 成功；否则是错误码（手册约定）。
        let code = result.0 as isize;
        if code <= 32 {
            logsink::push_ui(
                LogLevel::Warn,
                &trf!(
                    "err.open_link",
                    &[("url", url), ("code", &code.to_string())]
                ),
            );
        }
    }
    #[cfg(not(windows))]
    if let Err(e) =
        gtk4::gio::AppInfo::launch_default_for_uri(url, None::<&gtk4::gio::AppLaunchContext>)
    {
        logsink::push_ui(
            LogLevel::Warn,
            &trf!("log.open_link_fail", &[("url", url), ("e", &e.to_string())]),
        );
    }
}

/// 「上次检查」文案：epoch 秒 → 本地无关的相对时长（尚未引入时区/日历依赖）。
pub(crate) fn describe_last_check(ts: u64) -> String {
    if ts == 0 {
        return tr!("time.never_checked");
    }
    let elapsed = updater::unix_now().saturating_sub(ts);
    if elapsed < 90 {
        tr!("time.just_now")
    } else if elapsed < 3600 {
        trf!("time.minutes_ago", &[("n", &(elapsed / 60).to_string())])
    } else if elapsed < 86_400 {
        trf!("time.hours_ago", &[("n", &(elapsed / 3600).to_string())])
    } else {
        trf!("time.days_ago", &[("n", &(elapsed / 86_400).to_string())])
    }
}

pub(crate) fn parse_bounded_number(
    text: &str,
    label: &str,
    min: u32,
    max: u32,
) -> Result<u32, String> {
    let value = text
        .trim()
        .parse::<u32>()
        .map_err(|_| trf!("err.not_int", &[("label", label)]))?;
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(trf!(
            "err.range",
            &[
                ("label", label),
                ("min", &min.to_string()),
                ("max", &max.to_string())
            ]
        ))
    }
}

pub(crate) fn adapter_choices() -> Vec<AdapterChoice> {
    #[cfg(windows)]
    {
        hermitix_capture::dxgi::enumerate_adapters()
            .into_iter()
            .map(|a| AdapterChoice {
                index: a.index,
                name: a.name,
                vram_bytes: a.dedicated_video_memory,
                has_desktop_output: a.has_desktop_output,
                primary: a.owns_primary_output,
                virtual_suspect: a.is_virtual_suspect,
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// 捕获显示器候选项（全平台）：枚举序索引 + 分辨率标签。
/// 与 `hermitix_capture::enumerate_monitors` 一一对应，供设置页下拉与配置持久化。
pub(crate) fn monitor_choices() -> Vec<(u32, String)> {
    hermitix_capture::enumerate_monitors()
        .unwrap_or_default()
        .into_iter()
        .map(|m| (m.index, format!("#{} {}×{}", m.index, m.width, m.height)))
        .collect()
}

/// 设置页「输出分辨率」下拉档位 → 宽高（custom 读输入框；native = 0×0）。
pub(crate) fn resolution_for_combo(
    active_id: Option<&str>,
    width_entry: &str,
    height_entry: &str,
) -> (u32, u32) {
    match active_id {
        Some("720p") => (1280, 720),
        Some("1080p") => (1920, 1080),
        Some("1440p") => (2560, 1440),
        Some("scaled") => (1280, 0),
        // native / 未选中：0×0 = 原生（不降采样，不提示）。
        Some("native") | None => (0, 0),
        // custom / 未知档：按输入框解析，非法降级为 native（0×0，不误报）。
        _ => (
            width_entry.trim().parse().unwrap_or(0),
            height_entry.trim().parse().unwrap_or(0),
        ),
    }
}

pub(crate) fn resolution_advisory(
    stream_w: u32,
    stream_h: u32,
    monitor_sizes: &[(u32, u32)],
) -> Option<String> {
    let native = monitor_sizes
        .iter()
        .copied()
        .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h))?;
    let (w, h) = if stream_w == 0 {
        (0, 0) // 原生档：不比较
    } else if stream_h == 0 {
        // 等比缩放档（宽固定、高按原生宽高比换算）后再比较。
        let h = (u64::from(native.1) * u64::from(stream_w)) / u64::from(native.0).max(1);
        (stream_w, h as u32)
    } else {
        (stream_w, stream_h)
    };
    if w == 0 || h == 0 {
        return None;
    }
    let native_area = u64::from(native.0) * u64::from(native.1);
    if u64::from(w) * u64::from(h) < native_area {
        Some(trf!(
            "hint.res_downscale",
            &[
                ("w", &w.to_string()),
                ("h", &h.to_string()),
                ("nw", &native.0.to_string()),
                ("nh", &native.1.to_string())
            ]
        ))
    } else {
        None
    }
}
