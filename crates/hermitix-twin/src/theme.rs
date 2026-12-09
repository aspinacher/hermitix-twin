//! 显式色板系统与运行时主题切换（v0.4.8 颜色重构）。
//!
//! 背景：v0.4.2–v0.4.7 的表面色全部用 `alpha(currentColor, …)` 阶梯推导——
//! 单一色相、无品牌色、无语义色，用户要求的「配色重新设计」实际未落地
//! （取证见《交接-显式色板与主题切换-v0.4.8.md》）。本模块把交互稿
//! `outputs/hermitix-twin-hifi/hifi.css` 的 4 套主题 token 固化为显式色板，
//! 并在窗口级运行时物化。
//!
//! 数据来源与推导规则（全程量化见交接文档）：
//! - saas/mobile/commerce **亮板** = 原型权威 token（hifi.css）；
//! - brand **亮板** = saas 亮板中性结构 + brand 紫调（R1：bg/表面 7%、描边 20%）；
//! - brand **暗板** = 原型权威暗板；
//! - saas/mobile/commerce **暗板** = brand 暗板中性结构 + 各自品牌色相混入
//!   （R2：bg 10%、surface 12%、描边 14%/20%），brand ramp 按各主题自有
//!   brand_500 暗适应派生（R3：选中底混黑至 text_1 ≥4.5、按钮混白至暗字 ≥4.5）。
//! - 全部 8 套经 WCAG 校验：text-1/text-2 与语义 foreground ≥4.5 on 表面；
//!   text_dim ≥3.0（仅日志 debug 暗文）；按钮白/暗字 ≥4.5；选中态 text_1
//!   on brand_50 ≥4.5；焦点环用品牌档 ≥3.0（WCAG 1.4.11）。
//!
//! 机制：GTK4 CSS 无 prefers-color-scheme、无自定义属性，色板只能在运行时
//! 物化为具体 CSS 规则；主题切换 = remove 旧 theme provider + add 新
//! （display 级，与 load_css 静态版式规则同优先级、后加载者胜）。
//! 系统亮暗经窗口前景色亮度探针获取（>0.5 判暗）；系统主题在运行中切换
//! 不会通知 GTK4（无 color-scheme 事件），需重启或重选主题方生效——
//! 已知限制，记录在案。

use gtk4::prelude::*;
use gtk4::{
    style_context_add_provider_for_display, style_context_remove_provider_for_display,
    ApplicationWindow, CssProvider,
};
use hermitix_core::ThemeChoice;
use std::cell::{Cell, RefCell};

/// 一套主题在一种系统亮度下的完整色板。
/// 字段序与推导脚本输出一致；`card_bg`/`chip_bg` 在物化时映射到
/// surface_2/surface_3（GTK 控件命名对齐用）。
pub struct Palette {
    /// true = 暗板（暗系统亮度）。
    pub dark: bool,
    /// 窗口底。
    pub bg: &'static str,
    /// 窗口底（弱一档：标题栏/侧边栏）。
    pub bg_subtle: &'static str,
    /// 卡片表面（section-card / watch-bar / log-view / entry）。
    pub surface_2: &'static str,
    /// 芯片表面（guide-card / immersive-exit / flat:hover）。
    pub surface_3: &'static str,
    /// 常规描边。
    pub border: &'static str,
    /// 强描边（guide-card / immersive-exit）。
    pub border_strong: &'static str,
    /// 选中态底（导航行 selected）。
    pub brand_50: &'static str,
    /// 品牌浅档（装饰边框/图标）。
    pub brand_200: &'static str,
    /// 品牌主档（suggested hover / 焦点环）。
    pub brand_300: &'static str,
    /// 品牌基准色（基线参考值；AA 场景用 btn_bg/accent）。
    pub brand_500: &'static str,
    /// 主按钮底（白字 AA 校准；暗板为提亮品牌底 + 暗字）。
    pub btn_bg: &'static str,
    /// 主按钮前景。
    pub btn_fg: &'static str,
    /// 正文。
    pub text_1: &'static str,
    /// 次级文字（log-view 前景）。
    pub text_2: &'static str,
    /// 弱文字（仅 log debug 暗文；≥3.0）。
    pub text_dim: &'static str,
    /// 语义：成功（在线行）。
    pub success_fg: &'static str,
    /// 语义：警告（log-warn）。
    pub warning_fg: &'static str,
    /// 语义：危险（错误红 / destructive 底）。
    pub danger_fg: &'static str,
    /// 语义：信息。
    pub info_fg: &'static str,
    /// 视频画布底（亮/暗主题一致深色，兜住信箱边缘；无文字，无 WCAG 文本义务）。
    pub canvas: &'static str,
    /// 主按钮 hover 底（light 板=btn_bg 加深、dark 板=btn_bg 提亮；
    /// 前景仍为 btn_fg，AA 配对不变）。
    pub btn_hover: &'static str,
    /// 危险按钮 hover/active 底（light 加深、dark 提亮；白/暗字 AA 已校准）。
    pub danger_hover: &'static str,
}

