//! theme.rs — P10 三期：Moonlight 风格亮暗**双板**色板（规范 v3 §1.1/§1.2）。
//!
//! 设计规范唯一事实源 = `docs/design/UI-moonlight-style.md`：
//! - §1 暗板（v2 值原样保留）+ §1.1 亮板（v3 新增、**默认=浅色**：柔和暖白
//!   低眩光，用户裁决 2026-12-17「全黑看着难受」）；十角色+派生档按板物化。
//! - §1.2 ThemeChoice = {Light, Dark, Auto}：apply_theme 按所选物化（旧色族值
//!   saas/mobile/commerce/brand 经 serde 别名迁移到 Auto，旧配置可加载）；
//!   Auto = 跟随系统（Windows 读 Personalize/AppsUseLightTheme，读取失败回落
//!   Light；v1 仅 apply 时解析，无系统亮暗变更实时监听）。
//! - 对比度红线（规范 §1/§1.1）：正文 ≥ 4.5:1；accent 只用于可交互元素/选中态。
//!   按钮前景同规则「亮 accent 上深字」：暗板 #141414 on #8B7CF6 ≈ 5.5:1、
//!   亮板 #1F1E1C on #8B7CF6 ≈ 5.0:1——白字在 accent 上仅 ≈3.0-3.3:1，不达标，
//!   两板均弃用「accent 底白字」，记录为取舍。
//! - v2 修正（2026-12-17，规范 §1）：accent 蓝→紫 #4C8DFF→#8B7CF6、accent-dim
//!   #2F5FCC→#6E5FD0；派生档（选中底/按下/hover/日志 info）按同 hue 调整。
//! - 视频画布（canvas）规范未给值：取纯黑 #000000（视频优先，信箱边缘不抢戏；
//!   两板共用——视频页不随主题变白）。
//! - 描边/边框色：暗板规范未给值按 bg/surface 阶梯派生（#2E2E2E/#3D3D3D）；
//!   亮板规范 §1.1 已给（#E3E1DB/#D5D2CA）。
//!
//! 机制：GTK4 CSS 无自定义属性，色板在运行时物化为具体 CSS 规则；
//! apply_theme = remove 旧 theme provider + add 新（display 级，与 load_css
//! 静态版式规则同优先级、后加载者胜）+ 更新活动板标记（current_palette 跟随）。
//! 注：apps_panel/grid_panel 的页面级取色类（.app-grid-brick/.app-tile-fb 等）
//! 已迁入 build_css 按板物化（治理 wave G3，割裂源⑥）：换主题后全页面零残留；
//! 一次性显示级 CSS（ensure_*_css + INSTALLED 门）已删除。

use gtk4::{
    style_context_add_provider_for_display, style_context_remove_provider_for_display,
    ApplicationWindow, CssProvider,
};
use hermitix_core::ThemeChoice;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

/// 一套主题的完整色板。字段名沿用旧结构（消费方零改动），值域为 §1/§1.1
/// 十角色 + 派生档。`dark` 标识板别（三期双板物化的消费点：apply_theme 写
/// 活动板标记、build_css 按板分支前景色）。字段注释以暗板值为例；亮板值
/// 见 P_MOONLIGHT_LIGHT 常量表。
pub struct Palette {
    /// true = 暗板（P_MOONLIGHT）；false = 亮板（P_MOONLIGHT_LIGHT）。
    pub dark: bool,
    /// bg #141414：窗口/根背景。
    pub bg: &'static str,
    /// bg 弱一档：标题栏/图标轨底。
    pub bg_subtle: &'static str,
    /// surface #1F1F1F：卡片/面板。
    pub surface_2: &'static str,
    /// elevated #2A2A2A：hover/选中、overlay 底。
    pub surface_3: &'static str,
    /// 常规描边（派生）。
    pub border: &'static str,
    /// 强描边（派生）。
    pub border_strong: &'static str,
    /// 选中底（accent 深混：选中态不用大面积 accent，规范 §1；v2 紫色相）。
    pub brand_50: &'static str,
    /// accent-dim #6E5FD0：按下态。
    pub brand_200: &'static str,
    /// accent #8B7CF6：焦点环/滚动条档。
    pub brand_300: &'static str,
    /// accent #8B7CF6：基准档。
    pub brand_500: &'static str,
    /// 主按钮底 = accent。
    pub btn_bg: &'static str,
    /// 主按钮前景 = bg 深色字（accent 底白字不足 4.5，弃用）。
    pub btn_fg: &'static str,
    /// text #F2F2F2：主文字。
    pub text_1: &'static str,
    /// text2 #9E9E9E：次文字/辅助。
    pub text_2: &'static str,
    /// 弱文字（禁用态/日志 debug）。
    pub text_dim: &'static str,
    /// success #57AB5A：已连接/运行点。
    pub success_fg: &'static str,
    /// warn #D9A03C：警告。
    pub warning_fg: &'static str,
    /// danger #E5534B：断开/错误。
    pub danger_fg: &'static str,
    /// 语义信息（日志 info 档；accent 提亮）。
    pub info_fg: &'static str,
    /// 视频画布底：纯黑（决策记录见文件头）。
    pub canvas: &'static str,
    /// 主按钮 hover 底（accent 提亮）。
    pub btn_hover: &'static str,
    /// 危险按钮 hover 底（danger 提亮）。
    pub danger_hover: &'static str,
}

