//! 设置页分节：双端显示配置（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_display(
    app: &AppRef,
    scroll: gtk4::ScrolledWindow,
    collectors: &mut Vec<SettingCollector>,
) -> (gtk4::Box, gtk4::Box) {
    // ---- 双端显示配置分区（v0.14.0，R1/R2/R4/R5）----
    // 本软件默认同时可作服务端与客户端（RoleMode::Dual），两方向各持一套显示
    // 配置、物理隔离在不同 JSON 键下，从根上避免参数互相覆盖。
    let cfg = app.config.borrow();
    let (dual_card, _dual_head, dual_box) = section_card(app, "sec.dual_display");

    // === 服务端（本机推流时）===
    let host_head = Label::new(None);
    {
        let l = host_head.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.host_side")));
    }
    host_head.set_css_classes(&["section-title"]);
    host_head.set_xalign(0.0);
    dual_box.append(&host_head);

    // 服务端分辨率
    let host_res_combo = ComboBoxText::new();
    host_res_combo.append(Some("native"), &tr!("opt.disp.host_res.native"));
    host_res_combo.append(Some("1080p"), "1920 × 1080");
    host_res_combo.append(Some("1440p"), "2560 × 1440");
    host_res_combo.append(Some("4k"), "3840 × 2160");
    let host_res_id = match cfg.host_display.profile.resolution {
        None => "native",
        Some(r) if r.width == 1920 && r.height == 1080 => "1080p",
        Some(r) if r.width == 2560 && r.height == 1440 => "1440p",
        Some(r) if r.width == 3840 && r.height == 2160 => "4k",
        Some(r) => {
            // 自定义分辨率：如实显示，保存时按现有值写回。
            host_res_combo.append(
                Some("custom"),
                &trf!(
                    "res.custom",
                    &[("w", &r.width.to_string()), ("h", &r.height.to_string())]
                ),
            );
            "custom"
        }
    };
    host_res_combo.set_active_id(Some(host_res_id));
    setting_row(&dual_box, "服务端分辨率", &host_res_combo);
    block_scroll_warp(&host_res_combo, &scroll);

    // 服务端帧率
    let host_fps_combo = ComboBoxText::new();
    host_fps_combo.append(Some("native"), &tr!("opt.disp.host_fps.native"));
    for f in [30u32, 60, 90, 120, 144] {
        host_fps_combo.append(Some(&f.to_string()), &format!("{f} fps"));
    }
    let host_fps_id = match cfg.host_display.profile.fps {
        None => "native".to_string(),
        Some(f) => f.to_string(),
    };
    // set_active_id 对不存在的 id 是 no-op（返回 ()）。自定义帧率值先补选项
    // 再选中，否则回显会落空。
    if host_fps_combo.active_id().as_deref() != Some(host_fps_id.as_str()) {
        host_fps_combo.append(
            Some(&host_fps_id),
            &trf!("fps.custom", &[("v", &host_fps_id.to_string())]),
        );
        host_fps_combo.set_active_id(Some(&host_fps_id));
    }
    setting_row(&dual_box, "服务端帧率", &host_fps_combo);
    block_scroll_warp(&host_fps_combo, &scroll);

    // 服务端 HDR
    let host_hdr_combo = ComboBoxText::new();
    host_hdr_combo.append(Some("auto"), &tr!("opt.disp.host_hdr.auto"));
    host_hdr_combo.append(Some("sdr"), &tr!("opt.disp.host_hdr.sdr"));
    host_hdr_combo.append(Some("hdr"), &tr!("opt.disp.host_hdr.hdr"));
    host_hdr_combo.set_active_id(Some(match cfg.host_display.profile.hdr {
        hermitix_core::HdrMode::Auto => "auto",
        hermitix_core::HdrMode::Sdr => "sdr",
        hermitix_core::HdrMode::Hdr => "hdr",
    }));
    setting_row(&dual_box, "服务端 HDR", &host_hdr_combo);
    block_scroll_warp(&host_hdr_combo, &scroll);

    // 服务端关屏
    let host_blank_check = CheckButton::new();
    {
        let c = host_blank_check.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.blank_monitor"))));
    }
    host_blank_check.set_active(cfg.host_display.blank_screen);
    dual_box.append(&host_blank_check);
    // 关屏不是无条件可用：采集源须为虚拟显示器，且不能与「保持屏幕常亮」同开。
    // 勾选时即时告知原因，而不是等会话开始了才在日志里发现没生效。
    {
        let vdd_ok = crate::vdd_channel::VddChannel::probe().is_some();
        let keep_awake_on = app.config.borrow().keep_display_awake;
        let mut blank_hint_text = String::new();
        if host_blank_check.is_active() {
            if let hermitix_capture::power::BlankScreenVerdict::Rejected(reason) =
                hermitix_capture::power::blank_screen_allowed(vdd_ok, keep_awake_on)
            {
                blank_hint_text = reason;
            }
        }
        let blank_hint = Label::new(None);
        blank_hint.set_xalign(0.0);
        blank_hint.set_wrap(true);
        let idle_text = "仅在采集源为虚拟显示器（VDD）时可用；与「保持屏幕常亮」互斥";
        if blank_hint_text.is_empty() {
            blank_hint.set_css_classes(&["muted"]);
            blank_hint.set_text(idle_text);
        } else {
            blank_hint.set_css_classes(&["error-text"]);
            blank_hint.set_text(&blank_hint_text);
        }
        dual_box.append(&blank_hint);
        // 勾选状态变化时重算提示（用户在现场就能看到冲突，不必先保存再试）。
        let hint_ref = blank_hint.clone();
        let app_ref = app.clone();
        host_blank_check.connect_toggled(move |c| {
            if !c.is_active() {
                hint_ref.set_css_classes(&["muted"]);
                hint_ref.set_text(idle_text);
                return;
            }
            let vdd = crate::vdd_channel::VddChannel::probe().is_some();
            let awake = app_ref.config.borrow().keep_display_awake;
            match hermitix_capture::power::blank_screen_allowed(vdd, awake) {
                hermitix_capture::power::BlankScreenVerdict::Allowed => {
                    hint_ref.set_css_classes(&["muted"]);
                    // v0.20.0：条件满足≠没有副作用。VDD 以克隆拓扑镜像物理屏时，
                    // 关掉物理屏会让远程客户端一起黑（实测依据见交接文档 §27.5）。
                    // 如实告知，不把「能关」包装成「关了没事」。
                    hint_ref.set_text(
                        "已满足关屏条件（采集源为虚拟显示器）。注意：若 VDD 以克隆拓扑镜像物理屏，关屏会让远程画面一起变黑——锁屏期间尤其明显。"
                    );
                }
                hermitix_capture::power::BlankScreenVerdict::Rejected(reason) => {
                    hint_ref.set_css_classes(&["error-text"]);
                    hint_ref.set_text(&reason);
                }
            }
        });
    }

    // === 客户端（本机观看时）===
    let client_head = Label::new(None);
    {
        let l = client_head.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.client_side")));
    }
    client_head.set_css_classes(&["section-title"]);
    client_head.set_xalign(0.0);
    dual_box.append(&client_head);

    let client_res_combo = ComboBoxText::new();
    client_res_combo.append(Some("native"), &tr!("opt.disp.client_res.native"));
    client_res_combo.append(Some("1080p"), "1920 × 1080");
    client_res_combo.append(Some("1440p"), "2560 × 1440");
    client_res_combo.append(Some("4k"), "3840 × 2160");
    let client_res_id = match cfg.client_display.profile.resolution {
        None => "native",
        Some(r) if r.width == 1920 && r.height == 1080 => "1080p",
        Some(r) if r.width == 2560 && r.height == 1440 => "1440p",
        Some(r) if r.width == 3840 && r.height == 2160 => "4k",
        Some(r) => {
            client_res_combo.append(
                Some("custom"),
                &trf!(
                    "res.custom",
                    &[("w", &r.width.to_string()), ("h", &r.height.to_string())]
                ),
            );
            "custom"
        }
    };
    client_res_combo.set_active_id(Some(client_res_id));
    setting_row(&dual_box, "客户端分辨率", &client_res_combo);
    block_scroll_warp(&client_res_combo, &scroll);

    let client_fps_combo = ComboBoxText::new();
    client_fps_combo.append(Some("native"), &tr!("opt.disp.client_fps.native"));
    for f in [30u32, 60, 90, 120, 144] {
        client_fps_combo.append(Some(&f.to_string()), &format!("{f} fps"));
    }
    let client_fps_id = match cfg.client_display.profile.fps {
        None => "native".to_string(),
        Some(f) => f.to_string(),
    };
    if client_fps_combo.active_id().as_deref() != Some(client_fps_id.as_str()) {
        client_fps_combo.append(
            Some(&client_fps_id),
            &trf!("fps.custom", &[("v", &client_fps_id.to_string())]),
        );
        client_fps_combo.set_active_id(Some(&client_fps_id));
    }
    setting_row(&dual_box, "客户端帧率", &client_fps_combo);
    block_scroll_warp(&client_fps_combo, &scroll);

    let client_hdr_combo = ComboBoxText::new();
    client_hdr_combo.append(Some("auto"), &tr!("opt.disp.client_hdr.auto"));
    client_hdr_combo.append(Some("sdr"), &tr!("opt.disp.client_hdr.sdr"));
    client_hdr_combo.append(Some("hdr"), &tr!("opt.disp.client_hdr.hdr"));
    client_hdr_combo.set_active_id(Some(match cfg.client_display.profile.hdr {
        hermitix_core::HdrMode::Auto => "auto",
        hermitix_core::HdrMode::Sdr => "sdr",
        hermitix_core::HdrMode::Hdr => "hdr",
    }));
    setting_row(&dual_box, "客户端 HDR", &client_hdr_combo);
    block_scroll_warp(&client_hdr_combo, &scroll);

    // 客户端屏幕选择（可多选是本侧独有能力；服务端恒单屏）。
    let client_screens_combo = ComboBoxText::new();
    client_screens_combo.append(Some("primary"), &tr!("opt.disp.client_screens.primary"));
    client_screens_combo.append(Some("multi0"), &tr!("opt.disp.client_screens.multi0"));
    client_screens_combo.append(Some("multi01"), &tr!("opt.disp.client_screens.multi01"));
    client_screens_combo.append(Some("all"), &tr!("opt.disp.client_screens.all"));
    // 先按当前值补出对应选项，再选中——自定义值（任意索引组合）也要能正确回显。
    let (screens_id, screens_add): (String, Option<(String, String)>) =
        match &cfg.client_display.profile.screens {
            hermitix_core::ScreenSelection::Primary => ("primary".to_string(), None),
            hermitix_core::ScreenSelection::Single(i) => (
                format!("single{i}"),
                Some((
                    trf!("screen.single_id", &[("i", &i.to_string())]),
                    trf!("screen.single", &[("i", &i.to_string())]),
                )),
            ),
            hermitix_core::ScreenSelection::Multiple(v) => {
                let id = format!(
                    "multi{}",
                    v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("")
                );
                (
                    id.clone(),
                    Some((id, cfg.client_display.profile.screens.label())),
                )
            }
            hermitix_core::ScreenSelection::All => ("all".to_string(), None),
        };
    if let Some((id, label)) = screens_add {
        client_screens_combo.append(Some(&id), &label);
    }
    client_screens_combo.set_active_id(Some(&screens_id));
    setting_row(&dual_box, "客户端显示屏幕", &client_screens_combo);
    block_scroll_warp(&client_screens_combo, &scroll);
    // 客户端窗口模式（设计 §4.3，v0.44.0 补齐）。
    // 缺它时用户只能手动最大化/Alt+Enter——「设计有、实现零命中」的缺口。
    let client_window_combo = ComboBoxText::new();
    client_window_combo.append(Some("window"), &tr!("opt.disp.client_window.window"));
    client_window_combo.append(
        Some("borderless"),
        &tr!("opt.disp.client_window.borderless"),
    );
    client_window_combo.append(
        Some("fullscreen"),
        &tr!("opt.disp.client_window.fullscreen"),
    );
    client_window_combo.set_active_id(Some(match cfg.client_display.window_mode {
        hermitix_core::WindowMode::Fullscreen => "fullscreen",
        hermitix_core::WindowMode::Borderless => "borderless",
        hermitix_core::WindowMode::Window => "window",
    }));
    setting_row(&dual_box, "客户端窗口模式", &client_window_combo);
    block_scroll_warp(&client_window_combo, &scroll);
    // v0.34.0 多屏降级的如实告知（消除静默失败）。
    //
    // 现实：`resolve_capture_monitor` 把 Multiple/All 收敛成第一个有效索引，
    // 主机侧只认单块屏（SetCaptureMonitor 带一个 index）。所以用户选「多屏」
    // 时看到的是第一块，**不是**两块拼接。这是方案文档 §4.5 明示的分期决策，
    // 但此前 UI 一个字都不提——用户以为选了两块，实际只看到一块。
    //
    // 「能选但不能兑现」与「没这个选项」是两回事：前者必须说清楚，
    // 否则就是静默失败。
    let screens_hint = Label::new(None);
    screens_hint.set_xalign(0.0);
    screens_hint.set_wrap(true);
    screens_hint.set_css_classes(&["muted"]);
    {
        let text = match &cfg.client_display.profile.screens {
            hermitix_core::ScreenSelection::Multiple(_) |
            hermitix_core::ScreenSelection::All => {
                "当前为多屏选择：受分期实现限制，实际只推流所选的第一块屏幕，其余屏幕不会出现在画面里。"
            }
            _ => "选择客户端希望观看的主机屏幕。多屏并行推流为后续分期能力。",
        };
        screens_hint.set_text(text);
    }
    dual_box.append(&screens_hint);
    // 联动：用户当场改下拉框时，提示必须跟着变——否则只反映打开页面时的旧值。
    {
        let hint_ref = screens_hint.clone();
        client_screens_combo.connect_changed(move |c| {
            let text = match c.active_id().as_deref() {
                Some(id) if id.starts_with("multi") || id == "all" => {
                    "当前为多屏选择：受分期实现限制，实际只推流所选的第一块屏幕，其余屏幕不会出现在画面里。"
                }
                _ => "选择客户端希望观看的主机屏幕。多屏并行推流为后续分期能力。",
            };
            hint_ref.set_text(text);
        });
    }

    // R-22：本节采集闭包（双端显示配置：分辨率/帧率/HDR/关屏/屏幕选择/窗口模式）。
    collectors.push(std::boxed::Box::new({
        let host_res_combo = host_res_combo.clone();
        let host_fps_combo = host_fps_combo.clone();
        let host_hdr_combo = host_hdr_combo.clone();
        let host_blank_check = host_blank_check.clone();
        let client_res_combo = client_res_combo.clone();
        let client_fps_combo = client_fps_combo.clone();
        let client_hdr_combo = client_hdr_combo.clone();
        let client_screens_combo = client_screens_combo.clone();
        let client_window_combo = client_window_combo.clone();
        move |cfg: &mut Config| {
            cfg.host_display.profile.resolution = match host_res_combo.active_id().as_deref() {
                Some("native") | None => None,
                Some("1080p") => Some(hermitix_core::Resolution::new(1920, 1080)),
                Some("1440p") => Some(hermitix_core::Resolution::new(2560, 1440)),
                Some("4k") => Some(hermitix_core::Resolution::new(3840, 2160)),
                // 自定义档：保留原值（下拉只用于展示既有自定义值）。
                Some(_) => cfg.host_display.profile.resolution,
            };
            cfg.host_display.profile.fps = match host_fps_combo.active_id().as_deref() {
                Some("native") | None => None,
                Some(v) => v.parse::<u32>().ok(),
            };
            cfg.host_display.profile.hdr = match host_hdr_combo.active_id().as_deref() {
                Some("sdr") => hermitix_core::HdrMode::Sdr,
                Some("hdr") => hermitix_core::HdrMode::Hdr,
                _ => hermitix_core::HdrMode::Auto,
            };
            cfg.host_display.blank_screen = host_blank_check.is_active();
            cfg.client_display.profile.resolution = match client_res_combo.active_id().as_deref() {
                Some("native") | None => None,
                Some("1080p") => Some(hermitix_core::Resolution::new(1920, 1080)),
                Some("1440p") => Some(hermitix_core::Resolution::new(2560, 1440)),
                Some("4k") => Some(hermitix_core::Resolution::new(3840, 2160)),
                Some(_) => cfg.client_display.profile.resolution,
            };
            cfg.client_display.profile.fps = match client_fps_combo.active_id().as_deref() {
                Some("native") | None => None,
                Some(v) => v.parse::<u32>().ok(),
            };
            cfg.client_display.profile.hdr = match client_hdr_combo.active_id().as_deref() {
                Some("sdr") => hermitix_core::HdrMode::Sdr,
                Some("hdr") => hermitix_core::HdrMode::Hdr,
                _ => hermitix_core::HdrMode::Auto,
            };
            cfg.client_display.profile.screens = match client_screens_combo.active_id().as_deref() {
                Some("primary") | None => hermitix_core::ScreenSelection::Primary,
                Some("all") => hermitix_core::ScreenSelection::All,
                Some("single0") => hermitix_core::ScreenSelection::Single(0),
                Some("multi01") => hermitix_core::ScreenSelection::Multiple(vec![0, 1]),
                Some(_) => cfg.client_display.profile.screens.clone(),
            };
            cfg.client_display.window_mode = match client_window_combo.active_id().as_deref() {
                Some("fullscreen") => hermitix_core::WindowMode::Fullscreen,
                Some("borderless") => hermitix_core::WindowMode::Borderless,
                _ => hermitix_core::WindowMode::Window,
            };
            Ok(())
        }
    }));

    (dual_card, dual_box)
}