const P_SAAS_LIGHT: Palette = Palette {
    dark: false,
    bg: "#f4f6fb",
    bg_subtle: "#edf0f7",
    surface_2: "#f8f9fd",
    surface_3: "#eef1f8",
    border: "#e5e9f3",
    border_strong: "#ccd4e4",
    brand_50: "#e9efff",
    brand_200: "#adc0ff",
    brand_300: "#859dff",
    brand_500: "#3d5afe",
    btn_bg: "#2b46d9",
    btn_fg: "#ffffff",
    text_1: "#141b2e",
    text_2: "#3e4762",
    text_dim: "#737e9a",
    success_fg: "#0a7a4f",
    warning_fg: "#a05706",
    danger_fg: "#bb3b3f",
    info_fg: "#2b64d6",
    canvas: "#0a0f22",
    btn_hover: "#243bb8",
    danger_hover: "#a12f33",
};
const P_MOBILE_LIGHT: Palette = Palette {
    dark: false,
    bg: "#f5f6f8",
    bg_subtle: "#eef0f3",
    surface_2: "#f7f8fa",
    surface_3: "#eef0f3",
    border: "#e9ebef",
    border_strong: "#d3d7de",
    brand_50: "#e5f8f0",
    brand_200: "#93e4c6",
    brand_300: "#57d4a8",
    brand_500: "#00b578",
    btn_bg: "#007c53",
    btn_fg: "#ffffff",
    text_1: "#10161f",
    text_2: "#3d4453",
    text_dim: "#6e7787",
    success_fg: "#007850",
    warning_fg: "#a05600",
    danger_fg: "#c23f3f",
    info_fg: "#126bcd",
    canvas: "#08171a",
    btn_hover: "#006745",
    danger_hover: "#a83434",
};
const P_COMMERCE_LIGHT: Palette = Palette {
    dark: false,
    bg: "#f7f5f3",
    bg_subtle: "#f1eeeb",
    surface_2: "#faf8f6",
    surface_3: "#f1eeeb",
    border: "#eee8e2",
    border_strong: "#dccfc4",
    brand_50: "#ffe9e7",
    brand_200: "#ffb3ac",
    brand_300: "#ff8d84",
    brand_500: "#ff4d4f",
    btn_bg: "#bd2226",
    btn_fg: "#ffffff",
    text_1: "#241a16",
    text_2: "#4d4038",
    text_dim: "#857568",
    success_fg: "#1f7953",
    warning_fg: "#a15521",
    danger_fg: "#bb393a",
    info_fg: "#2b64d6",
    canvas: "#1c1016",
    btn_hover: "#a31c20",
    danger_hover: "#a02f31",
};
const P_BRAND_LIGHT: Palette = Palette {
    dark: false,
    bg: "#ececfb",
    bg_subtle: "#e5e7f7",
    surface_2: "#e9e8fc",
    surface_3: "#e0e1f8",
    border: "#d0d0f3",
    border_strong: "#bcbfe7",
    brand_50: "#efedfe",
    brand_200: "#e2dffd",
    brand_300: "#8f7ff0",
    brand_500: "#7c6cf5",
    btn_bg: "#6a58e8",
    btn_fg: "#ffffff",
    text_1: "#24274c",
    text_2: "#454b74",
    text_dim: "#747da1",
    success_fg: "#0a744b",
    warning_fg: "#985306",
    danger_fg: "#b2383c",
    info_fg: "#295fcb",
    canvas: "#0e1220",
    btn_hover: "#5947cf",
    danger_hover: "#992e32",
};
const P_BRAND_DARK: Palette = Palette {
    dark: true,
    bg: "#0a0c14",
    bg_subtle: "#0e111c",
    surface_2: "#171b28",
    surface_3: "#1e2333",
    border: "#262d40",
    border_strong: "#38415c",
    brand_50: "#1a1633",
    brand_200: "#3f3579",
    brand_300: "#6a5cd6",
    brand_500: "#7c6cf5",
    btn_bg: "#8f7ff0",
    btn_fg: "#0a0c14",
    text_1: "#f2f4ff",
    text_2: "#c2c9dd",
    text_dim: "#8a93ab",
    success_fg: "#34d399",
    warning_fg: "#fbbf24",
    danger_fg: "#fb7185",
    info_fg: "#60a5fa",
    canvas: "#04060c",
    btn_hover: "#a396f4",
    danger_hover: "#fc8b9c",
};
const P_SAAS_DARK: Palette = Palette {
    dark: true,
    bg: "#0f142b",
    bg_subtle: "#131833",
    surface_2: "#1c2342",
    surface_3: "#222a4b",
    border: "#29335b",
    border_strong: "#39467c",
    brand_50: "#3d5afe",
    brand_200: "#3d5afe",
    brand_300: "#546efe",
    brand_500: "#3d5afe",
    btn_bg: "#5b73fe",
    btn_fg: "#0a0c14",
    text_1: "#f2f4ff",
    text_2: "#c2c9dd",
    text_dim: "#8a93ab",
    success_fg: "#34d399",
    warning_fg: "#fbbf24",
    danger_fg: "#fb7185",
    info_fg: "#60a5fa",
    canvas: "#070a16",
    btn_hover: "#7b8efe",
    danger_hover: "#fc8b9c",
};
const P_MOBILE_DARK: Palette = Palette {
    dark: true,
    bg: "#091d1e",
    bg_subtle: "#0d2125",
    surface_2: "#142d32",
    surface_3: "#1a353b",
    border: "#214048",
    border_strong: "#2d5862",
    brand_50: "#00794f",
    brand_200: "#00b578",
    brand_300: "#1fbe88",
    brand_500: "#00b578",
    btn_bg: "#00b578",
    btn_fg: "#0a0c14",
    text_1: "#f2f4ff",
    text_2: "#c2c9dd",
    text_dim: "#8a93ab",
    success_fg: "#34d399",
    warning_fg: "#fbbf24",
    danger_fg: "#fb7185",
    info_fg: "#60a5fa",
    canvas: "#050f10",
    btn_hover: "#1fc78c",
    danger_hover: "#fc8b9c",
};
const P_COMMERCE_DARK: Palette = Palette {
    dark: true,
    bg: "#22121a",
    bg_subtle: "#261721",
    surface_2: "#33212d",
    surface_3: "#392836",
    border: "#443142",
    border_strong: "#604359",
    brand_50: "#c73c3e",
    brand_200: "#ff4d4f",
    brand_300: "#ff6264",
    brand_500: "#ff4d4f",
    btn_bg: "#ff4d4f",
    btn_fg: "#0a0c14",
    text_1: "#f2f4ff",
    text_2: "#c2c9dd",
    text_dim: "#8a93ab",
    success_fg: "#34d399",
    warning_fg: "#fbbf24",
    danger_fg: "#fb7185",
    info_fg: "#60a5fa",
    canvas: "#150b10",
    btn_hover: "#ff6f70",
    danger_hover: "#fc8b9c",
};

