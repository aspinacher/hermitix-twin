//! config 测试续篇（按规则 22 拆出 ✓ —— 母件超 800 行 ✓）。

use super::super::config::migrate_immersive_on_connect;
use super::super::*;

#[test]
fn legacy_whitespace_is_tolerated() {
    let mut cfg = Config {
        immersive_on_connect: Some("  borderless  ".into()),
        ..Default::default()
    };
    migrate_immersive_on_connect(&mut cfg);
    assert_eq!(
        cfg.client_display.window_mode,
        crate::WindowMode::Borderless
    );
}

/// 反例：迁移是幂等的——连搬两次结果一样（旧字段清了，第二次无动作）。
#[test]
fn migration_is_idempotent() {
    let mut cfg = Config {
        immersive_on_connect: Some("fullscreen".into()),
        ..Default::default()
    };
    migrate_immersive_on_connect(&mut cfg);
    let once = cfg.client_display.window_mode;
    migrate_immersive_on_connect(&mut cfg);
    assert_eq!(cfg.client_display.window_mode, once);
}
