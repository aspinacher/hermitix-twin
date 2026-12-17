//! background.rs（P10 规范 §3.6 v3.1，用户要求 2026-12-17「需要支持自定义背景图片」）：
//! 首页背景图片——文件在位判定 / 复制入应用数据目录 / 清除 / 渲染物化。
//!
//! 分工（规范 §3.6）：
//! - **存储**：选中后**复制**入应用数据目录 `home-background.<原扩展名>`（原路径
//!   失效不影响；占用≈单图）；持久化 = **以文件存在为准**（无 config 字段；清除 =
//!   删文件）→ 本模块 install / clear / image_path。
//! - **渲染**：首页根容器（connect_panel.rs `.home-bg` 类）承载背景——本模块物化
//!   显示级 CSS provider：`background-image` 双层（第一层 = 半透明 scrim 可读性保护、
//!   第二层 = 图片），`background-size: cover`（等比缩放填满、居中裁切）；卡片/控件
//!   维持既有 palette 色（图片只影响裸背景区）。
//! - **主题联动**：scrim = 亮板白 ~45% / 暗板黑 ~45%（实测校准见 .localdata/
//!   twin-ui-shots/bgimage-*.png）；theme::apply_theme 换板后回调 apply → scrim
//!   随活动板更新，图片层不变（亮暗双板共用同一图片）。
//! - **零回归**：无图 = apply 产出空 CSS（.home-bg 无任何规则）= 现状 palette 背景。
//!
//! 文件选择对话框在 settings_general.rs（FileChooserNative run_async 异步——
//! gtk4-rs 0.11 v4_6+v4_8 未导出 FileDialog，与 apps_panel pick_file 同选型），
//! 回调进本模块 install。

use gtk4::{
    style_context_add_provider_for_display, style_context_remove_provider_for_display, CssProvider,
};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

/// 背景图片文件名干（固定；扩展名随原文件，规范 §3.6 `home-background.*`）。
pub const FILE_STEM: &str = "home-background";

/// 允许的原始扩展名过滤（原生对话框 FileFilter 与 install 口径共用）。
pub const IMAGE_PATTERNS: [&str; 5] = ["*.png", "*.jpg", "*.jpeg", "*.bmp", "*.webp"];

thread_local! {
    /// 背景层 CSS provider（与 theme.rs THEME_PROVIDER 同管理：先删旧再挂新。
    /// 主题切换只移除其自有 provider，本 provider 不受影响——仅 apply 显式重物化）。
    static BG_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
}

/// 当前生效背景图片（应用数据目录 `home-background.*`；多条按名排序取首条）。
pub fn image_path() -> Option<PathBuf> {
    image_path_in(&hermitix_core::paths::app_data_dir())
}

/// image_path 的纯函数版（目录显式传入；单测不碰进程级环境变量）。
pub fn image_path_in(dir: &Path) -> Option<PathBuf> {
    let prefix = format!("{FILE_STEM}.");
    let mut found: Vec<PathBuf> = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return None;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with(&prefix) && path.is_file() {
            found.push(path);
        }
    }
    found.sort();
    found.into_iter().next()
}

/// 选中 → 复制入应用数据目录 `home-background.<原扩展名>`（规范 §3.6 存储口径）。
pub fn install(src: &Path) -> std::io::Result<PathBuf> {
    install_in(src, &hermitix_core::paths::app_data_dir())
}

/// install 的纯函数版。先清旧 `home-background.*`（只允许一张背景图）再复制；
/// 源文件不动（复制非移动——原路径失效不影响）。缺源文件/无扩展名/复制失败 → Err
///（中文原因；UI 层 trf! 包裹落状态药丸与日志）。
pub fn install_in(src: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    if !src.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "源图片文件不存在（可能已被移动或删除）",
        ));
    }
    let Some(ext) = src
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty())
    else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "源图片文件没有扩展名，无法判定图片格式（请选择 png/jpg/bmp/webp 图片）",
        ));
    };
    std::fs::create_dir_all(dir)?;
    if let Some(old) = image_path_in(dir) {
        std::fs::remove_file(&old)?;
    }
    let target = dir.join(format!("{FILE_STEM}.{ext}"));
    std::fs::copy(src, &target)?;
    Ok(target)
}