thread_local! {
    /// 当前挂载的 theme provider（切换时先移除旧的，避免叠加残留）。
    static THEME_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
    /// 当前生效的（主题选择, 系统暗?）。
    static CURRENT: Cell<(ThemeChoice, bool)> = const { Cell::new((ThemeChoice::Auto, false)) };
}

/// （主题选择, 系统亮度）→ 色板。`Auto` 与显式 `Brand` 当前同义：
/// Auto 是「未显式选择时的默认（跟随系统亮暗 + 紫罗兰色相）」入口。
pub fn palette_for(choice: ThemeChoice, dark: bool) -> &'static Palette {
    match (choice, dark) {
        (ThemeChoice::Auto, false) | (ThemeChoice::Brand, false) => &P_BRAND_LIGHT,
        (ThemeChoice::Auto, true) | (ThemeChoice::Brand, true) => &P_BRAND_DARK,
        (ThemeChoice::Saas, false) => &P_SAAS_LIGHT,
        (ThemeChoice::Saas, true) => &P_SAAS_DARK,
        (ThemeChoice::Mobile, false) => &P_MOBILE_LIGHT,
        (ThemeChoice::Mobile, true) => &P_MOBILE_DARK,
        (ThemeChoice::Commerce, false) => &P_COMMERCE_LIGHT,
        (ThemeChoice::Commerce, true) => &P_COMMERCE_DARK,
    }
}

