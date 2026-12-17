//! theme_palette_tests — theme.rs 双板单元测试（规则 22 ≤800 行从 theme.rs 拆出）。
//!
//! 与 theme_tests.rs（版式红线）同款模式：经 crate::theme 的 pub/pub(crate) API
//! 与 build_css_for_palette 测试桥访问，不触私有项。暗板对账 = 规范 §1；
//! 亮板对账 = 规范 §1.1（P10 三期 v3，默认=浅色）。

use crate::theme::{
    build_css_for_palette, current_palette, destructive_fg, palette_for, set_active_palette,
    system_prefers_dark, Palette, P_MOONLIGHT, P_MOONLIGHT_LIGHT,
};
use hermitix_core::ThemeChoice;

/// 括号配平错误/残留 format 占位符/声明未闭合，运行时只会静默丢规则。
/// 与 `css_contains_all_surface_and_semantic_rules` 叠加：后者兜选择器
/// 笔误（检查键不存在即失败），本测试兜结构性语法错误。
#[test]
fn moonlight_css_is_structurally_sound() {
    // 三期双板：结构校验对两板同跑（build_css 按板分支只换色值不换结构）。
    css_is_structurally_sound(&build_css_for_palette(&P_MOONLIGHT));
    css_is_structurally_sound(&build_css_for_palette(&P_MOONLIGHT_LIGHT));
}