/// 清除 = 删除背景图片文件（规范 §3.6：持久化以文件存在为准，无 config 可写）。
/// 返回是否删掉了文件（无图 = false，UI 层按「未设置」提示，不当错误）。
pub fn clear() -> bool {
    clear_in(&hermitix_core::paths::app_data_dir())
}

/// clear 的纯函数版（目录显式传入）。
pub fn clear_in(dir: &Path) -> bool {
    match image_path_in(dir) {
        Some(p) => std::fs::remove_file(&p).is_ok(),
        None => false,
    }
}

/// scrim 浓度（规范 §3.6：浅色主题白 ~45% / 深色主题黑 ~45%）。实测校准：
/// bgimage-light-home / bgimage-dark-home 截图上标题/说明/磁贴文字与卡片均可读。
fn scrim_of(dark: bool) -> &'static str {
    if dark {
        "rgba(0, 0, 0, 0.45)"
    } else {
        "rgba(255, 255, 255, 0.45)"
    }
}

/// 路径 → CSS url()：`file:///` + 不安全字符百分号编码（分隔符统一为正斜杠；
/// 空格/#/% 等编码）；CSS 单引号形态 url(...) 对 GTK CSS 解析最稳。
fn file_url(p: &Path) -> String {
    let flat = p.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    let mut out = String::from("file:///");
    for ch in flat.chars() {
        match ch {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '/' | ':' | '~' => out.push(ch),
            _ => {
                for byte in ch.to_string().as_bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
            }
        }
    }
    out
}

/// 物化背景 CSS（纯函数；单测入口）。无图 = 空串（零回归：.home-bg 无任何规则，
/// 现状 palette 背景直出）。有图 = 双层背景：第一层 scrim 纯色渐变（可读性保护、
/// 盖在图上），第二层图片；cover 等比填满居中裁切；viewport 强制透明（防系统主题
/// 给 viewport 铺底色把图片层盖掉）。
fn build_bg_css(dark: bool, img: Option<&Path>) -> String {
    let Some(img) = img else {
        return String::new();
    };
    let scrim = scrim_of(dark);
    format!(
        ".home-bg {{ background-color: transparent; background-image: linear-gradient({scrim}, {scrim}), url('{url}'); background-size: cover; background-position: center; background-repeat: no-repeat; }} .home-bg > viewport {{ background-color: transparent; }}",
        scrim = scrim,
        url = file_url(img),
    )
}