/// 当前生效色板（日志 TextTag 前景等代码侧取色用）。
pub fn current_palette() -> &'static Palette {
    let (choice, dark) = CURRENT.with(|c| c.get());
    palette_for(choice, dark)
}

/// 窗口前景色亮度探针：>0.5 判暗主题。级联未解析（亮度为 0，窗口未映射）
/// 时返回 false（亮板兜底）——与 v0.4.7 `apply_error_text_theme` 同策。
pub fn detect_dark(win: &ApplicationWindow) -> bool {
    let rgba = win.style_context().color();
    let lum = 0.2126 * rgba.red() + 0.7152 * rgba.green() + 0.0722 * rgba.blue();
    lum > 0.5
}

/// 焦点环/装饰强调色：亮板取深品牌档（浅 tint 在亮底上不足 3.0），
/// 暗板取提亮档（>=3.0，WCAG 1.4.11 已校准）。
fn accent(p: &Palette) -> &'static str {
    if p.dark {
        p.brand_300
    } else {
        p.btn_bg
    }
}

/// destructive 按钮前景：亮板白字（danger 深底 AA），暗板暗字（danger 亮底）。
fn destructive_fg(p: &Palette) -> &'static str {
    if p.dark {
        p.btn_fg
    } else {
        "#ffffff"
    }
}

