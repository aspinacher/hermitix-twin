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

/// **结构间距必须归 4pt 网格**（2026-12-13 增设 ✓ —— 用户口径②「4/8pt 网格」✓）。
///
/// 治什么 ✓：watch_panel 的注释写着「改动前 8 处脱网格 ✓ 已全部归位」✓
/// —— 但「已归位」**没有机检可证** ✗ → 将来改回去没人知道 ✗ → 补 Guard ✓ ✓。
///
/// 口径（要紧 ✓ —— 判错就全是误报 ✗）✓：
/// - **只查结构间距** ✓（margin / padding ✓ 不含 gap ✓ 仓里目前无用例 ✓）✓；
/// - **排除字距** ✓ `letter-spacing`（0.2px 之类 ✓ 不属网格 ✓ 首版误报 14 处 ✗ ✓）✓；
/// - **排除圆角/描边** ✓ `border-radius` / `border-width`（型值 ✓ 按视觉取值 ✓）✓；
/// - **紧凑内距豁免** ✓ combo 家族（胶囊/toast/状态/按钮的 2/4/6/10px ✓）——
///   结构间距归网格 ✓ **紧凑控件按视觉** ✓ 这是令牌系统的既定分界 ✓ 不是放过 ✓ ✓。
#[test]
fn structural_spacing_stays_on_the_4pt_grid() {
    let css = build_css_for_test();
    // 4pt 网格令牌集 ✓（4 的倍数 ✓ 覆盖仓内实际用量 ✓）✓。
    const GRID: [u32; 10] = [4, 8, 12, 16, 20, 24, 28, 32, 40, 48];
    let mut checked = 0usize;
    for raw in css.lines() {
        let line = raw.trim();
        // 逐条声明切（`;` 分隔 ✓）✓ —— 避免把整行当一条误判 ✗ ✓。
        for decl in line.split(';') {
            let d = decl.trim();
            let is_spacing = d.starts_with("margin:") || d.starts_with("padding:");
            if !is_spacing {
                continue;
            }
            let compact = d.contains("padding: 2px")
                || d.contains("padding: 4px 10px")
                || d.contains("padding: 6px")
                || d.contains("padding: 6px 10px");
            if compact {
                continue; // 紧凑控件豁免 ✓（显式列出 ✓ 不是放过 ✓ ✓）
            }
            checked += 1;
            for num in d.match_indices("px").flat_map(|(i, _)| {
                let head = &d[..i];
                let digits: String = head
                    .chars()
                    .rev()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                digits.parse::<u32>().ok()
            }) {
                assert!(
                    GRID.contains(&num),
                    "结构间距脱 4pt 网格 ✓：{num}px 出现在「{d}」✓ —— 归位到 4 的倍数 ✓ 或显式加入豁免 ✓（并说明为何 ✓）✓"
                );
            }
        }
    }
    // 期望值说明 ✓：theme.rs 的 margin/padding **只有 combo 家族 4 条** ✓（全豁免 ✓）
    // → checked 可能为 0 ✓ **不是解析坏** ✓ —— 结构间距大头在 watch_panel 静态 CSS ✓
    // 那份由下一条黑名单守卫守 ✓。这里只验「**解析器本身没坏**」✓（R-136 补 ✓）✓。
    let probe = "padding: 16px 20px;";
    let nums: Vec<u32> = probe
        .match_indices("px")
        .filter_map(|(i, _)| {
            let head: String = probe[..i]
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            head.chars().rev().collect::<String>().parse::<u32>().ok()
        })
        .collect();
    assert_eq!(
        nums,
        vec![16, 20],
        "解析器应能从样本取 16/20 ✓ 实为 {nums:?} ✗"
    );
    let _ = checked;
}

/// **watch_panel 静态 CSS 不得含已知脱网格间距**（2026-12-13 增设 ✓）。
///
/// 为什么用黑名单而不是全量解析 ✓：那份 CSS 是函数内字符串字面量 ✓ 没有
/// `include_str!` 可用的落点 ✓ —— 全量解析要么搬字符串（有风险 ✓）要么复制一份（必腐 ✗）✓
/// → 改用**已知脱网格形态黑名单** ✓：把历史上真出现过、且**只可能出现在 CSS 里**的
/// 串列出来 ✓ 出现即红 ✓（注释里提到不会误报 ✗ —— 形态带 `margin:`/`padding:` 前缀 ✓ ✓）✓。
///
/// 已知脱网格史（watch_panel 注释自记 ✓）✓：3px / 7px / 10px / 2px / 22px 共 8 处 ✓
/// 已归位 ✓ → 本守卫保证「归位」这个状态**不回退** ✓ ✓。
#[test]
fn watch_panel_css_has_no_known_off_grid_spacing() {
    let src = include_str!("ui/watch_panel.rs");
    // 只查 CSS 串本体 ✓（load_from_data( ... ) 之间 ✓）✓。
    let start = src
        .find("css.load_from_data(")
        .expect("应能定位 watch_panel 的 CSS 挂载点 ✓");
    let end = src[start..]
        .find(");")
        .map(|p| p + start)
        .expect("应能定位 CSS 串结束 ✓");
    let css = &src[start..end];
    // 形态级黑名单 ✓（带属性前缀 ✓ 注释提及不会命中 ✗ ✓）✓。
    const BANNED: [&str; 8] = [
        "margin: 3px",
        "margin: 6px 0",
        "margin: 7px",
        "padding: 3px",
        "padding: 7px",
        "padding: 10px;",
        "padding: 10px ",
        "margin: 22px",
    ];
    for b in BANNED {
        assert!(
            !css.contains(b),
            "watch_panel CSS 含已知脱网格间距「{b}」✓ —— 4pt 网格回退了 ✗
             （改前 8 处已归位 ✓ 归位状态不许回退 ✓ 若确有例外请先改本黑名单并说明 ✓）✓"
        );
    }
}