thread_local! {
    static THEME_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
}

/// Moonlight 暗板（§1 十角色 + 派生档，v2 值原样保留）；对比度校验见本文件测试。
pub const P_MOONLIGHT: Palette = Palette {
    dark: true,
    bg: "#141414",
    bg_subtle: "#181818",
    surface_2: "#1F1F1F",
    surface_3: "#2A2A2A",
    border: "#2E2E2E",
    border_strong: "#3D3D3D",
    brand_50: "#221F38",
    brand_200: "#6E5FD0",
    brand_300: "#8B7CF6",
    brand_500: "#8B7CF6",
    btn_bg: "#8B7CF6",
    btn_fg: "#141414",
    text_1: "#F2F2F2",
    text_2: "#9E9E9E",
    text_dim: "#8A8A8A",
    success_fg: "#57AB5A",
    warning_fg: "#D9A03C",
    danger_fg: "#E5534B",
    info_fg: "#AAA0F8",
    canvas: "#000000",
    btn_hover: "#A396F7",
    danger_hover: "#EF6A62",
};

/// Moonlight 亮板（§1.1 规范给值 + 派生档同暗板规则，默认板）：柔和暖白低眩光
/// （用户裁决 2026-12-17）。派生档口径（WCAG 实测见本文件测试）：
/// - brand_300 = 文字级 accent #6354C9（焦点环/滚动条/选中图标；亮底 ≥3:1 实为 5.3:1）；
///   brand_500 = accent #8B7CF6 基准档（大元素：主按钮底/开关/选中描边）。
/// - btn_fg = text #1F1E1C on accent ≈ 5.0:1（暗板「亮 accent 上深字」同规则；
///   白字 on accent 仅 ≈3.3:1，弃用）；btn_hover = accent 提亮一档 #A396F7（6.5:1）。
/// - info_fg = 文字级 accent #6354C9（日志 info 档，bg 上 5.3:1）。
/// - success/warn 为 §1.1 规范值（同 hue 加深一档）；canvas 纯黑两板共用。
///   danger = 校准值 #CC3E37（对比度统一校准波 2026-12-17：§1.1 原值 #D9433B
///   白底仅 4.36:1 低于 4.5 红线；新值白底 4.87:1、bg 4.51:1，ΔH=0.2° 保色相）。
pub const P_MOONLIGHT_LIGHT: Palette = Palette {
    dark: false,
    bg: "#F7F6F3",
    bg_subtle: "#EFEEEA",
    surface_2: "#FFFFFF",
    surface_3: "#ECEBE7",
    border: "#E3E1DB",
    border_strong: "#D5D2CA",
    brand_50: "#EEEBFC",
    brand_200: "#6E5FD0",
    brand_300: "#6354C9",
    brand_500: "#8B7CF6",
    btn_bg: "#8B7CF6",
    btn_fg: "#1F1E1C",
    text_1: "#1F1E1C",
    text_2: "#6B6862",
    text_dim: "#8B8880",
    success_fg: "#4A9B52",
    warning_fg: "#B8862E",
    danger_fg: "#CC3E37",
    info_fg: "#6354C9",
    canvas: "#000000",
    btn_hover: "#A396F7",
    danger_hover: "#C13B33",
};

