//! 设置页分节：共享开关提示（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_share(app: &AppRef) -> gtk4::Label {
    // ---- 共享开关已收敛到「远程协助」页（v0.4.0）----
    // 主机模式开关/配对码/刷新只在远程协助页「远程协助本机」区出现：
    // 共享是会话动作而非持久配置，两处各放一个开关会让状态源不一致。
    // 此处仅保留导航级提示。
    let pointer_secs = app
        .config
        .try_borrow()
        .map(|c| c.pin_refresh_secs)
        .unwrap_or_else(|_| hermitix_core::PIN_REFRESH_DEFAULT_SECS);
    let host_pointer = Label::new(Some(&format!(
        "共享本机屏幕：请前往「远程协助」页的「远程协助本机」区开启（配对码{}）。",
        pin_rotation_desc(pointer_secs)
    )));
    host_pointer.set_xalign(0.0);
    host_pointer.set_wrap(true);
    host_pointer.set_max_width_chars(56);
    host_pointer.set_css_classes(&["muted"]);

    host_pointer
}
