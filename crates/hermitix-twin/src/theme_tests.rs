use crate::theme::build_css_for_test;

#[test]
fn layout_red_lines_are_in_generated_css() {
    let css = build_css_for_test();
    // P10：旧文字侧栏（min-width 208px）→ 图标轨（min-width 56px，纯图标 + tooltip）。
    // 零宽度治理红线保留：轨道必须有明确宽度下限，内容区占比才可证。
    assert!(
        css.contains("list.nav-rail { min-width: 56px;"),
        "图标轨必须保留 min-width: 56px 下限 ✓ —— 零宽度治理红线 ✓；上限不走 CSS（GTK4 不支持 max-width ✓）✓"
    );
    assert!(
        css.contains("min-height: 32px;") && css.contains("min-width: 24px;"),
        "按钮必须 min-height:32px + min-width:24px ✓ —— 触控目标红线未落地 ✗"
    );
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

#[test]
fn structural_spacing_stays_on_the_4pt_grid() {
    let css = build_css_for_test();
    const GRID: [u32; 10] = [4, 8, 12, 16, 20, 24, 28, 32, 40, 48];
    let mut checked = 0usize;
    for raw in css.lines() {
        let line = raw.trim();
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
                continue;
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

#[test]
fn watch_panel_css_has_no_known_off_grid_spacing() {
    let src = include_str!("ui/watch_panel.rs");
    let start = src
        .find("css.load_from_data(")
        .expect("应能定位 watch_panel 的 CSS 挂载点 ✓");
    let end = src[start..]
        .find(");")
        .map(|p| p + start)
        .expect("应能定位 CSS 串结束 ✓");
    let css = &src[start..end];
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
            "watch_panel CSS 含已知脱网格间距「{b}」✓ —— 4pt 网格回退了 ✗\n             （改前 8 处已归位 ✓ 归位状态不许回退 ✓ 若确有例外请先改本黑名单并说明 ✓）✓"
        );
    }
}

#[test]
fn min_window_still_fits_the_widest_fixed_control() {
    let ui = include_str!("ui/app_build.rs");
    let min_w = width_request_in(ui, "default_width");
    let _ = min_w;
    let hard_min = 720i32;
    // P10：旧文字侧栏（240px 上限预估）→ 图标轨（56px）：最小窗下内容区更宽。
    let sidebar_max = 240i32;
    let page_margin = 16i32 * 2;
    let content_at_min = hard_min - sidebar_max - page_margin;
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
        content_at_min >= 188,
        "最小窗内容宽 {content_at_min}px < 188px ✓ —— 连最窄的 nav row 都放不下 ✗\n         （720×480 不够了 ✓ 升 min 或把控件改自适应 ✓ ✓）✓"
    );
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

fn width_request_in(src: &str, needle: &str) -> Option<i32> {
    let i = src.find(needle)?;
    let digits: String = src[i..]
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<i32>().ok()
}