/// 活动板标记（false = 亮板 = 默认，与 Config::default 同向）。apply_theme 写、
/// current_palette 读；跨线程原子（GTK 主线程写、测试线程读，apps_panel 同款纪律）。
static ACTIVE_DARK: AtomicBool = AtomicBool::new(false);

/// 当前生效色板（日志 TextTag 前景等代码侧取色用）。默认=亮板（用户裁决默认
/// 浅色；apply_theme 之前与 Config::default 一致）。
pub fn current_palette() -> &'static Palette {
    if ACTIVE_DARK.load(Ordering::Relaxed) {
        &P_MOONLIGHT
    } else {
        &P_MOONLIGHT_LIGHT
    }
}

/// 按 ThemeChoice 解析目标色板（纯函数；apply_theme 与测试共用的物化入口）。
/// Auto = 跟随系统：system_prefers_dark 为真取暗板，否则亮板。
pub(crate) fn palette_for(choice: ThemeChoice) -> &'static Palette {
    match choice {
        ThemeChoice::Dark => &P_MOONLIGHT,
        ThemeChoice::Light => &P_MOONLIGHT_LIGHT,
        ThemeChoice::Auto => {
            if system_prefers_dark() {
                &P_MOONLIGHT
            } else {
                &P_MOONLIGHT_LIGHT
            }
        }
    }
}

/// 置活动板标记（apply_theme 唯一写点；物化语义测试用）。
pub(crate) fn set_active_palette(p: &Palette) {
    ACTIVE_DARK.store(p.dark, Ordering::Relaxed);
}

/// 系统暗色偏好（Auto 解析）：Windows 读
/// HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize 的
/// AppsUseLightTheme（DWORD：1=浅色/0=暗色，缺失按浅色）。读取失败/非 Windows
/// → false（回落亮板）。v1 口径：仅 apply 时解析，不监听 WM_SETTINGCHANGE。
#[cfg(windows)]
pub(crate) fn system_prefers_dark() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
    };
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let path = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let value = wide("AppsUseLightTheme");
    let mut key = Default::default();
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(path.as_ptr()),
            0,
            KEY_READ,
            &mut key,
        )
        .is_err()
        {
            return false;
        }
        let mut buf = [0u8; 4];
        let mut len = buf.len() as u32;
        let mut ty = REG_DWORD;
        let r = RegQueryValueExW(
            key,
            PCWSTR(value.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        );
        let _ = RegCloseKey(key);
        // 值缺失/类型不符/读取失败 → 按浅色（系统默认口径）；AppsUseLightTheme=0 即暗色。
        if r.is_err() || len != 4 {
            false
        } else {
            u32::from_le_bytes(buf) == 0
        }
    }
}

/// 非 Windows 回落：读不到平台暗色偏好 → 亮板（默认板）。
#[cfg(not(windows))]
pub(crate) fn system_prefers_dark() -> bool {
    false
}

/// 焦点环/装饰强调色（brand_300 档）：暗板 = accent 提亮档（≥3.0，WCAG 1.4.11）；
/// 亮板 = 文字级 accent #6354C9（亮底 5.3:1，同 ≥3:1 口径）。
fn accent(p: &Palette) -> &'static str {
    p.brand_300
}

/// destructive 按钮前景：暗板 = 暗字（#141414 on #E5534B ≈ 5.0）；亮板 = 白字
/// （#FFFFFF on #CC3E37 ≈ 4.87 达标——§1.1 原值 #D9433B ≈4.36 校准而来，见文件头；
/// 旧「白字 on danger ≈4.4 上限」取舍由校准解除）。
pub(crate) fn destructive_fg(p: &Palette) -> &'static str {
    if p.dark {
        p.btn_fg
    } else {
        "#FFFFFF"
    }
}