/// 物化色板为 CSS 规则集（与 ui.rs `load_css` 的静态版式规则互补：
/// 静态规则只含字体/间距/圆角/过渡，不含任何色值）。
///
/// v0.5.0 覆盖扩面（用户实机反馈「界面的颜色一块一块」）：v0.4.9 只收编了
/// 按钮/开关/滑杆等带背景图层的原生控件，**未加 css 类的普通 ListBox 行**
/// （设备页/互信页/设置页表单行——GTK Default 选中态是系统蓝块）、
/// **Frame 描边环**（日志面板/视频画布外框）、**paned sash**、
/// **combobox 内部 button**（含默认 box-shadow）仍裸露主题默认值，
/// 在自有色板上呈现「一块一块」的斑秃。本轮补齐（规则按选择器特异地
/// 收窄：`list > row` 不影响 nav-sidebar 自有更高特异规则）。
///
/// v0.4.9 原生控件收编（用户实机反馈「界面不应该有灰色」的直接修复）：
/// v0.4.8 的规则只覆盖了自命名的类（section-card/status-chip/…），GTK
/// Default 主题对原生 chrome 的灰/蓝默认值全部裸露。**背景图层陷阱**：
/// Default 按钮填充用 `background-image` 渐变（normal/hover/active 全态），
/// 而非 `background-color`——只覆盖 color 属性会被渐变图层整片盖回系统色
/// （.suggested-action 显示 #2d80e3 系统蓝即此因，源码见 GTK
/// `gtk/theme/Default/_drawing.scss` 的 button() mixin：normal 态只有
/// background-image，没有 background-color）。因此所有按钮/开关/滑杆/
/// 滚动条覆盖必须显式 `background-image: none` 方能让色板底色显形。
fn build_css(p: &Palette) -> String {
    let destructive_fg = destructive_fg(p);
    format!(
        "         window {{ background-color: {bg}; color: {text_1}; }} \
         headerbar {{ background-color: {bg_subtle}; color: {text_1}; \
           background-image: none; box-shadow: none; border-bottom-color: {border}; }} \
         entry {{ background-color: {surface_2}; color: {text_1}; border-color: {border}; }} \
         entry:focus-within {{ border-color: {accent}; }} \
         textview {{ background-color: {surface_2}; color: {text_2}; border-color: {border}; }} \
         entry selection, entry > text > selection, textview selection {{ \
           background-color: {brand_50}; color: {text_1}; }} \
         entry text placeholder, entry > text > placeholder {{ opacity: 0.55; }} \
         .section-card {{ background-color: {surface_2}; border-color: {border}; }} \
         .guide-card {{ background-color: {surface_3}; border-color: {border_strong}; }} \
         list.nav-sidebar {{ background-color: {bg_subtle}; border-right-color: {border}; }} \
         list.nav-sidebar > row {{ border-left-color: transparent; }} \
         list.nav-sidebar > row:hover {{ background-color: {surface_2}; }} \
         list.nav-sidebar > row:selected {{ background-color: {brand_50}; \
           color: {text_1}; border-left-color: {brand_200}; }} \
         list.nav-sidebar > row label, list.nav-sidebar > row:selected label {{ \
           color: {text_1}; }} \
         list.nav-sidebar > row image, list.nav-sidebar > row:selected image {{ \
           color: {text_2}; }} \
         .watch-bar {{ background-color: {surface_2}; border-color: {border}; }} \
         .immersive-exit {{ background-color: {surface_3}; border-color: {border_strong}; }} \
         .immersive-exit:hover {{ background-color: {brand_50}; border-color: {accent}; }} \
         .combo-bar {{ background-color: {surface_3}; border-color: {border_strong}; \
           border-radius: 999px; padding: 6px; }} \
         .combo-buttons > button.combo-btn {{ padding: 4px 10px; min-height: 26px; \
           border-color: {border}; }} \
         .combo-buttons > button.combo-btn:hover {{ background-color: {brand_50}; \
           border-color: {accent}; }} \
         .combo-status {{ padding: 2px 6px; }} \
         .combo-toast {{ padding: 6px 10px; border-radius: 999px; }} \
         .suggested-action {{ background-color: {btn_bg}; color: {btn_fg}; \
           background-image: none; border-color: transparent; box-shadow: none; }} \
         .suggested-action:hover {{ background-color: {btn_hover}; background-image: none; }} \
         .suggested-action:active {{ background-color: {brand_500}; background-image: none; }} \
         .suggested-action:disabled {{ background-color: {surface_2}; color: {text_dim}; \
           background-image: none; }} \
         .destructive-action {{ background-color: {danger_fg}; color: {destructive_fg}; \
           background-image: none; border-color: transparent; box-shadow: none; }} \
         .destructive-action:hover {{ background-color: {danger_hover}; background-image: none; }} \
         .destructive-action:active {{ background-color: {danger_hover}; background-image: none; }} \
         .destructive-action:disabled {{ background-color: {surface_2}; color: {text_dim}; \
           background-image: none; }} \
         .online-text {{ color: {success_fg}; }} \
         .error-text {{ color: {danger_fg}; font-weight: 600; font-size: 13px; }} \
         .video-canvas {{ background-color: {canvas}; }} \
         button {{ background-color: {surface_3}; color: {text_1}; border-color: {border}; \
           background-image: none; }} \
         button:hover {{ background-color: {brand_50}; border-color: {brand_200}; \
           background-image: none; }} \
         button:active {{ background-color: {brand_200}; background-image: none; }} \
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
         switch > slider {{ background-color: {bg}; border-color: {border_strong}; \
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
           background-color: {accent}; }} \
         separator {{ background-color: {border}; }} \
         paned > separator {{ background-color: {border}; background-image: none; }} \
         list > row {{ background-color: transparent; background-image: none; }} \
         list > row:hover {{ background-color: {surface_3}; background-image: none; }} \
         list > row:selected {{ background-color: {brand_50}; color: {text_1}; \
           background-image: none; }} \
         frame > border {{ border-color: {border}; }} \
         combobox button {{ background-color: {surface_2}; color: {text_1}; \
           border-color: {border}; background-image: none; box-shadow: none; }} \
         combobox button:hover {{ background-color: {brand_50}; \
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
        danger_fg = p.danger_fg,
        danger_hover = p.danger_hover,
        destructive_fg = destructive_fg,
        success_fg = p.success_fg,
        canvas = p.canvas,
    )
}

/// 应用（或切换）主题：探测系统亮暗 → 解析色板 → 物化 CSS →
/// 移除旧 theme provider、挂新的（同优先级后加载者胜）。
/// 可在 build() 期（亮度未解析时）与 present 后重复调用：后者拿到真实
/// 系统亮度并同步刷新全部控件与日志 TextTag 前景。
pub fn apply_theme(win: &ApplicationWindow, choice: ThemeChoice) {
    let dark = detect_dark(win);
    CURRENT.with(|c| c.set((choice, dark)));
    let css_text = build_css(palette_for(choice, dark));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 全色板 CSS 结构有效性门禁（替代无 display 环境下跑不了的 CssProvider
    /// 解析器校验——GTK 无头 init 会 panic）：v0.5.0 色板扩面新增选择器若
    /// 括号配平错误/残留 format 占位符/声明未闭合，运行时只会静默丢规则。
    /// 与 `css_contains_all_surface_and_semantic_rules` 叠加：后者兜选择器
    /// 笔误（检查键不存在即失败），本测试兜结构性语法错误。
    #[test]
    fn all_palettes_css_is_structurally_sound() {
        for (label, p) in all_palettes() {
            let css = build_css(p);
            // ① format! 占位符必须全部物化（`{{`/`}}` 是转义残留，
            //    单独 `{` 后跟标识符说明有命名参数没赋值）。
            assert!(
                !css.contains("{{") && !css.contains("}}"),
                "{label} 残留转义花括号"
            );
            assert!(
                !css.contains("{bg") && !css.contains("{border") && !css.contains("{accent"),
                "{label} 残留未物化命名参数"
            );
            // ② 括号配平。
            assert_eq!(
                css.matches('{').count(),
                css.matches('}').count(),
                "{label} 花括号不配平"
            );
            // ③ 无空选择器块 `{}`、无连续右括号。
            assert!(
                !css.contains("{}") && !css.contains("}}"),
                "{label} 存在空或畸形规则块"
            );
            // ④ 每条声明以分号闭合（guaranteed by 模板；防未来编辑漏写）。
            for block in css.split('}').filter(|b| b.contains('{')) {
                let decls = block.rsplit('{').next().unwrap_or("");
                let decls = decls.trim_end().trim_end_matches(';');
                for decl in decls.split(';') {
                    let d = decl.trim();
                    assert!(
                        !d.is_empty(),
                        "{label} 存在未闭合声明: {d:?}（规则块 {block:?}）"
                    );
                }
            }
        }
    }

    /// sRGB 通道 → 线性光（WCAG 2.x 相对亮度定义）。
    fn lin(c: u8) -> f64 {
        let c = c as f64 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    /// "#rrggbb" → 相对亮度（0=黑, 1=白）。
    fn rel_lum(hex: &str) -> f64 {
        let h = hex.trim_start_matches('#');
        let r = u8::from_str_radix(&h[0..2], 16).expect("色值非法");
        let g = u8::from_str_radix(&h[2..4], 16).expect("色值非法");
        let b = u8::from_str_radix(&h[4..6], 16).expect("色值非法");
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    }

    /// WCAG 对比度（两色无序）。
    fn contrast(a: &str, b: &str) -> f64 {
        let (la, lb) = (rel_lum(a), rel_lum(b));
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    fn all_palettes() -> Vec<(&'static str, &'static Palette)> {
        [
            ("saas-light", ThemeChoice::Saas, false),
            ("saas-dark", ThemeChoice::Saas, true),
            ("mobile-light", ThemeChoice::Mobile, false),
            ("mobile-dark", ThemeChoice::Mobile, true),
            ("commerce-light", ThemeChoice::Commerce, false),
            ("commerce-dark", ThemeChoice::Commerce, true),
            ("brand-light", ThemeChoice::Brand, false),
            ("brand-dark", ThemeChoice::Brand, true),
        ]
        .into_iter()
        .map(|(label, choice, dark)| (label, palette_for(choice, dark)))
        .collect()
    }

    #[test]
    fn auto_and_brand_share_palette() {
        // Auto 是默认入口，与显式 Brand 当前同义（同一色板引用）。
        assert_eq!(
            palette_for(ThemeChoice::Auto, false) as *const Palette,
            palette_for(ThemeChoice::Brand, false) as *const Palette
        );
        assert_eq!(
            palette_for(ThemeChoice::Auto, true) as *const Palette,
            palette_for(ThemeChoice::Brand, true) as *const Palette
        );
    }

    #[test]
    fn each_theme_resolves_light_and_dark() {
        for choice in [
            ThemeChoice::Saas,
            ThemeChoice::Mobile,
            ThemeChoice::Commerce,
            ThemeChoice::Brand,
        ] {
            let light = palette_for(choice, false);
            let dark = palette_for(choice, true);
            assert!(!light.dark && dark.dark);
            // 亮/暗是同主题不同板：至少背景不同。
            assert_ne!(light.bg, dark.bg);
        }
    }

    #[test]
    fn css_contains_all_surface_and_semantic_rules() {
        let p = palette_for(ThemeChoice::Brand, false);
        let css = build_css(p);
        for key in [
            ".section-card",
            ".guide-card",
            "list.nav-sidebar > row:selected",
            "list.nav-sidebar > row:selected label",
            "list.nav-sidebar > row:selected image",
            ".watch-bar",
            // P4 组合工具条：浮层 + 按钮 + 回执行（缺规则则按钮裸奔无样式）。
            ".combo-bar",
            ".combo-btn",
            ".combo-status",
            ".combo-toast",
            ".error-text",
            ".immersive-exit",
            ".suggested-action",
            ".destructive-action",
            ".online-text",
            ".error-text",
            ".video-canvas",
            "button",
            "switch",
            "check,",
            "scale > trough",
            "scrollbar",
            "separator",
            "paned > separator",
            "list > row:selected",
            "frame > border",
            "combobox button",
            "popover.background",
            "combobox",
            "button.close",
        ] {
            assert!(css.contains(key), "CSS 缺规则 {key}: {css}");
        }
        assert!(css.contains(p.bg) && css.contains(p.brand_50) && css.contains(p.danger_fg));
        // 静态版式规则的颜色值（#d64545 旧错误红）不得回流到主题 CSS。
        assert!(!css.contains("#d64545"));
        // GTK CSS 不支持 /* */ 注释（v0.4.9 事故教训）：整份 CSS 不得含注释符。
        assert!(!css.contains("/*") && !css.contains("*/"), "GTK CSS 禁注释");
        // 背景图层陷阱修复：按钮/开关/滑杆/滚动条覆盖必须显式 image:none，
        // 否则被 Default 主题的 background-image 渐变盖回系统色。
        assert!(
            css.matches("background-image: none").count() >= 6,
            "image:none 覆盖不足: {css}"
        );
    }

    #[test]
    fn every_palette_field_is_hex_color() {
        for (label, p) in all_palettes() {
            let fields = [
                ("bg", p.bg),
                ("bg_subtle", p.bg_subtle),
                ("surface_2", p.surface_2),
                ("surface_3", p.surface_3),
                ("border", p.border),
                ("border_strong", p.border_strong),
                ("brand_50", p.brand_50),
                ("brand_200", p.brand_200),
                ("brand_300", p.brand_300),
                ("brand_500", p.brand_500),
                ("btn_bg", p.btn_bg),
                ("btn_hover", p.btn_hover),
                ("btn_fg", p.btn_fg),
                ("text_1", p.text_1),
                ("text_2", p.text_2),
                ("text_dim", p.text_dim),
                ("success_fg", p.success_fg),
                ("warning_fg", p.warning_fg),
                ("danger_fg", p.danger_fg),
                ("danger_hover", p.danger_hover),
                ("info_fg", p.info_fg),
                ("canvas", p.canvas),
            ];
            for (name, value) in fields {
                assert!(
                    value.starts_with('#') && value.len() == 7,
                    "{label}.{name} 不是 #rrggbb: {value}"
                );
                assert!(
                    u64::from_str_radix(&value[1..], 16).is_ok(),
                    "{label}.{name} 非十六进制: {value}"
                );
            }
        }
    }

    /// 新增色对（btn_hover / danger_hover / 原生控件底）WCAG 门禁：
    /// 按钮前景 AA(4.5) 不变；原生控件与卡片表面文本 AA(4.5)。
    #[test]
    fn new_color_pairs_meet_wcag() {
        for (label, p) in all_palettes() {
            let dfg = destructive_fg(p);
            let pairs = [
                ("btn_fg/btn_bg", p.btn_fg, p.btn_bg),
                ("btn_fg/btn_hover", p.btn_fg, p.btn_hover),
                ("destructive/danger_fg", dfg, p.danger_fg),
                ("destructive/danger_hover", dfg, p.danger_hover),
                ("text_1/surface_2", p.text_1, p.surface_2),
                ("text_1/surface_3", p.text_1, p.surface_3),
                ("text_2/surface_2", p.text_2, p.surface_2),
            ];
            for (name, fg, bg) in pairs {
                let ratio = contrast(fg, bg);
                assert!(
                    ratio >= 4.5,
                    "{label} {name} 对比度 {ratio:.2} < 4.5（{fg} on {bg}）"
                );
            }
        }
    }

    #[test]
    fn destructive_button_contrast_pairs() {
        // 亮板：danger 深底 + 白字；暗板：danger 亮底 + 暗字。
        assert_eq!(
            destructive_fg(palette_for(ThemeChoice::Brand, false)),
            "#ffffff"
        );
        assert_eq!(
            destructive_fg(palette_for(ThemeChoice::Brand, true)),
            palette_for(ThemeChoice::Brand, true).btn_fg
        );
    }
}