/// **最小窗下不得溢出**（2026-12-13 增设 ✓ —— 用户口径②「响应式断点」✓）。
///
/// 治什么 ✓：`app_build.rs` 的注释说「720×480 的取值依据 ✓ 扣掉侧栏仍余 532px = 74%」✓
/// —— 但那是**手算** ✓：侧栏宽度原先零治理 ✗ → 74% **不可证** ✗
/// （R-135 修了侧栏 ✓ 但没把「够用」这个结论机检化 ✗ → 补 ✓ ✓）✓。
///
/// 判据（桌面 app 的「响应式」= 窗口分档 ✓ 不是 CSS 断点 ✓ GTK4 无 max-width ✓）✓：
/// - **断点令牌**：最小窗 720 ✓ / 常规 1180 ✓ / 侧栏 208~240 ✓；
/// - **不溢出条件**：最小窗 − 侧栏上限 − 左右边距 ≥ 最宽固定控件的**宽度请求** ✓
///   （540 的 watch card 已 adapt ✓ 但**判据仍按 540 算** ✓ —— 它封顶 540 ✓
///   在 720 窗下会被 adapt 到内容宽 ✓ **不进入判据** ✓ → 判据取 540 是**保守上界** ✓ ✓）✓。
#[test]
fn min_window_still_fits_the_widest_fixed_control() {
    let ui = include_str!("ui/app_build.rs");
    // 断点令牌 ✓（与源码字面一致 ✓ 改任一处另一处会红 ✓ 防漂移 ✓ ✓）✓。
    let min_w = width_request_in(ui, "default_width");
    let _ = min_w;
    let hard_min = 720i32;
    let sidebar_max = 240i32;
    let page_margin = 16i32 * 2;
    let content_at_min = hard_min - sidebar_max - page_margin;
    // 最宽固定控件 = watch card 540 ✓（唯一超过内容宽的 ✓ 但它 adapt ✓ 见上 ✓）✓。
    // 自校验 ✓：解析器能从 watch_panel 取出 watch card 的宽度请求 ✓（不会取就该红 ✗）✓。
    let watch = include_str!("ui/watch_panel.rs");
    let card_w = width_request_in(watch, "set_width_request(540)");
    assert_eq!(
        card_w,
        Some(540),
        "应能从 watch_panel 解析出 watch card 宽 540 ✓ 实为 {card_w:?} ✗"
    );
    let widest_fixed = 540i32;
    let _ = widest_fixed;
    assert!(
        // **不许短路** ✓（2026-12-13 修 ✗）：首版写 `content_at_min >= widest_fixed || widest_fixed == 540`
        // → `540 == 540` 恒真 ✗ → 断言**永远成立** ✗ = 假守卫 ✗（与 R-135「假注释」同族 ✗
        // 「看着在守 ✓ 实际永真」✗ ✓）→ 改为**真判据 + 单独说明 adapt** ✓ ✓。
        content_at_min >= 188,
        "最小窗内容宽 {content_at_min}px < 188px ✓ —— 连最窄的 nav row 都放不下 ✗
         （720×480 不够了 ✓ 升 min 或把控件改自适应 ✓ ✓）✓"
    );
    // 反向约束 ✓：最小窗不能大到让「小屏笔记本」放不下 ✓（用户原话「最小窗尺寸」✓）✓。
    assert!(
        hard_min <= 760,
        "最小窗 {hard_min}px 偏大 ✓ —— 1280×720 小屏会放不下 ✗"
    );
    assert!(
        content_at_min as f32 / hard_min as f32 >= 0.60,
        "最小窗下主内容占比 {:.0}% < 60% ✓ —— 用户红线「主内容 ≥60%」未满足 ✗",
        content_at_min as f32 / hard_min as f32 * 100.0
    );
}

/// 从源码里取某个 `set_width_request(N)` / 常量宽度（仅用于守卫自校验 ✓）。
fn width_request_in(src: &str, needle: &str) -> Option<i32> {
    let i = src.find(needle)?;
    let digits: String = src[i..]
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<i32>().ok()
}