/// "#rrggbb" → (r, g, b)（解析失败退 0，不该发生——常量表由测试钉死格式）。
fn rgb_of(hex: &str) -> (u8, u8, u8) {
    let h = hex.trim_start_matches('#');
    let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(0);
    let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(0);
    let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(0);
    (r, g, b)
}

/// 流化 overlay 底纹（§3.2）：bg 88% 不透明上/下渐变。
fn grad_of(hex: &str) -> String {
    let (r, g, b) = rgb_of(hex);
    format!("rgba({r}, {g}, {b}, 0.88)")
}

/// 物化色板为 CSS 规则集（与 ui/watch_panel `load_css` 的静态版式规则互补：
/// 静态规则只含字体/间距/圆角/过渡，不含任何色值）。
///
/// 覆盖家族（与旧版一致，防控件裸奔系统默认色）：window/headerbar/entry/
/// textview/selection、section-card/guide-card、驱动胶囊、**图标轨 nav-rail**、
/// **磁贴 host-tile / 配对卡 pair-card / 状态药丸 status-pill / 流化 overlay**、
/// 按钮全态（flat/suggested/destructive/quiet-ghost）、seg 页签、session-chip、
/// status-bar、video-canvas、combobox/popover/switch/check/scale/scrollbar/
/// separator/paned/list>row/frame、窗口控制按钮、**应用网格砖 app-grid-brick/
/// app-grid-letter/app-grid-icon 与占位砖 app-tile-fb（治理 wave G3 自
/// apps_panel/grid_panel 一次性 CSS 迁入）**。
///
/// 边框减密（治理 wave G3，割裂源④）：磁贴/行/卡片/entry/frame 去常驻边框——
/// 磁贴/行默认无框声明，卡片改 surface 对比+间距分层，entry/frame 以 transparent
/// 占位防系统色漏出；状态反馈仅 hover/focus/selected 显边框或 surface 变化
///（R2 状态可辨性）。
///
/// Default 按钮填充用 `background-image` 渐变（normal/hover/active 全态），
/// 只覆盖 color 会被渐变图层盖回系统色——所有按钮/开关/滑杆/滚动条覆盖必须
/// 显式 `background-image: none` 方能让色板底色显形。
fn build_css(p: &Palette) -> String {
    let destructive_fg = destructive_fg(p);
    // 按下态（suggested-action:active，accent-dim 底）前景：暗板=浅字、亮板=白字
    // （白字 on #6E5FD0 ≈ 5.0 达标；亮板 text_1 on #6E5FD0 仅 ≈3.3，弃用）。
    let active_fg = if p.dark { p.text_1 } else { "#FFFFFF" };
    let top_grad = grad_of(p.bg);
    let bot_grad = grad_of(p.bg);
    format!(
        "         window {{ background-color: {bg}; color: {text_1}; }} \
         headerbar {{ background-color: {bg_subtle}; color: {text_1}; \
           background-image: none; box-shadow: none; border-bottom-color: {border}; }} \
         entry {{ background-color: {surface_2}; color: {text_1}; border-color: transparent; }} \
         entry:focus-within {{ border-color: {accent}; }} \
         textview {{ background-color: {surface_2}; color: {text_2}; border-color: {border}; }} \
         entry selection, entry > text > selection, textview selection {{ \
           background-color: {brand_50}; color: {text_1}; }} \
         entry text placeholder, entry > text > placeholder {{ opacity: 0.55; }} \
         .section-card {{ background-color: {surface_2}; }} \
         .guide-card {{ background-color: {surface_3}; }} \
         .bar-driver-chip {{ background-color: {surface_2}; border: 1px solid {success_fg}; border-radius: 10px; padding: 2px 8px; }} \
         .bar-driver-dot {{ color: {success_fg}; font-size: 7px; }} \
         .bar-driver-label {{ color: {success_fg}; font-size: 11px; font-weight: 600; }} \
         list.nav-rail {{ min-width: 56px; background-color: {bg_subtle}; border-right-color: {border}; }} \
         list.nav-rail > row {{ border-radius: 8px; margin: 4px 8px; min-height: 40px; }} \
         list.nav-rail > row:hover {{ background-color: {surface_3}; }} \
         list.nav-rail > row:selected {{ background-color: {surface_3}; color: {text_1}; }} \
         list.nav-rail > row image {{ color: {text_2}; }} \
         list.nav-rail > row:selected image {{ color: {accent}; }} \
         .host-tile {{ background-color: {surface_2}; }} \
         .host-tile:hover {{ background-color: {surface_3}; border: 1px solid {border_strong}; }} \
         flowboxchild:selected .host-tile {{ background-color: {surface_3}; border: 1px solid {accent}; }} \
         .tile-name {{ color: {text_1}; }} \
         .tile-addr {{ color: {text_2}; }} \
         .dot-online {{ color: {success_fg}; }} \
         .dot-connected {{ color: {accent}; }} \
         .dot-offline {{ color: {text_dim}; }} \
         .pair-dim {{ background-color: rgba(0, 0, 0, 0.55); }} \
         .pair-card {{ background-color: {surface_2}; }} \
         .pair-title {{ color: {text_1}; }} \
         .pair-host {{ color: {text_2}; }} \
         .pair-error {{ color: {danger_fg}; }} \
         .status-pill {{ background-color: {surface_3}; border: 1px solid {border_strong}; color: {text_1}; }} \
         .status-pill-error {{ border-color: {danger_fg}; color: {danger_fg}; }} \
         .stream-top {{ background-image: linear-gradient(to bottom, {top_grad}, rgba(0, 0, 0, 0)); }} \
         .stream-bottom {{ background-image: linear-gradient(to top, {bot_grad}, rgba(0, 0, 0, 0)); }} \
         .stream-label {{ color: {text_2}; }} \
         .watch-bar {{ background-color: {surface_2}; border-color: {border}; }} \
         .immersive-exit {{ background-color: {surface_3}; border-color: {border_strong}; }} \
         .immersive-exit:hover {{ background-color: {surface_3}; border-color: {border_strong}; }} \
         .combo-bar {{ background-color: {surface_3}; border-color: {border_strong}; \
           border-radius: 999px; padding: 6px; }} \
         .combo-buttons > button.combo-btn {{ padding: 4px 10px; min-height: 32px; \
           border-color: {border}; }} \
         .combo-buttons > button.combo-btn:hover {{ background-color: {surface_3}; \
           border-color: {accent}; }} \
         .combo-status {{ padding: 2px 6px; }} \
         .combo-toast {{ padding: 6px 10px; border-radius: 999px; }} \
         .suggested-action {{ background-color: {btn_bg}; color: {btn_fg}; \
           background-image: none; border-color: transparent; box-shadow: none; }} \
         .suggested-action:hover {{ background-color: {btn_hover}; background-image: none; }} \
         .suggested-action:active {{ background-color: {brand_200}; color: {active_fg}; background-image: none; }} \
         .suggested-action:disabled {{ background-color: {surface_2}; color: {text_dim}; \
           background-image: none; }} \
         .destructive-action {{ background-color: {danger_fg}; color: {destructive_fg}; \
           background-image: none; border-color: transparent; box-shadow: none; }} \
         .destructive-action:hover {{ background-color: {danger_hover}; background-image: none; }} \
         .btn-danger-quiet {{ background-color: transparent; color: {danger_fg}; border: 1px solid {danger_fg}; background-image: none; box-shadow: none; }} \
         .btn-danger-quiet:hover {{ background-color: {surface_3}; border-color: {danger_hover}; color: {danger_hover}; }} \
         .destructive-action:active {{ background-color: {danger_hover}; background-image: none; }} \
         .destructive-action:disabled {{ background-color: {surface_2}; color: {text_dim}; \
           background-image: none; }} \
         .online-text {{ color: {success_fg}; }} \
         .warn-text {{ color: {warning_fg}; }} \
         .error-text {{ color: {danger_fg}; font-weight: 600; font-size: 13px; }} \
         .seg-bar {{ margin-bottom: 8px; }} \
         .seg-btn {{ min-height: 32px; padding: 4px 12px; border-radius: 8px; \
           background-color: transparent; border-color: transparent; color: {text_2}; }} \
         .seg-btn:hover {{ background-color: {surface_3}; color: {text_1}; }} \
         .seg-btn-on {{ background-color: {brand_50}; color: {text_1}; \
           font-weight: 600; border-color: {brand_500}; }} \
         .view-seg {{ margin-bottom: 0; }} \
         .host-row {{ background-color: {surface_2}; border-color: transparent; \
           background-image: none; }} \
         .host-row:hover {{ background-color: {surface_3}; \
           border-color: {border_strong}; }} \
         .row-name {{ color: {text_1}; }} \
         .row-addr {{ color: {text_2}; }} \
         .row-entry {{ color: {accent}; }} \
         .app-grid-brick {{ background-color: {brand_200}; }} \
         .app-grid-letter {{ color: {text_1}; }} \
         .app-grid-icon {{ color: {text_1}; }} \
         .app-tile-fb {{ background-color: {brand_200}; color: {text_1}; }} \
         .session-chip {{ min-height: 32px; padding: 8px 12px; border-radius: 8px; \
           background-color: {brand_50}; color: {text_1}; font-weight: 600; \
           border-color: {brand_200}; background-image: none; }} \
         .session-chip:hover {{ background-color: {surface_3}; border-color: {accent}; \
           background-image: none; }} \
         .status-bar {{ border-top: 1px solid {border}; padding-top: 8px; }} \
         .video-canvas {{ background-color: {canvas}; }} \
         .muted, .steps-hint, .guide-steps, .page-subtitle {{ color: {text_2}; }} \
         button {{ min-height: 32px; min-width: 24px; }} \
         button {{ background-color: {surface_3}; color: {text_1}; border-color: {border}; \
           background-image: none; }} \
         button:hover {{ background-color: {surface_3}; border-color: {border_strong}; \
           background-image: none; }} \
         button:active {{ background-color: {border}; background-image: none; }} \
         button:checked {{ background-color: {brand_50}; background-image: none; }} \
         button:disabled, button:disabled > label {{ background-color: {surface_2}; \
           color: {text_dim}; background-image: none; }} \
         button.flat {{ background-color: transparent; border-color: transparent; \
           background-image: none; }} \
         button.flat:hover {{ background-color: {surface_3}; background-image: none; }} \
         :disabled {{ color: {text_dim}; }} \
         :focus-visible {{ outline-color: {accent}; }} \
         combobox {{ color: {text_1}; }} \
         combobox arrow {{ color: {text_2}; }} \
         popover.background, popover.background > contents {{ \
           background-color: {surface_2}; color: {text_1}; border-color: {border}; }} \
         popover.background modelbutton:hover, \
         popover.background listview > row.activatable:hover {{ \
           background-color: {brand_50}; }} \
         popover.background listview > row.activatable:selected {{ \
           background-color: {brand_50}; color: {text_1}; }} \
         switch {{ background-color: {surface_3}; color: {text_2}; \
           border-color: {border}; background-image: none; }} \
         switch:checked {{ background-color: {btn_bg}; color: {btn_fg}; \
           border-color: {btn_bg}; }} \
         switch:disabled {{ background-color: {surface_2}; color: {text_dim}; }} \
         switch > slider {{ background-color: {text_1}; border-color: {border_strong}; \
           background-image: none; }} \
         switch:checked > slider {{ background-color: {btn_fg}; border-color: {btn_bg}; }} \
         switch:disabled > slider {{ background-color: {surface_2}; background-image: none; }} \
         check, radio {{ background-color: {surface_2}; color: {btn_fg}; \
           border-color: {border_strong}; background-image: none; }} \
         check:checked, radio:checked {{ background-color: {btn_bg}; color: {btn_fg}; \
           border-color: {btn_bg}; }} \
         check:disabled, radio:disabled {{ background-color: {surface_2}; \
           color: {text_dim}; border-color: {border}; }} \
         scale > trough {{ background-color: {surface_3}; border-color: {border}; \
           background-image: none; }} \
         scale > trough > fill, scale > trough > highlight {{ background-color: {btn_bg}; \
           border-color: {btn_bg}; background-image: none; }} \
         scale > trough > slider {{ background-color: {surface_2}; \
           border-color: {border_strong}; background-image: none; }} \
         scale:disabled > trough {{ background-color: {surface_2}; }} \
         scrollbar {{ background-color: transparent; }} \
         scrollbar slider, scrollbar > range > trough > slider {{ \
           background-color: {brand_300}; border-radius: 999px; background-image: none; }} \
         scrollbar slider:hover, scrollbar slider:hover:active {{ \
           background-color: {brand_200}; }} \
         separator {{ background-color: {border}; }} \
         paned > separator {{ background-color: {border}; background-image: none; }} \
         list > row {{ background-color: transparent; background-image: none; }} \
         list > row:hover {{ background-color: {surface_3}; background-image: none; }} \
         list > row:selected {{ background-color: {brand_50}; color: {text_1}; \
           background-image: none; }} \
         frame > border {{ border-color: transparent; }} \
         combobox button {{ background-color: {surface_2}; color: {text_1}; \
           border-color: {border}; background-image: none; box-shadow: none; }} \
         combobox button:hover {{ background-color: {surface_3}; \
           border-color: {brand_200}; background-image: none; }} \
         button.minimize, button.maximize, button.close {{ \
           background-color: transparent; color: {text_2}; border-color: transparent; \
           background-image: none; }} \
         button.minimize:hover, button.maximize:hover {{ background-color: {surface_3}; \
           color: {text_1}; background-image: none; }} \
         button.close:hover {{ background-color: {danger_fg}; \
           color: {destructive_fg}; background-image: none; }}",
         bg = p.bg,
         text_1 = p.text_1,
         text_dim = p.text_dim,
         bg_subtle = p.bg_subtle,
         surface_2 = p.surface_2,
         surface_3 = p.surface_3,
         text_2 = p.text_2,
         border = p.border,
         border_strong = p.border_strong,
         brand_50 = p.brand_50,
         brand_200 = p.brand_200,
         brand_300 = p.brand_300,
         brand_500 = p.brand_500,
         accent = accent(p),
         btn_bg = p.btn_bg,
         btn_hover = p.btn_hover,
         btn_fg = p.btn_fg,
         active_fg = active_fg,
         danger_fg = p.danger_fg,
         danger_hover = p.danger_hover,
         destructive_fg = destructive_fg,
         success_fg = p.success_fg,
         warning_fg = p.warning_fg,
         canvas = p.canvas,
         top_grad = top_grad,
         bot_grad = bot_grad,
     )
}

