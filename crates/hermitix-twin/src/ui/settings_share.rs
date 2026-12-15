//! 设置页分节：共享开关提示（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_share(app: &AppRef) -> gtk4::Label {
    // 主机模式开关/配对码/刷新只在远程协助页「远程协助本机」区出现：
    // 共享是会话动作而非持久配置，两处各放一个开关会让状态源不一致。
    // 此处仅保留导航级提示。
    // 轮换周期取构建期快照（与 host_panel 说明行同因：响应化另列独立事项）。
    let pointer_secs = app
        .config
        .try_borrow()
        .map(|c| c.pin_refresh_secs)
        .unwrap_or_else(|_| hermitix_core::PIN_REFRESH_DEFAULT_SECS);
    let host_pointer = Label::new(None);
    // 走 tr_text 登记：文案随语言热切换（登记即设值，构建期也生效）。
    app.tr_text({
        let l = host_pointer.clone();
        move || {
            l.set_text(&trf!(
                "hint.share_pointer",
                &[("desc", &pin_rotation_desc(pointer_secs))]
            ))
        }
    });
    host_pointer.set_xalign(0.0);
    host_pointer.set_wrap(true);
    host_pointer.set_max_width_chars(56);
    host_pointer.set_css_classes(&["muted"]);

    host_pointer
}
