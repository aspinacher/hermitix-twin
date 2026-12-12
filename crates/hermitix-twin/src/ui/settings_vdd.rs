//! 设置页分节：虚拟显示后端（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_vdd(
    app: &AppRef,
    scroll: gtk4::ScrolledWindow,
    dual_box: gtk4::Box,
    collectors: &mut Vec<SettingCollector>,
) {
    // ---- 虚拟显示后端（v0.18.0 双驱动一键切换）----
    // 两种后端的能力边界不同，UI 必须如实说明，不能只给三个选项让用户猜：
    //   ZakoVDD（自研演化线）：命名共享纹理读帧 → **锁屏画面可用**
    //   MttVDD（社区 Virtual-Display-Driver）：DXGI 桌面复制 → **锁屏不可用**
    // 故选 mtt 时锁屏捕获会退回普通路径（黑屏/无输出），须明示。
    // 本节需要配置快照（借条只在本节内有效，避免与后续 borrow_mut 重叠）。
    let cfg = app.config.borrow();
    let vdd_combo = ComboBoxText::new();
    vdd_combo.append(Some("auto"), &tr!("opt.vdd.vdd.auto"));
    vdd_combo.append(Some("zako"), &tr!("opt.vdd.vdd.zako"));
    vdd_combo.append(Some("mtt"), &tr!("opt.vdd.vdd.mtt"));
    vdd_combo.set_active_id(Some(
        crate::vdd_backend::VddBackendKind::parse(&cfg.vdd_backend).as_str(),
    ));
    setting_row(&dual_box, "虚拟显示后端", &vdd_combo);
    block_scroll_warp(&vdd_combo, &scroll);
    // 锁屏捕获就绪度标签（v0.21.0，见下面 #[cfg(windows)] 块填充）。
    let lock_label = Label::new(None);
    lock_label.set_xalign(0.0);
    lock_label.set_wrap(true);
    lock_label.set_css_classes(&["muted"]);
    // 实时探测：把两个后端的真实可用性显示出来，而不是让用户凭选项猜。
    let vdd_probe_label = Label::new(None);
    vdd_probe_label.set_xalign(0.0);
    vdd_probe_label.set_wrap(true);
    vdd_probe_label.set_css_classes(&["muted"]);
    {
        let (_chosen, probes) = crate::vdd_backend::resolve(
            crate::vdd_backend::VddBackendKind::parse(&cfg.vdd_backend),
        );
        let mut lines = Vec::new();
        for p in &probes {
            let mark = if p.available { "✓" } else { "✗" };
            let mut line = format!("{} {}：{}", mark, p.kind.label(), p.detail);
            if p.available && p.display_count > 0 {
                line.push_str(&trf!(
                    "vdd.screen_count",
                    &[("n", &p.display_count.to_string())]
                ));
            }
            if !p.driver_version.is_empty() {
                line.push_str(&format!(" v{}", p.driver_version));
            }
            lines.push(line);
        }
        vdd_probe_label.set_text(&lines.join("\n"));
    }
    dual_box.append(&vdd_probe_label);
    // v0.21.0 锁屏捕获就绪度（与 CLI `vdd info` 同源）：
    // 光看「后端可用」会漏掉拓扑前提——VDD 必须在克隆拓扑下镜像物理屏，
    // 锁屏画面才到得了它（实测依据见交接文档 §27.5 / §28.3）。
    #[cfg(windows)]
    {
        let topo = crate::display::current_topology();
        match crate::vdd_backend::lock_screen_capture_ready(topo) {
            crate::vdd_backend::LockScreenVerdict::Ready { note } => {
                lock_label.set_text(&trf!("vdd.lock_ready", &[("note", &note.to_string())]));
            }
            crate::vdd_backend::LockScreenVerdict::NotReady { reason } => {
                lock_label.set_text(&trf!(
                    "vdd.lock_not_ready",
                    &[("reason", &reason.to_string())]
                ));
            }
        }
    }
    dual_box.append(&lock_label);
    let vdd_warn = Label::new(None);
    vdd_warn.set_xalign(0.0);
    vdd_warn.set_wrap(true);
    vdd_warn.set_css_classes(&["muted"]);
    vdd_warn.set_text(
        "切换后端只影响下次启动共享；不热切换驱动（那需要 PnP + 管理员权限，且必然黑屏一下）。锁屏画面仅 ZakoVDD 支持。"
    );
    dual_box.append(&vdd_warn);

    // R-22：本节采集闭包（虚拟显示后端：只写配置字符串，下次启动共享时生效）。
    collectors.push(std::boxed::Box::new({
        let vdd_combo = vdd_combo.clone();
        move |cfg: &mut Config| {
            cfg.vdd_backend = vdd_combo
                .active_id()
                .map(|id| id.to_string())
                .unwrap_or_else(|| "auto".to_string());
            Ok(())
        }
    }));
}