fn css_is_structurally_sound(css: &str) {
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
    let css = build_css_for_palette(&P_MOONLIGHT);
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

/// 双板钉死（P10 三期，规范 §1/§1.1）：暗板 = v2 值原样、亮板 = §1.1
/// 规范给值（danger 为校准值 #CC3E37，理由见函数内注）；旧浅色板（#f4f6fb/
/// ececfb 系）回流哨兵两板都保留——死板不得复活。
#[test]
fn palettes_pin_dark_and_light_values() {
    // 常量断言走 const 块（clippy::assertions_on_constants 口径）。
    const { assert!(P_MOONLIGHT.dark) };
    const { assert!(!P_MOONLIGHT_LIGHT.dark) };
    // 暗板 v2 值钉死（规范 §1 表）。
    assert_eq!(P_MOONLIGHT.bg, "#141414");
    assert_eq!(P_MOONLIGHT.surface_2, "#1F1F1F");
    assert_eq!(P_MOONLIGHT.surface_3, "#2A2A2A");
    assert_eq!(P_MOONLIGHT.brand_300, "#8B7CF6");
    // 亮板 §1.1 规范给值钉死。
    assert_eq!(P_MOONLIGHT_LIGHT.bg, "#F7F6F3");
    assert_eq!(P_MOONLIGHT_LIGHT.bg_subtle, "#EFEEEA");
    assert_eq!(P_MOONLIGHT_LIGHT.surface_2, "#FFFFFF");
    assert_eq!(P_MOONLIGHT_LIGHT.surface_3, "#ECEBE7");
    assert_eq!(P_MOONLIGHT_LIGHT.border, "#E3E1DB");
    assert_eq!(P_MOONLIGHT_LIGHT.border_strong, "#D5D2CA");
    assert_eq!(P_MOONLIGHT_LIGHT.text_1, "#1F1E1C");
    assert_eq!(P_MOONLIGHT_LIGHT.text_2, "#6B6862");
    assert_eq!(P_MOONLIGHT_LIGHT.brand_50, "#EEEBFC");
    assert_eq!(P_MOONLIGHT_LIGHT.brand_200, "#6E5FD0");
    assert_eq!(P_MOONLIGHT_LIGHT.brand_300, "#6354C9");
    // danger 哨兵同步更新（校准=合法改动，对比度统一校准波 2026-12-17）：§1.1 原值
    // #D9433B 白底仅 4.36:1 低于 4.5 红线 → #CC3E37（白底 4.87/bg 4.51，ΔH=0.2° 保色相）。
    // 哨兵目的不变 = 防旧浅色板 #f4f6fb/#ececfb 回流（见下 assert_ne）；暗板 danger 不动。
    assert_eq!(P_MOONLIGHT_LIGHT.danger_fg, "#CC3E37");
    assert_eq!(P_MOONLIGHT_LIGHT.success_fg, "#4A9B52");
    assert_eq!(P_MOONLIGHT_LIGHT.warning_fg, "#B8862E");
    // 旧浅色板回流哨兵：两板 bg 都不得是死板值。
    for p in [&P_MOONLIGHT, &P_MOONLIGHT_LIGHT] {
        assert_ne!(p.bg, "#f4f6fb");
        assert_ne!(p.bg, "#ececfb");
    }
}

/// 规范 §1.1 亮板角色必须逐字出现在亮板 CSS 里（暗板对账测试同款纪律）。
#[test]
fn light_css_carries_the_spec_palette_verbatim() {
    let css = build_css_for_palette(&P_MOONLIGHT_LIGHT);
    for (role, hex) in [
        ("bg", "#F7F6F3"),
        ("bg_subtle", "#EFEEEA"),
        ("surface", "#FFFFFF"),
        ("elevated", "#ECEBE7"),
        ("border", "#E3E1DB"),
        ("border_strong", "#D5D2CA"),
        ("text", "#1F1E1C"),
        ("text2", "#6B6862"),
        ("accent", "#8B7CF6"),
        ("text-accent", "#6354C9"),
        ("accent-dim", "#6E5FD0"),
        ("brand_50", "#EEEBFC"),
        // danger = 校准值（非 §1.1 原文；理由见钉死哨兵注）。
        ("danger", "#CC3E37"),
        ("success", "#4A9B52"),
        ("warn", "#B8862E"),
    ] {
        assert!(css.contains(hex), "亮板 CSS 缺规范色板角色 {role}={hex}");
    }
}

/// 亮板对比度门（规范 §1.1）：正文 ≥4.5:1；语义色在白卡（日志/卡片实际
/// 承托面）≥3:1。已知取舍（记录、不作门）：warn on bg ≈3.0（白卡上 3.2 达标）。
/// 旧取舍「白字 on danger ≈4.4（该色相上限）」由校准波解除：#D9433B→#CC3E37，
/// 白字/danger 与 danger/bg 双双进入 ≥4.5 门（body 表校准门两行）。
#[test]
fn light_color_pairs_meet_wcag() {
    let p = &P_MOONLIGHT_LIGHT;
    let body = [
        ("text_1/bg（规范 §1.1 红线）", p.text_1, p.bg),
        ("text_1/surface_2", p.text_1, p.surface_2),
        ("text_1/surface_3", p.text_1, p.surface_3),
        ("text_2/bg", p.text_2, p.bg),
        ("text_2/surface_2", p.text_2, p.surface_2),
        ("btn_fg/btn_bg", p.btn_fg, p.btn_bg),
        ("btn_fg/btn_hover", p.btn_fg, p.btn_hover),
        ("text_1/brand_50（选中底）", p.text_1, p.brand_50),
        // 对比度统一校准门（2026-12-17 波）：亮板 danger #D9433B→#CC3E37——
        // 白字/danger 4.87、danger/bg 4.51，均 ≥4.5，防旧值回流。
        ("白字/danger_fg（校准门）", "#FFFFFF", p.danger_fg),
        ("danger_fg/bg（校准门）", p.danger_fg, p.bg),
    ];
    for (name, fg, bg) in body {
        let ratio = contrast(fg, bg);
        assert!(
            ratio >= 4.5,
            "{name} 对比度 {ratio:.2} < 4.5（{fg} on {bg}）"
        );
    }
    let semantic = [
        ("danger/surface_2", p.danger_fg, p.surface_2),
        ("success/surface_2", p.success_fg, p.surface_2),
        ("warn/surface_2", p.warning_fg, p.surface_2),
        ("info_fg/bg", p.info_fg, p.bg),
        ("白字/accent-dim（按下态）", "#FFFFFF", p.brand_200),
    ];
    for (name, fg, bg) in semantic {
        let ratio = contrast(fg, bg);
        assert!(
            ratio >= 3.0,
            "{name} 对比度 {ratio:.2} < 3.0（{fg} on {bg}）"
        );
    }
}

/// 主题物化语义（P10 三期 apply_theme 恢复生效）：palette_for 按所选解析、
/// current_palette 随活动板标记；Auto 与 system_prefers_dark 同源一致。
#[test]
fn theme_materialization_follows_choice() {
    // 两板 bg 必须互异——下面的「按值同一性」断言才有区分力。
    assert_ne!(P_MOONLIGHT.bg, P_MOONLIGHT_LIGHT.bg);
    // 注意：P_MOONLIGHT 是 const（用点内联），身份比较只能按值不能按指针。
    let saved = current_palette().dark;
    set_active_palette(&P_MOONLIGHT);
    assert!(current_palette().dark && current_palette().bg == P_MOONLIGHT.bg);
    set_active_palette(&P_MOONLIGHT_LIGHT);
    assert!(!current_palette().dark && current_palette().bg == P_MOONLIGHT_LIGHT.bg);
    // palette_for 纯解析（不经 display，可在测试线程断言）。
    assert_eq!(palette_for(ThemeChoice::Dark).bg, P_MOONLIGHT.bg);
    assert_eq!(palette_for(ThemeChoice::Light).bg, P_MOONLIGHT_LIGHT.bg);
    let auto = palette_for(ThemeChoice::Auto);
    assert!(
        auto.bg == P_MOONLIGHT.bg || auto.bg == P_MOONLIGHT_LIGHT.bg,
        "Auto 必须落在两板之一"
    );
    assert_eq!(
        auto.dark,
        system_prefers_dark(),
        "Auto 解析必须与系统偏好探测同源"
    );
    // 复位（并行测试隔离：活动板标记是全局的）。
    set_active_palette(if saved {
        &P_MOONLIGHT
    } else {
        &P_MOONLIGHT_LIGHT
    });
}

#[test]
fn every_palette_field_is_hex_color() {
    // 三期双板：两板全字段都必须是 #rrggbb（CSS 生成路径两板同构）。
    every_field_of(&P_MOONLIGHT);
    every_field_of(&P_MOONLIGHT_LIGHT);
}

fn every_field_of(p: &Palette) {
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
    let css = build_css_for_palette(&P_MOONLIGHT);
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
    // StatusPill 可感知边界（对比度统一校准波 2026-12-17 跟进）：pill 必须带 1px
    // border_strong 描边——elevated 底对背景对比弱（亮板 1.10:1），描边是组件的
    // 可感知边界；两板同构（暗板 border/fill 1.32:1 同档约定，不硬凑 3:1）。
    let pill_rule = css
        .split(".status-pill {")
        .nth(1)
        .and_then(|r| r.split('}').next())
        .unwrap_or("");
    assert!(
        pill_rule.contains("border: 1px solid"),
        "status-pill 缺 1px border（elevated 底弱对比的可感知边界）"
    );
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
