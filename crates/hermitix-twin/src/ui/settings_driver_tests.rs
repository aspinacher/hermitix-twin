//! 驱动面板的结果三态判定（2026-12-12 增设 ✓）。
//!
//! 为什么值得守：旧实现只有 `完成 / 失败` 二态 ✗ → 「包注册成功但设备没建成」被显示成
//! 「失败」✗ 或更糟的「完成」✗ → 用户原话「完全看不出来驱动安装成功还是失败」✓。

use super::settings_driver::result_mark;

/// 正例：三种状态各归各位 ✓
#[test]
fn result_mark_separates_three_states() {
    assert_eq!(result_mark("包已注册；设备已创建", true), "完成");
    assert_eq!(result_mark("失败：未取得管理员权限", false), "失败");
    // 部分完成：detail 带前缀 + ok=false ✓ → 必须显示中间态 ✓ 不是「失败」✗
    assert_eq!(
        result_mark("部分完成：包已注册；但设备创建失败", false),
        "部分完成"
    );
}

/// 反例：**没有前缀的部分失败不得冒充实态** ✓
#[test]
fn partial_mark_requires_the_prefix() {
    assert_eq!(result_mark("包注册成功，但设备没建成", false), "失败");
    assert_eq!(result_mark("全部完成", true), "完成");
}