#[cfg(test)]
pub(crate) fn build_css_for_test() -> String {
    build_css(current_palette())
}

/// 指定色板的 CSS 物化（theme_palette_tests 双板断言用；与 build_css_for_test
/// 同款测试桥——build_css 本体保持私有）。
#[cfg(test)]
pub(crate) fn build_css_for_palette(p: &Palette) -> String {
    build_css(p)
}

/// 应用（或切换）主题：按 ThemeChoice 物化对应板（P10 三期恢复生效）——
/// 移除旧 provider、挂新的（同优先级后加载者胜），活动板标记同步更新
/// （current_palette 跟随；日志 TextTag 前景由调用方 sync_log_tag_colors 刷新）。
/// 可在 build() 期与 present 后重复调用（幂等）。
pub fn apply_theme(_win: &ApplicationWindow, choice: ThemeChoice) {
    let p = palette_for(choice);
    set_active_palette(p);
    // 规范 §3.6 背景图片：换板后重物化背景层——scrim 随新板（亮板白/暗板黑
    // ~45%），图片层不变；设置行选择/清除图片同样回调 background::apply()。
    crate::ui::background::apply();
    let css_text = build_css(p);
    let css = CssProvider::new();
    css.load_from_data(&css_text);
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    // 先移除旧 theme provider：否则叠加会导致上一套色板残留。
    THEME_PROVIDER.with(|p| {
        if let Some(old) = p.borrow_mut().take() {
            style_context_remove_provider_for_display(&display, &old);
        }
    });
    style_context_add_provider_for_display(
        &display,
        &css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    THEME_PROVIDER.with(|p| *p.borrow_mut() = Some(css));
}