/// （重）物化首页背景层：theme::apply_theme 换板后回调 + 设置行选择/清除后调用。
/// 无图 = 空 CSS（移除旧 provider，.home-bg 回裸态）；display 缺失（无头测试）静默。
pub fn apply() {
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    let dark = crate::theme::current_palette().dark;
    let css_text = build_bg_css(dark, image_path().as_deref());
    BG_PROVIDER.with(|slot| {
        if let Some(old) = slot.borrow_mut().take() {
            style_context_remove_provider_for_display(&display, &old);
        }
        if css_text.is_empty() {
            return;
        }
        let css = CssProvider::new();
        css.load_from_data(&css_text);
        style_context_add_provider_for_display(
            &display,
            &css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        *slot.borrow_mut() = Some(css);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// 独立临时目录（pid + 序号隔离并行测试；不碰 HERMITIX_DATA_DIR 进程级
    /// 环境变量——与纯函数目录显式传入口径一致）。
    static SEQ: AtomicU32 = AtomicU32::new(0);
    fn temp_dir(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("ht-bg-{}-{}-{}", std::process::id(), n, tag));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_src(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, b"fake-image-bytes").unwrap();
        p
    }

    #[test]
    fn install_copies_with_original_extension_and_survives_source_removal() {
        let tmp = temp_dir("install");
        let src = write_src(&tmp, "my photo #1.png");
        let data = tmp.join("data");
        let target = install_in(&src, &data).unwrap();
        assert_eq!(target.file_name().unwrap(), "home-background.png");
        assert!(target.exists());
        // 复制语义：删原路径不影响背景（规范 §3.6「原路径失效不影响」）。
        std::fs::remove_file(&src).unwrap();
        assert!(target.exists());
        assert_eq!(image_path_in(&data), Some(target));
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn install_replaces_previous_extension() {
        let tmp = temp_dir("replace");
        let data = tmp.join("data");
        let a = write_src(&tmp, "a.png");
        let first = install_in(&a, &data).unwrap();
        assert!(first.exists());
        let b = write_src(&tmp, "b.jpg");
        let second = install_in(&b, &data).unwrap();
        assert_eq!(second.file_name().unwrap(), "home-background.jpg");
        // 只允许一张背景图：旧扩展名文件必须已不在。
        assert!(!first.exists());
        assert_eq!(image_path_in(&data).unwrap(), second);
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn install_rejects_missing_source_and_extensionless() {
        let tmp = temp_dir("reject");
        let err = install_in(&tmp.join("nope.png"), &tmp).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
        let noext = tmp.join("plainfile");
        std::fs::write(&noext, b"x").unwrap();
        let err2 = install_in(&noext, &tmp).unwrap_err();
        assert_eq!(err2.kind(), std::io::ErrorKind::InvalidInput);
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn clear_removes_file_and_reports_absence() {
        let tmp = temp_dir("clear");
        assert!(!clear_in(&tmp)); // 无图 = false（UI 层按「未设置」提示）
        let src = write_src(&tmp, "x.bmp");
        install_in(&src, &tmp).unwrap();
        assert!(image_path_in(&tmp).is_some());
        assert!(clear_in(&tmp));
        assert!(image_path_in(&tmp).is_none());
        assert!(!clear_in(&tmp)); // 幂等
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn image_path_picks_first_sorted_and_ignores_other_files() {
        let tmp = temp_dir("multi");
        // 同干双扩展名（都符合 home-background.* 约定）+ 非背景文件：
        // 排序取首条（jpg < png），非背景文件不参与。
        std::fs::write(tmp.join("home-background.png"), b"1").unwrap();
        std::fs::write(tmp.join("home-background.jpg"), b"2").unwrap();
        std::fs::write(tmp.join("config.json"), b"{}").unwrap();
        assert_eq!(
            image_path_in(&tmp).unwrap().file_name().unwrap(),
            "home-background.jpg"
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn file_url_encodes_spaces_and_hashes() {
        let url = file_url(Path::new("C:/a b/c#d/e.png"));
        assert!(url.starts_with("file:///C:/"));
        assert!(url.contains("a%20b"));
        assert!(url.contains("c%23d"));
    }

    #[test]
    fn build_bg_css_empty_without_image_and_scrim_by_palette() {
        // 默认无图 = 空 CSS = 零回归（.home-bg 无任何规则）。
        assert!(build_bg_css(false, None).is_empty());
        assert!(build_bg_css(true, None).is_empty());
        let img = Path::new("C:/x/home-background.png");
        let light = build_bg_css(false, Some(img));
        assert!(
            light.contains("rgba(255, 255, 255, 0.45)"),
            "亮板 scrim = 白 45%"
        );
        assert!(light.contains("background-size: cover"));
        assert!(light.contains("file:///C:/x/home-background.png"));
        let dark = build_bg_css(true, Some(img));
        assert!(dark.contains("rgba(0, 0, 0, 0.45)"), "暗板 scrim = 黑 45%");
        // 双层背景：scrim 层在前（盖图片），图片层在后。
        let scrim_at = light.find("linear-gradient").unwrap();
        let url_at = light.find("url(").unwrap();
        assert!(scrim_at < url_at);
    }
}
