//! theme.rs — P10 一期：Moonlight 风格**深色唯一**色板（§1）。
//!
//! 设计规范唯一事实源 = `docs/design/UI-moonlight-style.md`：
//! - §1 色板（仅深色）：bg/surface/elevated/accent/accent-dim/text/text2/danger/
//!   success/warn 十角色直接物化为 CSS 规则；浅色主题一期不做（规范非目标）。
//! - 配置兼容：`Config.theme`（ThemeChoice）字段保留在 hermitix-core（只读 crate），
//!   但 UI 一期忽略该选择、一律物化同一套 Moonlight 深色板（apply_theme 的
//!   choice 入参不使用），旧配置文件不需要迁移，二期恢复主题切换只改本文件。
//! - 对比度红线（规范 §1）：text/bg ≥ 4.5:1；accent 只用于可交互元素。
//!   按钮前景用深色字（#141414 on #8B7CF6 ≈ 5.5:1）——白字在 accent 上只有
//!   ≈3.0:1，不达标，故弃用「accent 底白字」的常规做法，记录为取舍。
//! - v2 修正（2026-12-17，规范 §1）：accent 蓝→紫 #4C8DFF→#8B7CF6、accent-dim
//!   #2F5FCC→#6E5FD0；派生档（选中底/按下/hover/日志 info）按同 hue 调整。
//! - 视频画布（canvas）规范未给值：取纯黑 #000000（视频优先，信箱边缘不抢戏）。
//! - 描边/边框色规范未给值：按 bg/surface 阶梯派生（border #2E2E2E、
//!   border_strong #3D3D3D），不与十角色冲突。
//!
//! 机制：GTK4 CSS 无自定义属性，色板在运行时物化为具体 CSS 规则；
//! apply_theme = remove 旧 theme provider + add 新（display 级，与 load_css
//! 静态版式规则同优先级、后加载者胜）。

use gtk4::{
    style_context_add_provider_for_display, style_context_remove_provider_for_display,
    ApplicationWindow, CssProvider,
};
use hermitix_core::ThemeChoice;
use std::cell::RefCell;

/// 一套主题的完整色板。字段名沿用旧结构（消费方零改动），值域换成 §1 十角色
/// + 派生档；`dark` 恒 true（一期深色唯一）。
pub struct Palette {
    /// true = 暗板。一期恒 true（规范 §0：浅色主题非目标）；字段保留给
    /// 二期亮暗板恢复（一期无消费方，显式豁免 dead_code）。
    #[allow(dead_code)]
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

/// Moonlight 深色板（§1 十角色 + 派生档）：一期「Moonlight 风格深色板」
/// 是唯一色板（规范 §0：浅色主题非目标）；对比度校验见本文件测试。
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

/// 当前生效色板（日志 TextTag 前景等代码侧取色用）。
pub fn current_palette() -> &'static Palette {
    &P_MOONLIGHT
}

/// 焦点环/装饰强调色：深色板取 accent 提亮档（≥3.0，WCAG 1.4.11）。
fn accent(_p: &Palette) -> &'static str {
    P_MOONLIGHT.brand_300
}

