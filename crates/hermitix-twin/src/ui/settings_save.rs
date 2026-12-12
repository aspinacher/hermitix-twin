//! 设置页分节：保存（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_save(
    app: &AppRef,
    save: gtk4::Button,
    error_label: gtk4::Label,
    collectors: Vec<SettingCollector>,
) {
    // ---- 保存（页面态：取消已无意义，直接保存并即时反馈）----
    {
        let app = app.clone();
        let err = error_label.clone();
        let save_btn = save.clone();
        let save_for_feedback = save_btn.clone();
        save_btn.connect_clicked(move |_| {
            let result = (|| -> Result<(), String> {
                // R-22：先在**暂存副本**上跑各节采集闭包——任一节校验失败就不动
                // 真实配置（保持「先全部校验、再落盘」语义）；同时消除旧实现里
                // 「外层 borrow_mut 仍存活又 borrow_mut」的 RefCell 双重借用 panic。
                let mut staged = (*app.config.borrow()).clone();
                collect_into_staged(&collectors, &mut staged)?;
                {
                    let mut cfg = app.config.borrow_mut();
                    *cfg = staged;
                    // R3：保存前同步双端耦合参数（方向取 Host：主机是编码方）。
                    let sync_note = cfg
                        .sync_display_profiles(hermitix_core::SyncSource::Host)
                        .summary();
                    cfg.save()
                        .map_err(|e| trf!("err.save_config", &[("e", &e.to_string())]))?;
                    drop(cfg);
                    if !sync_note.is_empty() {
                        logsink::push_ui(LogLevel::Info, &sync_note);
                    }
                }
                // R4：端口模式只在**下次** start_host 生效，不打断在跑的会话。
                // set_port_mode 需 &mut self，故单独 borrow_mut。
                let port_mode_now = app.config.borrow().port_mode;
                if let Some(runtime) = app.runtime.borrow_mut().as_mut() {
                    runtime.set_port_mode(port_mode_now);
                    // 回读确认（getter 的真实用途）：设置与 runtime 不一致时
                    // 立刻说出来，不让用户以为改掉了。
                    let effective = runtime.port_mode();
                    if effective != port_mode_now {
                        logsink::push_ui(
                            LogLevel::Warn,
                            "端口模式设置未生效（runtime 与配置不一致），下次启动共享时生效",
                        );
                    }
                }
                let video = VideoSettings::from(&*app.config.borrow());
                if let Some(runtime) = app.runtime.borrow().as_ref() {
                    runtime.set_video_settings(video);
                    runtime.set_audio_jitter_ms(app.config.borrow().jitter_ms);
                }
                // 托盘形态按新开关即时启停（关托盘时顺带把隐藏的窗口放回可见）。
                app.reconfigure_tray();
                logsink::push_ui(LogLevel::Info, "设置已保存（活动会话内热生效）");
                app.client_audio
                    .set_active(app.config.borrow().audio_enabled);
                // 周期改动即时生效（停旧线程起新线程）。
                app.spawn_update_thread();
                // 勾选自动下载（或 auto_apply，其隐含自动下载）且已知有新版本：立即触发下载。
                let known_newer = app
                    .latest_known
                    .borrow()
                    .as_deref()
                    .map(|v| updater::version_newer(v, env!("CARGO_PKG_VERSION")))
                    .unwrap_or(false);
                {
                    let cfg = app.config.borrow();
                    if (cfg.auto_download || cfg.auto_apply)
                        && known_newer
                        && !app.update_busy.load(Ordering::SeqCst)
                    {
                        drop(cfg);
                        app.download_update_now();
                    }
                }
                Ok(())
            })();
            if let Err(message) = result {
                err.set_text(&message);
                return;
            }
            err.set_text("");
            // 页面态保存反馈：按钮文案亮「已保存」并停留数秒再还原。
            // R-157 ✓：1s → 4s（与安装引导完成反馈同口径 ✓ ra_panel.rs 的 4s ✓）
            // —— 旧 1s 太短 ✗ 用户视线在别处就错过 ✗「以为没保存」✗
            // （同类成功确认时长差 4 倍 ✗ 口径不一致 ✓ 本轮统一 ✓）✓。
            save_for_feedback.set_sensitive(false);
            save_for_feedback.set_label(&tr!("btn.saved"));
            let btn_back = save_for_feedback.clone();
            // R-164 ✓：世代号防连点保存时旧计时器提前还原按钮 ✗
            let serial = app.feedback_serial.get().wrapping_add(1);
            app.feedback_serial.set(serial);
            let app_ser = app.clone();
            glib::timeout_add_seconds_local(4, move || {
                if app_ser.feedback_serial.get() != serial {
                    return glib::ControlFlow::Break;
                }
                btn_back.set_sensitive(true);
                btn_back.set_label(&tr!("btn.save_apply"));
                glib::ControlFlow::Break
            });
        });
    }
}
