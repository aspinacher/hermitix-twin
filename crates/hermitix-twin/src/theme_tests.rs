//! 布局红线守护（2026-12-13 增设 ✓ —— 对应用户「界面布局需要重新设计」✓）。
//!
//! 治什么 ✓：用户三要求之「布局合理性 / 控件占比红线」原先**零机检** ✗
//! → 侧栏宽度由图标+文字自然撑开 ✓ 按钮尺寸全用 GTK 默认 ✓ →
//! 「主内容 ≥60%」「按钮 ≥32px」**嘴上说过 ✓ 代码里证不了** ✗ ✓。

use crate::theme::build_css_for_test;

/// **侧栏定宽 + 按钮最小尺寸**必须真的在生成的 CSS 里 ✓
#[test]
fn layout_red_lines_are_in_generated_css() {
    let css = build_css_for_test();
    // ① 侧栏定宽 ✓（min/max **都要有** ✓ 只设 min 会被内容撑爆 ✗ ✓）✓。
    assert!(
        css.contains("list.nav-sidebar { min-width: 208px; max-width: 240px; }"),
        "侧栏必须定宽 208~240px ✓ —— 旧实现零宽度治理 ✗ 内容区占比不可证 ✗ ✓）"
    );
    // ② 按钮最小高度 32px ✓（用户红线 ✓ WCAG 2.2 AA 24×24 之上 ✓）✓。
    assert!(
        css.contains("min-height: 32px;") && css.contains("min-width: 24px;"),
        "按钮必须 min-height:32px + min-width:24px ✓ —— 旧实现全用 GTK 默认 ✗ 红线未落地 ✗ ✓）"
    );
    // ③ 不许有低于 32 的按钮 min-height ✓（特异性冲突会悄悄赢 ✗ ✓）✓。
    for cap in css.split("min-height:").skip(1) {
        let px: String = cap
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(v) = px.parse::<u32>() {
            assert!(
                v >= 32,
                "存在 min-height:{v}px < 32px ✓ —— 控件占比红线被破 ✓（升到 32 或用显式豁免 ✓）✓"
            );
        }
    }
}
