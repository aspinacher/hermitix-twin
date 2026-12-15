//! 设置页分节：主机推流（视频）（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_video(
    app: &AppRef,
    form: gtk4::Box,
    scroll: gtk4::ScrolledWindow,
    host_pointer: gtk4::Label,
    collectors: &mut Vec<SettingCollector>,
) {
    //      画质/码率/GOP 设置都挂在「自动更新」节下无头排放，归属不清）----
    let cfg = app.config.borrow();
    let (video_card, _video_head, video_box) = section_card(app, "sec.video");
    video_box.append(&host_pointer);

    let name_entry = Entry::new();
    name_entry.set_text(&cfg.device_name);
    setting_row(&video_box, &tr!("lbl.device_name"), &name_entry);

    let backend_combo = ComboBoxText::new();
    backend_combo.append(Some("cpu"), &tr!("opt.video.backend.cpu"));
    backend_combo.append(Some("gpu"), &tr!("opt.video.backend.gpu"));
    backend_combo.set_active_id(Some(match cfg.capture_backend {
        hermitix_core::CaptureBackend::Cpu => "cpu",
        hermitix_core::CaptureBackend::Gpu => "gpu",
    }));
    setting_row(&video_box, &tr!("lbl.capture_backend"), &backend_combo);
    block_scroll_warp(&backend_combo, &scroll);

    // R4（v0.6）：编码器/解码器档位。默认 Auto = v0.5.x 及以前的探测-回退链；
    // 强制档的回落与提示由运行时负责（编码器不可用提示一次并回落 JPEG，
    // JpegSw 档主机固定走 CPU 全软链）。
    let enc_combo = ComboBoxText::new();
    enc_combo.append(Some("auto"), &tr!("opt.video.enc.auto"));
    enc_combo.append(Some("h264hw"), &tr!("opt.video.enc.h264hw"));
    enc_combo.append(Some("jpegsw"), &tr!("opt.video.enc.jpegsw"));
    enc_combo.set_active_id(Some(match cfg.video_encoder {
        hermitix_core::VideoEncoderChoice::Auto => "auto",
        hermitix_core::VideoEncoderChoice::H264Hw => "h264hw",
        hermitix_core::VideoEncoderChoice::JpegSw => "jpegsw",
    }));
    setting_row(&video_box, &tr!("lbl.video_encoder"), &enc_combo);
    block_scroll_warp(&enc_combo, &scroll);

    let dec_combo = ComboBoxText::new();
    dec_combo.append(Some("auto"), &tr!("opt.video.dec.auto"));
    dec_combo.append(Some("h264hw"), &tr!("opt.video.dec.h264hw"));
    dec_combo.append(Some("jpeg"), &tr!("opt.video.dec.jpeg"));
    dec_combo.set_active_id(Some(match cfg.video_decoder {
        hermitix_core::VideoDecoderChoice::Auto => "auto",
        hermitix_core::VideoDecoderChoice::H264Hw => "h264hw",
        hermitix_core::VideoDecoderChoice::Jpeg => "jpeg",
    }));
    setting_row(&video_box, &tr!("lbl.video_decoder"), &dec_combo);
    block_scroll_warp(&dec_combo, &scroll);

    // R4：「当前生效编码器」实况——推流中随每秒统计由运行时上报刷新，
    // 与静态的「编码器能力探测」互补；停止共享后回落提示文案。
    app.effective_encoder.set_text(&tr!("status.not_streaming"));
    app.effective_encoder.set_css_classes(&["muted"]);
    app.effective_encoder
        .set_ellipsize(gtk4::pango::EllipsizeMode::End);
    setting_row(
        &video_box,
        &tr!("lbl.effective_encoder"),
        &app.effective_encoder,
    );

    // R1 P1（v0.7）：「HDR 桌面」实况——推流中随每秒统计由运行时每秒重探
    // 上报刷新（探测含编码链现状注记）；停止共享后回落提示文案。
    app.hdr_state.set_text(&tr!("status.not_streaming"));
    app.hdr_state.set_css_classes(&["muted"]);
    app.hdr_state.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    setting_row(&video_box, &tr!("lbl.hdr_desktop"), &app.hdr_state);

    // R6 P1（v0.6）：显示模式——应用内推流语义（不改被控端系统显示拓扑）。
    // 仅电脑屏幕 = 恒推主显示器；仅第二屏 = 推下方「采集显示器」所选屏；
    // 复制（R6 P2 v0.11）= 恒推主屏 + 客户端画面铺满（镜像显示器语义）。
    let mode_combo = ComboBoxText::new();
    mode_combo.append(Some("primary_only"), &tr!("opt.video.mode.primary_only"));
    mode_combo.append(
        Some("secondary_only"),
        &tr!("opt.video.mode.secondary_only"),
    );
    mode_combo.append(Some("mirror"), &tr!("opt.video.mode.mirror"));
    mode_combo.set_active_id(Some(match cfg.screen_mode {
        hermitix_core::ScreenMode::PrimaryOnly => "primary_only",
        hermitix_core::ScreenMode::SecondaryOnly => "secondary_only",
        hermitix_core::ScreenMode::Mirror => "mirror",
    }));
    setting_row(&video_box, &tr!("lbl.display_mode"), &mode_combo);
    block_scroll_warp(&mode_combo, &scroll);

    let monitor_combo = ComboBoxText::new();
    let monitors = monitor_choices();
    if monitors.is_empty() {
        monitor_combo.append(Some("0"), &tr!("opt.video.monitor.0"));
    } else {
        for (position, (index, label)) in monitors.iter().enumerate() {
            monitor_combo.append(Some(&index.to_string()), label);
            if *index == cfg.capture_monitor {
                monitor_combo.set_active(Some(position as u32));
            }
        }
    }
    if monitor_combo.active().is_none() {
        monitor_combo.set_active(Some(0));
    }
    setting_row(&video_box, &tr!("lbl.capture_monitor"), &monitor_combo);
    block_scroll_warp(&monitor_combo, &scroll);

    // 采集来源：窗口（空 = 整屏）。配了就只推标题含该关键字的窗口；
    // 窗口不存在时采集侧落回整屏并告警。
    let win_entry = Entry::new();
    win_entry.set_placeholder_text(Some(&tr!("ph.capture_window")));
    win_entry.set_text(&cfg.capture_window);
    setting_row(&video_box, &tr!("lbl.capture_window"), &win_entry);
    let win_note = Label::new(None);
    {
        let n = win_note.clone();
        app.tr_text(move || n.set_text(&tr!("hint.capture_window")));
    }
    win_note.set_css_classes(&["dim-label"]);
    win_note.set_wrap(true);
    video_box.append(&win_note);

    // R6 P1 联动：仅电脑屏幕 = 恒推主屏，「采集显示器」不生效（禁用防误配）；
    // 仅第二屏 = 由该下拉指定推流源。
    {
        let mode_c = mode_combo.clone();
        let mon_c = monitor_combo.clone();
        mode_combo.connect_changed(move |_| {
            mon_c.set_sensitive(mode_c.active_id().as_deref() == Some("secondary_only"));
        });
        monitor_combo.set_sensitive(mode_combo.active_id().as_deref() == Some("secondary_only"));
    }

    let gpu_combo = ComboBoxText::new();
    let adapters = adapter_choices();
    if adapters.is_empty() {
        gpu_combo.append(Some("0"), &tr!("opt.video.gpu.0"));
    } else {
        // - 疑似虚拟显示驱动（向日葵 IDD 等——DXGI 经它回传纯色）显式标注，
        //   配置项不可信（虚拟嫌疑/无桌面输出/已被移除）时预设主屏所属真实
        //   显卡，退而求其次选首个可信有桌面输出的——后台 start_gpu_pipe
        //   仍会按 gpu_adapter_plan 自动裁决并在状态栏播报，这里只是预设。
        let mut selected: Option<u32> = None;
        for (position, adapter) in adapters.iter().enumerate() {
            let mut label = trf!(
                "opt.video.gpu.label",
                &[
                    ("idx", &adapter.index.to_string()),
                    ("name", &adapter.name),
                    ("mb", &(adapter.vram_bytes / 1024 / 1024).to_string())
                ]
            );
            if adapter.primary && adapter.has_desktop_output {
                label.push_str(&tr!("opt.video.gpu.primary"));
            }
            if adapter.virtual_suspect {
                label.push_str(&tr!("opt.video.gpu.virtual_suspect"));
            } else if !adapter.has_desktop_output {
                label.push_str(&tr!("opt.video.gpu.no_output"));
            } else if adapter.vram_bytes == 0 {
                label.push_str(&tr!("opt.video.gpu.vram0"));
            }
            gpu_combo.append(Some(&adapter.index.to_string()), &label);
            // 配置项可信（有桌面输出且非虚拟嫌疑）才作为预设；否则让位。
            if adapter.index == cfg.gpu_adapter
                && adapter.has_desktop_output
                && !adapter.virtual_suspect
                && selected.is_none()
            {
                selected = Some(position as u32);
            }
        }
        if selected.is_none() {
            selected = adapters
                .iter()
                .position(|a| a.primary && a.has_desktop_output && !a.virtual_suspect)
                .or_else(|| {
                    adapters
                        .iter()
                        .position(|a| a.has_desktop_output && !a.virtual_suspect)
                })
                .or_else(|| adapters.iter().position(|a| a.has_desktop_output))
                .map(|p| p as u32);
        }
        if let Some(position) = selected {
            gpu_combo.set_active(Some(position));
        }
    }
    if gpu_combo.active().is_none() {
        gpu_combo.set_active(Some(0));
    }
    setting_row(&video_box, &tr!("lbl.gpu_backend"), &gpu_combo);
    block_scroll_warp(&gpu_combo, &scroll);
    gpu_combo.set_sensitive(cfg.capture_backend == hermitix_core::CaptureBackend::Gpu);
    {
        let gpu_combo = gpu_combo.clone();
        backend_combo.connect_changed(move |combo| {
            gpu_combo.set_sensitive(combo.active_id().as_deref() == Some("gpu"));
        });
    }

    // 降采样，是糊画面主因）；低带宽用户仍可显式选 1280 等比缩放档。
    let resolution_combo = ComboBoxText::new();
    for (id, label) in [
        ("native", tr!("opt.video.resolution.native").as_str()),
        ("720p", "1280 × 720"),
        ("1080p", "1920 × 1080"),
        ("1440p", "2560 × 1440"),
        ("scaled", tr!("opt.video.resolution.scaled").as_str()),
        ("custom", tr!("opt.video.resolution.custom").as_str()),
    ] {
        resolution_combo.append(Some(id), label);
    }
    let known_resolution = match (cfg.stream_width, cfg.stream_height) {
        (1280, 0) => Some("scaled"),
        (1280, 720) => Some("720p"),
        (1920, 1080) => Some("1080p"),
        (2560, 1440) => Some("1440p"),
        (0, 0) => Some("native"),
        _ => None,
    };
    resolution_combo.set_active_id(known_resolution.or(Some("custom")));
    let custom_resolution = Box::new(Orientation::Horizontal, 8);
    let width_entry = Entry::new();
    width_entry.set_placeholder_text(None);
    {
        let w = width_entry.clone();
        app.tr_text(move || w.set_placeholder_text(Some(&tr!("ph.res_w"))));
    }
    width_entry.set_text(&cfg.stream_width.to_string());
    let height_entry = Entry::new();
    height_entry.set_placeholder_text(None);
    {
        let w = height_entry.clone();
        app.tr_text(move || w.set_placeholder_text(Some(&tr!("ph.res_h"))));
    }
    height_entry.set_text(&cfg.stream_height.to_string());
    custom_resolution.append(&width_entry);
    custom_resolution.append(&gtk4::Label::new(Some("×")));
    custom_resolution.append(&height_entry);
    setting_row(&video_box, &tr!("lbl.custom_wh"), &custom_resolution);
    custom_resolution.set_visible(known_resolution.is_none());
    {
        let custom_resolution = custom_resolution.clone();
        resolution_combo.connect_changed(move |combo| {
            custom_resolution.set_visible(combo.active_id().as_deref() == Some("custom"));
        });
    }
    setting_row(&video_box, &tr!("lbl.output_resolution"), &resolution_combo);
    block_scroll_warp(&resolution_combo, &scroll);
    let res_hint = Label::new(None);
    res_hint.set_xalign(0.0);
    res_hint.set_wrap(true);
    res_hint.set_max_width_chars(52);
    res_hint.set_css_classes(&["muted"]);
    let monitors_native: Vec<(u32, u32)> = hermitix_capture::enumerate_monitors()
        .unwrap_or_default()
        .into_iter()
        .map(|m| (m.width, m.height))
        .collect();
    let refresh_res_hint = {
        let res_hint = res_hint.clone();
        let width_entry = width_entry.clone();
        let height_entry = height_entry.clone();
        let resolution_combo = resolution_combo.clone();
        let monitors_native = monitors_native.clone();
        Rc::new(move || {
            let (w, h) = resolution_for_combo(
                resolution_combo.active_id().as_deref(),
                width_entry.text().as_str(),
                height_entry.text().as_str(),
            );
            res_hint.set_text(&resolution_advisory(w, h, &monitors_native).unwrap_or_default());
        })
    };
    refresh_res_hint();
    {
        let refresh = refresh_res_hint.clone();
        resolution_combo.connect_changed(move |_| refresh());
    }
    {
        let refresh = refresh_res_hint.clone();
        width_entry.connect_changed(move |_| refresh());
    }
    {
        let refresh = refresh_res_hint;
        height_entry.connect_changed(move |_| refresh());
    }
    video_box.append(&res_hint);

    let fps_combo = ComboBoxText::new();
    for (id, label) in [
        ("15", "15 fps"),
        ("20", "20 fps"),
        ("30", tr!("opt.video.fps.30").as_str()),
        ("60", "60 fps"),
        ("120", "120 fps"),
        ("custom", tr!("opt.video.fps.custom").as_str()),
    ] {
        fps_combo.append(Some(id), label);
    }
    fps_combo.set_active_id(Some(match cfg.fps {
        15 => "15",
        20 => "20",
        30 => "30",
        60 => "60",
        120 => "120",
        _ => "custom",
    }));
    setting_row(&video_box, &tr!("lbl.target_fps"), &fps_combo);
    block_scroll_warp(&fps_combo, &scroll);
    let fps_entry = Entry::new();
    fps_entry.set_placeholder_text(Some("1–240"));
    fps_entry.set_text(&cfg.fps.to_string());
    setting_row(&video_box, &tr!("lbl.custom_fps"), &fps_entry);
    fps_entry.set_visible(fps_combo.active_id().as_deref() == Some("custom"));
    {
        let fps_entry = fps_entry.clone();
        fps_combo.connect_changed(move |combo| {
            fps_entry.set_visible(combo.active_id().as_deref() == Some("custom"));
        });
    }

    let quality_scale = Scale::with_range(Orientation::Horizontal, 1.0, 100.0, 1.0);
    quality_scale.set_value(cfg.jpeg_quality.clamp(1, 100) as f64);
    quality_scale.set_draw_value(true);
    setting_row(&video_box, &tr!("lbl.quality"), &quality_scale);
    block_scroll_warp(&quality_scale, &scroll);

    let bitrate_combo = ComboBoxText::new();
    for (id, label) in [
        ("0", tr!("opt.video.bitrate.0").as_str()),
        ("2000", "2 Mbps"),
        ("5000", "5 Mbps"),
        ("10000", "10 Mbps"),
        ("20000", "20 Mbps"),
        ("custom", tr!("opt.video.bitrate.custom").as_str()),
    ] {
        bitrate_combo.append(Some(id), label);
    }
    bitrate_combo.set_active_id(Some(match cfg.bitrate_kbps {
        0 => "0",
        2000 => "2000",
        5000 => "5000",
        10000 => "10000",
        20000 => "20000",
        _ => "custom",
    }));
    setting_row(&video_box, &tr!("lbl.h264_bitrate"), &bitrate_combo);
    block_scroll_warp(&bitrate_combo, &scroll);
    let bitrate_entry = Entry::new();
    bitrate_entry.set_placeholder_text(Some("500–100000 kbps"));
    bitrate_entry.set_text(&cfg.bitrate_kbps.to_string());
    setting_row(&video_box, &tr!("lbl.custom_bitrate"), &bitrate_entry);
    bitrate_entry.set_visible(bitrate_combo.active_id().as_deref() == Some("custom"));
    {
        let bitrate_entry = bitrate_entry.clone();
        bitrate_combo.connect_changed(move |combo| {
            bitrate_entry.set_visible(combo.active_id().as_deref() == Some("custom"));
        });
    }

    // 约 1 秒 GOP 在局域网丢包极少场景下是码率与劣化时长的平衡点。
    let keyframe_combo = ComboBoxText::new();
    for (id, label) in [
        ("0", tr!("opt.video.keyframe.0").as_str()),
        ("1", tr!("opt.video.keyframe.1").as_str()),
        ("2", tr!("opt.video.keyframe.2").as_str()),
        ("3", tr!("opt.video.keyframe.3").as_str()),
    ] {
        keyframe_combo.append(Some(id), label);
    }
    keyframe_combo.set_active_id(Some(match cfg.keyframe_secs {
        0 => "0",
        1 => "1",
        2 => "2",
        3 => "3",
        _ => "1",
    }));
    keyframe_combo.set_tooltip_text(Some(&tr!("tip.keyframe_interval")));
    setting_row(&video_box, &tr!("lbl.keyframe_interval"), &keyframe_combo);
    block_scroll_warp(&keyframe_combo, &scroll);

    // 推流端音频：与「播放音频」同一开关（主机是否把本机声音一并推流）。
    let audio_check = CheckButton::new();
    {
        let c = audio_check.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.play_audio"))));
    }
    audio_check.set_active(cfg.audio_enabled);
    video_box.append(&audio_check);

    form.append(&video_card);

    collectors.push(std::boxed::Box::new({
        let resolution_combo = resolution_combo.clone();
        let width_entry = width_entry.clone();
        let height_entry = height_entry.clone();
        let fps_combo = fps_combo.clone();
        let fps_entry = fps_entry.clone();
        let bitrate_combo = bitrate_combo.clone();
        let bitrate_entry = bitrate_entry.clone();
        let keyframe_combo = keyframe_combo.clone();
        let quality_scale = quality_scale.clone();
        let backend_combo = backend_combo.clone();
        let enc_combo = enc_combo.clone();
        let dec_combo = dec_combo.clone();
        let mode_combo = mode_combo.clone();
        let monitor_combo = monitor_combo.clone();
        let gpu_combo = gpu_combo.clone();
        let audio_check = audio_check.clone();
        let name_entry = name_entry.clone();
        move |cfg: &mut Config| {
            let (stream_width, stream_height) = match resolution_combo.active_id().as_deref() {
                Some("scaled") => (1280, 0),
                Some("720p") => (1280, 720),
                Some("1080p") => (1920, 1080),
                Some("1440p") => (2560, 1440),
                Some("native") => (0, 0),
                Some("custom") => (
                    parse_bounded_number(
                        &width_entry.text(),
                        &tr!("opt.video.resolution.custom_width"),
                        2,
                        7680,
                    )?,
                    parse_bounded_number(
                        &height_entry.text(),
                        &tr!("opt.video.resolution.custom_height"),
                        2,
                        4320,
                    )?,
                ),
                _ => return Err(tr!("val.need_res")),
            };
            let fps = match fps_combo.active_id().as_deref() {
                Some("custom") => {
                    parse_bounded_number(&fps_entry.text(), &tr!("opt.video.fps.custom"), 1, 240)?
                }
                Some(value) => value.parse::<u32>().map_err(|_| tr!("val.fps_invalid"))?,
                None => return Err(tr!("val.need_fps")),
            };
            let bitrate_kbps = match bitrate_combo.active_id().as_deref() {
                Some("custom") => parse_bounded_number(
                    &bitrate_entry.text(),
                    &tr!("opt.video.bitrate.custom"),
                    500,
                    100000,
                )?,
                Some(value) => value
                    .parse::<u32>()
                    .map_err(|_| tr!("val.bitrate_invalid"))?,
                None => return Err(tr!("val.need_bitrate")),
            };
            let keyframe_secs = match keyframe_combo.active_id().as_deref() {
                Some(value) => value
                    .parse::<u32>()
                    .map_err(|_| tr!("val.keyframe_invalid"))?,
                None => return Err(tr!("val.need_keyframe")),
            };
            let gpu_adapter = gpu_combo
                .active_id()
                .and_then(|id| id.parse::<u32>().ok())
                .unwrap_or(0);
            let capture_monitor = monitor_combo
                .active_id()
                .and_then(|id| id.parse::<u32>().ok())
                .unwrap_or(0);
            let capture_backend = match backend_combo.active_id().as_deref() {
                Some("gpu") => hermitix_core::CaptureBackend::Gpu,
                _ => hermitix_core::CaptureBackend::Cpu,
            };
            let video_encoder = match enc_combo.active_id().as_deref() {
                Some("h264hw") => hermitix_core::VideoEncoderChoice::H264Hw,
                Some("jpegsw") => hermitix_core::VideoEncoderChoice::JpegSw,
                _ => hermitix_core::VideoEncoderChoice::Auto,
            };
            let video_decoder = match dec_combo.active_id().as_deref() {
                Some("h264hw") => hermitix_core::VideoDecoderChoice::H264Hw,
                Some("jpeg") => hermitix_core::VideoDecoderChoice::Jpeg,
                _ => hermitix_core::VideoDecoderChoice::Auto,
            };
            let screen_mode = match mode_combo.active_id().as_deref() {
                Some("secondary_only") => hermitix_core::ScreenMode::SecondaryOnly,
                Some("mirror") => hermitix_core::ScreenMode::Mirror,
                _ => hermitix_core::ScreenMode::PrimaryOnly,
            };
            cfg.device_name = name_entry.text().trim().to_string();
            if cfg.device_name.is_empty() {
                cfg.device_name = format!("hermitix-{}", std::process::id());
            }
            cfg.capture_backend = capture_backend;
            cfg.video_encoder = video_encoder;
            cfg.video_decoder = video_decoder;
            cfg.screen_mode = screen_mode;
            cfg.gpu_adapter = gpu_adapter;
            cfg.capture_monitor = capture_monitor;
            cfg.capture_window = win_entry.text().trim().to_string();
            cfg.stream_width = stream_width;
            cfg.stream_height = stream_height;
            cfg.fps = fps;
            cfg.jpeg_quality = quality_scale.value().round() as u8;
            cfg.bitrate_kbps = bitrate_kbps;
            cfg.keyframe_secs = keyframe_secs;
            cfg.audio_enabled = audio_check.is_active();
            Ok(())
        }
    }));
}