/// destructive 按钮前景：深色板 danger 亮底 + 暗字（#141414 on #E5534B ≈ 5.0）。
fn destructive_fg(_p: &Palette) -> &'static str {
    P_MOONLIGHT.btn_fg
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
/// separator/paned/list>row/frame、窗口控制按钮。
///
/// Default 按钮填充用 `background-image` 渐变（normal/hover/active 全态），
/// 只覆盖 color 会被渐变图层盖回系统色——所有按钮/开关/滑杆/滚动条覆盖必须
/// 显式 `background-image: none` 方能让色板底色显形。
fn build_css(p: &Palette) -> String {
    let destructive_fg = destructive_fg(p);
    let top_grad = grad_of(p.bg);
    let bot_grad = grad_of(p.bg);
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
         .bar-driver-chip {{ background-color: {surface_2}; border: 1px solid {success_fg}; border-radius: 10px; padding: 2px 8px; }} \
         .bar-driver-dot {{ color: {success_fg}; font-size: 7px; }} \
         .bar-driver-label {{ color: {success_fg}; font-size: 11px; font-weight: 600; }} \
         list.nav-rail {{ min-width: 56px; background-color: {bg_subtle}; border-right-color: {border}; }} \
         list.nav-rail > row {{ border-radius: 8px; margin: 4px 8px; min-height: 40px; }} \
         list.nav-rail > row:hover {{ background-color: {surface_3}; }} \
         list.nav-rail > row:selected {{ background-color: {surface_3}; color: {text_1}; }} \
         list.nav-rail > row image {{ color: {text_2}; }} \
         list.nav-rail > row:selected image {{ color: {accent}; }} \
         .host-tile {{ background-color: {surface_2}; border: 2px solid transparent; }} \
         .host-tile:hover {{ background-color: {surface_3}; border-color: {border_strong}; }} \
         flowboxchild:selected .host-tile {{ background-color: {surface_3}; border-color: {accent}; }} \
         .tile-name {{ color: {text_1}; }} \
         .tile-addr {{ color: {text_2}; }} \
         .dot-online {{ color: {success_fg}; }} \
         .dot-connected {{ color: {accent}; }} \
         .dot-offline {{ color: {text_dim}; }} \
         .pair-dim {{ background-color: rgba(0, 0, 0, 0.55); }} \
         .pair-card {{ background-color: {surface_2}; border: 1px solid {border_strong}; }} \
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
         .suggested-action:active {{ background-color: {brand_200}; color: {text_1}; background-image: none; }} \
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
         frame > border {{ border-color: {border}; }} \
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

/// 应用（或切换）主题：一期深色唯一——无论 ThemeChoice 入参，一律物化
/// Moonlight 深色板；移除旧 provider、挂新的（同优先级后加载者胜）。
/// 可在 build() 期与 present 后重复调用（幂等）。
pub fn apply_theme(_win: &ApplicationWindow, _choice: ThemeChoice) {
    let css_text = build_css(&P_MOONLIGHT);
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

    /// 括号配平错误/残留 format 占位符/声明未闭合，运行时只会静默丢规则。
    /// 与 `css_contains_all_surface_and_semantic_rules` 叠加：后者兜选择器
    /// 笔误（检查键不存在即失败），本测试兜结构性语法错误。
    #[test]
    fn moonlight_css_is_structurally_sound() {
        let css = build_css(&P_MOONLIGHT);
        // ① format! 占位符必须全部物化。
        assert!(!css.contains("{{") && !css.contains("}}"), "残留转义花括号");
        assert!(
            !css.contains("{bg") && !css.contains("{border") && !css.contains("{accent"),
            "残留未物化命名参数"
        );
        // ② 括号配平。
        assert_eq!(
            css.matches('{').count(),
            css.matches('}').count(),
            "花括号不配平"
        );
        // ③ 无空选择器块。
        assert!(!css.contains("{}"), "存在空规则块");
        // ④ 每条声明以分号闭合。
        for block in css.split('}').filter(|b| b.contains('{')) {
            let decls = block.rsplit('{').next().unwrap_or("");
            let decls = decls.trim_end().trim_end_matches(';');
            for decl in decls.split(';') {
                let d = decl.trim();
                assert!(!d.is_empty(), "存在未闭合声明: {d:?}（规则块 {block:?}）");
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

    /// 规范 §1 色板必须逐字出现在 CSS 里（设计唯一事实源对账）。
    #[test]
    fn css_carries_the_spec_palette_verbatim() {
        let css = build_css(&P_MOONLIGHT);
        for (role, hex) in [
            ("bg", "#141414"),
            ("surface", "#1F1F1F"),
            ("elevated", "#2A2A2A"),
            ("accent", "#8B7CF6"),
            ("accent-dim", "#6E5FD0"),
            ("text", "#F2F2F2"),
            ("text2", "#9E9E9E"),
            ("danger", "#E5534B"),
            ("success", "#57AB5A"),
            ("warn", "#D9A03C"),
        ] {
            assert!(css.contains(hex), "CSS 缺规范色板角色 {role}={hex}");
        }
    }

    /// 深色唯一（规范 §0 非目标：浅色主题一期不做）：唯一色板即 Moonlight
    /// 暗板；apply_theme 的 ThemeChoice 入参一期被忽略（配置兼容，不迁移）。
    #[test]
    fn palette_is_dark_only() {
        // 常量断言走 const 块（clippy::assertions_on_constants 口径）。
        const { assert!(P_MOONLIGHT.dark) };
        assert_eq!(P_MOONLIGHT.bg, "#141414");
        assert_eq!(P_MOONLIGHT.surface_2, "#1F1F1F");
        assert_eq!(P_MOONLIGHT.surface_3, "#2A2A2A");
        // 亮板残留哨兵：旧浅色板 bg 值不得回流。
        assert_ne!(P_MOONLIGHT.bg, "#f4f6fb");
        assert_ne!(P_MOONLIGHT.bg, "#ececfb");
    }

    #[test]
    fn every_palette_field_is_hex_color() {
        let p = &P_MOONLIGHT;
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
                "{name} 不是 #rrggbb: {value}"
            );
            assert!(
                u64::from_str_radix(&value[1..], 16).is_ok(),
                "{name} 非十六进制: {value}"
            );
        }
    }

    /// 规范 §1 对比度红线：text/bg ≥ 4.5；按钮/语义前景 AA(4.5)。
    #[test]
    fn color_pairs_meet_wcag() {
        let p = &P_MOONLIGHT;
        let dfg = destructive_fg(p);
        let pairs = [
            ("text_1/bg（规范 §1 红线）", p.text_1, p.bg),
            ("btn_fg/btn_bg", p.btn_fg, p.btn_bg),
            ("btn_fg/btn_hover", p.btn_fg, p.btn_hover),
            ("destructive/danger_fg", dfg, p.danger_fg),
            ("destructive/danger_hover", dfg, p.danger_hover),
            ("text_1/surface_2", p.text_1, p.surface_2),
            ("text_1/surface_3", p.text_1, p.surface_3),
            ("text_2/surface_2", p.text_2, p.surface_2),
            ("success_fg/bg", p.success_fg, p.bg),
            ("warning_fg/bg", p.warning_fg, p.bg),
            ("danger_fg/bg", p.danger_fg, p.bg),
        ];
        for (name, fg, bg) in pairs {
            let ratio = contrast(fg, bg);
            assert!(
                ratio >= 4.5,
                "{name} 对比度 {ratio:.2} < 4.5（{fg} on {bg}）"
            );
        }
    }

    #[test]
    fn css_contains_all_surface_and_semantic_rules() {
        let css = build_css(&P_MOONLIGHT);
        for key in [
            ".section-card",
            ".guide-card",
            // P10：图标轨 + 磁贴 + 配对卡 + 状态药丸 + 流化 overlay。
            "list.nav-rail",
            "list.nav-rail > row:selected image",
            ".host-tile",
            "flowboxchild:selected .host-tile",
            ".pair-dim",
            ".pair-card",
            ".status-pill",
            ".stream-top",
            ".stream-bottom",
            ".dot-online",
            ".dot-connected",
            ".dot-offline",
            ".watch-bar",
            ".combo-bar",
            ".combo-btn",
            ".combo-status",
            ".combo-toast",
            ".error-text",
            ".seg-btn",
            ".session-chip",
            ".status-bar",
            ".immersive-exit",
            ".suggested-action",
            ".destructive-action",
            ".btn-danger-quiet",
            ".online-text",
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
            assert!(css.contains(key), "CSS 缺规则 {key}");
        }
        assert!(css.contains(p_danger()) && css.contains(p_brand50()));
        // 旧主题色不得回流（单一色板纪律）。
        assert!(!css.contains("#7c6cf5"), "旧品牌色残留");
        assert!(!css.contains("#d64545"), "旧错误红残留");
        // v2 修正波：v1 蓝 accent 不得回流（规范 §1 v2 紫）。
        assert!(
            !css.contains("#4C8DFF") && !css.contains("#2F5FCC"),
            "v1 蓝 accent 残留（应为 v2 紫 #8B7CF6/#6E5FD0）"
        );
        assert!(!css.contains("/*") && !css.contains("*/"), "GTK CSS 禁注释");
        // Default 主题按钮/开关的 background-image 渐变必须被 image:none 盖掉。
        assert!(
            css.matches("background-image: none").count() >= 6,
            "image:none 覆盖不足"
        );
    }

    fn p_danger() -> &'static str {
        P_MOONLIGHT.danger_fg
    }
    fn p_brand50() -> &'static str {
        P_MOONLIGHT.brand_50
    }
}
