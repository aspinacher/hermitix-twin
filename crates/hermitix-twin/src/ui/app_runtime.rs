use super::*;
use crate::{tr, trf};
impl App {
    // ---- 系统托盘（关闭按钮最小化到通知区域）----

    /// 当前托盘是否可用（已启动；启动失败=None 时关闭按钮退化为任务栏最小化）。
    pub(crate) fn tray_active(&self) -> bool {
        self.tray.borrow().is_some()
    }

    /// 请求托盘线程拆除图标并退出（幂等；真正退出与设置关闭托盘时调用）。
    pub(crate) fn shutdown_tray(&self) {
        if let Some(h) = self.tray.borrow_mut().take() {
            h.shutdown();
        }
    }

    /// 按当前配置启停托盘（build 启动时与设置页保存后调用）。
    /// tx 来自 app.tx（主线程消息泵入站通道），托盘事件经它回到 UI。
    pub(crate) fn reconfigure_tray(&self) {
        let (minimize_on_close, to_tray) = {
            let cfg = self.config.borrow();
            (cfg.minimize_on_close, cfg.minimize_to_tray)
        };
        let tx = self.tx.borrow().clone();
        let Some(tx) = tx else { return };
        let mut tray = self.tray.borrow_mut();
        if minimize_on_close && to_tray {
            if tray.is_none() {
                *tray = TrayHandle::start(tx);
                if tray.is_some() {
                    logsink::push_ui(LogLevel::Info, &tr!("log.tray_on"));
                } else {
                    logsink::push_ui(LogLevel::Warn, &tr!("log.tray_fail"));
                }
            }
        } else if tray.is_some() {
            // take 后显式 shutdown：立即 NIM_DELETE，别等进程退出让 explorer 残留图标。
            if let Some(h) = tray.take() {
                h.shutdown();
            }
            drop(tray);
            // 关闭托盘形态时把窗口放回可见：避免用户停用托盘后找不到窗口。
            self.win.set_visible(true);
            self.win.present();
        }
    }

    /// 从托盘恢复主窗口（托盘线程 → UiMessage::TrayShow → 主线程执行）。
    pub(crate) fn restore_from_tray(&self) {
        self.win.set_visible(true);
        self.win.unminimize();
        self.win.present();
    }

    /// X 关闭的退化分支：托盘不可用（未启用/启动失败）时最小化到任务栏。
    /// 透明化：退化是用户可感知的形态变化，logsink 留一行（循托盘启用提示
    /// 同模式），避免「点了 X 像没反应」的观感；窗口未关闭，随时可恢复。
    pub(crate) fn minimize_to_taskbar_fallback(&self) {
        self.win.minimize();
        logsink::push_ui(
            LogLevel::Warn,
            "托盘不可用，已最小化到任务栏（窗口未关闭，可随时恢复）",
        );
    }

    /// 真正退出应用（菜单「退出」/托盘「退出」共用）：同步落盘 → 停会话 →
    /// 拆托盘 → 退出 GApplication。
    ///
    /// quit 取 GApplication 走 `self.win` 直引用（restore_from_tray 同模式）：
    /// 旧实现经 stack.root() 层级绕行，链中任一步 None 都会让 quit 静默落空
    /// ——托盘已拆而窗口/任务栏按钮残留（「退出后任务栏图标残留」根修）；
    /// 直引用恒可用，且 quit 前后各留一行 tracing 供日后诊断。
    pub(crate) fn exit_app(&self) {
        write_log_panel_height(self);
        write_window_size(self);
        self.stop_session();
        self.shutdown_tray();
        tracing::info!("退出：已落盘/停会话/拆托盘，经窗口直引用取 GApplication");
        match self.win.application() {
            Some(gapp) => {
                gapp.quit();
                tracing::info!("退出：quit 已下发，主循环即将结束");
            }
            None => {
                tracing::warn!("退出：窗口未挂在 GApplication 上，quit 落空——进程滞留");
            }
        }
    }

    // ---- 自动更新（impl App 方法）----

    /// （重）启动周期检查线程：停旧起新；interval_min=0 表示仅手动（线程即退）。
    /// 线程**持续运行**（不再单次轮询后退出）：每 60s 醒一次，到点才真正查
    /// （网络调用不频发，1 分钟档也就是每分钟一次）；停止标志分段响应，
    /// 设置页改周期/改手动即停旧起新、立即生效。auto_download/auto_apply 为
    /// 启动时从 config 取的快照（线程不可跨 Rc 借条）；改设置后保存处理器会
    /// 重建本线程，新值随之生效。
    pub(crate) fn spawn_update_thread(&self) {
        let old = self.update_stop.borrow().clone();
        old.store(true, Ordering::SeqCst);
        let stop = Arc::new(AtomicBool::new(false));
        *self.update_stop.borrow_mut() = stop.clone();

        let interval_min =
            hermitix_core::clamp_update_interval_min(self.config.borrow().update_interval_min);
        if interval_min == 0 {
            return; // 仅手动检查
        }
        let Some(tx) = self.tx.borrow().as_ref().map(|t| t.clone()) else {
            return;
        };
        let busy = self.update_busy.clone();
        let last_check = self.last_check.clone();
        let auto_download = self.config.borrow().auto_download;
        let auto_apply = self.config.borrow().auto_apply;
        std::thread::spawn(move || {
            let period_secs = interval_min as u64 * 60; // 1 分钟档 = 60s
            loop {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                // 到点判定：从未检查/已到期才真正查（周期 1 分钟时每分钟判一次）。
                // busy 占用判定：手动检查/下载在飞时跳过本轮（下一 tick 再判，
                // 最坏晚一个周期）——否则周期线程与手动任务并发跑同一下载文件，
                let now = updater::unix_now();
                let last = last_check.load(Ordering::SeqCst);
                if updater::due_for_check(last, interval_min, now)
                    && !busy.swap(true, Ordering::SeqCst)
                {
                    check_once(&tx, &busy, &last_check, auto_download, auto_apply);
                }
                // 睡满一个周期；60s 分段以便停止标志及时响应。
                let mut slept = 0u64;
                while slept < period_secs {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(60));
                    slept += 60;
                }
            }
        });
    }

    /// 手动触发一次检查（设置页「立即检查更新」按钮）。
    pub(crate) fn check_update_now(&self) {
        if self.update_busy.swap(true, Ordering::SeqCst) {
            self.update_status.set_text(&tr!("status.update_busy"));
            return;
        }
        let Some(tx) = self.tx.borrow().as_ref().map(|t| t.clone()) else {
            self.update_busy.store(false, Ordering::SeqCst);
            return;
        };
        let busy = self.update_busy.clone();
        let last_check = self.last_check.clone();
        let auto_download = self.config.borrow().auto_download;
        let auto_apply = self.config.borrow().auto_apply;
        std::thread::spawn(move || {
            check_once(&tx, &busy, &last_check, auto_download, auto_apply);
        });
    }

    /// 手动触发下载（设置页「下载并更新」按钮）；发现新版本且勾选自动下载时由检查线程调用。
    /// busy 已占用则提示，避免与周期检查/另一个下载并发写同一文件。
    pub(crate) fn download_update_now(&self) {
        if self.update_busy.swap(true, Ordering::SeqCst) {
            self.update_status.set_text(&tr!("status.update_busy"));
            return;
        }
        let Some(tx) = self.tx.borrow().as_ref().map(|t| t.clone()) else {
            self.update_busy.store(false, Ordering::SeqCst);
            return;
        };
        let busy = self.update_busy.clone();
        std::thread::spawn(move || {
            download_once(&tx, &busy);
        });
    }

    /// 应用已暂存的更新（设置页「应用并重启」按钮）：拉起 helper 后主动退出，
    /// 由 helper 完成「等待退出 → 备份 → 替换 → 失败回滚 → 重启」（U3）。
    pub(crate) fn apply_update_now(&self) {
        let Some(staging) = self.staged_dir.borrow().clone() else {
            self.update_status
                .set_text(&tr!("status.update_none_staged"));
            return;
        };
        match updater::apply_update(&staging, env!("CARGO_PKG_VERSION")) {
            Ok(()) => {
                updater::log_event("info", "helper spawned; quitting to apply update");
                self.stop_session();
                if let Some(gapp) = self
                    .stack
                    .root()
                    .and_then(|root| root.downcast::<gtk4::Window>().ok())
                    .and_then(|window| window.application())
                {
                    gapp.quit();
                }
            }
            Err(e) => {
                updater::log_event("error", &format!("apply failed: {e}"));
                self.update_status
                    .set_text(&trf!("status.update_failed", &[("e", &e.to_string())]));
            }
        }
    }

    pub(crate) fn handle_message(self: &AppRef, msg: UiMessage, weak_pic: &glib::WeakRef<Picture>) {
        match msg {
            UiMessage::HostClients(clients) => {
                *self.host_clients.borrow_mut() = clients;
                // 连接态变了 → 互信列表的「已连接」标注与重建签名都要更新。
                *self.trusted_sig.borrow_mut() = String::new();
                let devices = self.devices.borrow().clone();
                rebuild_trusted_list(self, &devices);
            }
            UiMessage::Phase(Phase::StreamingHost { client }) => {
                self.session_active.set(true);
                self.sync_session_chip();
                // 日志面板与状态栏同文案：复用既有键，避免重复词条。
                logsink::push_ui(
                    LogLevel::Info,
                    &trf!("status.host_streaming", &[("client", client.as_str())]),
                );
                self.header_status.set_text(&trf!(
                    "status.host_streaming",
                    &[("client", client.as_str())]
                ));
                self.ra_host_status.set_text(&trf!(
                    "status.host_connected",
                    &[("client", client.as_str())]
                ));
                // 本机识别码卡（含配对码/统计）即在远程协助页原地更新。
            }
            UiMessage::Phase(Phase::Watching) => {
                self.session_active.set(true);
                logsink::push_ui(LogLevel::Info, &tr!("log.watch_enter"));
                self.header_status.set_text(&tr!("status.client_watching"));
                self.watch_title.set_text(&tr!("status.watching"));
                self.watch_stats
                    .set_text(&tr!("status.waiting_first_frame"));
                // ②e 两级导航（规范 v2 §3.0 修正契约）：网格流激活时不自动进
                // 流化页——视频页保持隐藏、网格页接管；管线已后台起流（主机
                // 缺采桌面 = startMedia 立即），目录查询挂在此处发起（指令通道
                // 在握手线程注册后必在线；Secured 早于 command_handle 注册）。
                if self.grid_pending.get() {
                    self.show_grid_page();
                    self.query_app_catalog();
                } else {
                    // P10：enter_watch_page 统一承担进页 + overlay 唤起 + 导航选中。
                    self.enter_watch_page();
                    self.apply_window_mode_on_connect();
                }
            }
            UiMessage::Phase(Phase::HostWaiting) => {
                // 客户端断开、主机回到等待态：无真实对端流量，会话标志置假
                self.session_active.set(false);
                self.sync_session_chip();
                logsink::push_ui(LogLevel::Warn, &tr!("log.host_client_left"));
                self.header_status.set_text(&tr!("status.host_waiting"));
                self.ra_host_status
                    .set_text(&tr!("status.host_waiting_next"));
                self.host_stats.set_text("");
                // R4：编码器实况行回落提示（推流中会随统计重新上报）。
                self.effective_encoder
                    .set_text(&tr!("status.not_streaming"));
                // R1 P1：HDR 桌面实况行回落提示（推流中会随统计重新上报）。
                self.hdr_state.set_text(&tr!("status.not_streaming"));
                // 远程协助页本机卡的状态行已同步。
            }
            UiMessage::Phase(Phase::Connecting { .. }) => {
                // 握手在途：尚未建立会话，但同样不该被自动重启打断——置真。
                self.session_active.set(true);
                // 会话已在途：配对卡使命完成（失败时 on_failed 会再开卡重试）。
                self.hide_pair_card();
                self.sync_session_chip();
            }
            UiMessage::Phase(Phase::Reconnecting { target, attempt }) => {
                self.session_active.set(true);
                self.sync_session_chip();
                logsink::push_ui(
                    LogLevel::Warn,
                    &trf!(
                        "st.reconnect",
                        &[("n", &attempt.to_string()), ("t", target.as_str())]
                    ),
                );
                // 断线自动重连：留在观看页，明确告知后台正在重连（不闪回连接页）。
                self.header_status
                    .set_text(&tr!("status.client_reconnecting"));
                self.watch_title.set_text(&tr!("status.watch_reconnecting"));
                self.watch_stats.set_text(&trf!(
                    "status.reconnect_count",
                    &[
                        ("attempt", &attempt.to_string()),
                        ("target", target.as_str())
                    ]
                ));
                self.watch_stats.set_tooltip_text(Some(&trf!(
                    "status.reconnect_tooltip",
                    &[("target", target.as_str())]
                )));
            }
            UiMessage::Pin(p) => {
                // 远程协助本机区同步（主机启动/刷新后的当前生效配对码）。
                self.ra_host_pin.set_text(&p);
                // B1 阶段2b PIN 可选化：空码 = 审批模式——配对码卡两态同步。
                approval_panel::sync_pin_card_mode(self);
            }
            UiMessage::HostState(state) => {
                // 不可用/未知 → 弹 M4-B 引导卡片；可用 → 确保不弹。
                logsink::push_ui(
                    LogLevel::Info,
                    &trf!("st.host_report", &[("r", state.reason())]),
                );
                self.show_guide_card(state);
            }
            UiMessage::HostInputCaps(caps) => {
                // 按键映射 P4 组合工具条预提示：主机 ACK 尾字节回报输入能力位
                // （bit0 = WIN 修饰不可注入）。据此把 Win 系组合置灰——
                // 用户点不到注定被拒的组合，而不是发了再收 Nack toast。
                // OS 级吞键不在此预判（无副作用实测不可行），Nack 兜底不变。
                // 能力位措辞独立成键：外层模板 + 两个分支片段（zh 渲染逐字节不变）。
                let caps_note = if caps & ACK_INPUT_CAP_FLAG_NO_WIN != 0 {
                    tr!("log.caps_no_win")
                } else {
                    tr!("log.caps_ok")
                };
                logsink::push_ui(
                    LogLevel::Info,
                    &trf!("log.input_caps", &[("s", &caps_note)]),
                );
                self.apply_combo_host_caps(caps);
            }
            UiMessage::DisplayReport(report) => {
                // M4-E：显示模式回执（主机执行结论 / 会话建立时的拓扑快照）。
                logsink::push_ui(
                    if report.applied {
                        LogLevel::Info
                    } else {
                        LogLevel::Warn
                    },
                    &format!(
                        "显示模式：{} — {}（对方 {} 台活动显示器）",
                        report.mode.label(),
                        report.detail,
                        report.displays.len()
                    ),
                );
                self.display_current.set(Some(report.mode));
                if self.page.get() == PAGE_WATCH {
                    self.watch_display_combo.set_sensitive(true);
                    self.watch_display_combo
                        .set_active_id(Some(report.mode.label()));
                }
                self.watch_display_status
                    .set_text(&display_status_text(&report));
            }
            UiMessage::MirrorView(mirror) => {
                // R6 P2（v0.11）复制模式：主机 FrameMeta.mirror 驱动。
                // 画面铺满（content_fit=FILL）+ 输入映射同步切铺满算法
                // （渲染矩形与映射假想矩形必须一致，否则鼠标漂移）；
                // 关闭复制模式时还原 CONTAIN（等比留边，存量行为）。
                self.mirror_fill.set(mirror);
                self.watch_picture.set_content_fit(if mirror {
                    gtk4::ContentFit::Fill
                } else {
                    gtk4::ContentFit::Contain
                });
                let mirror_text = if mirror {
                    tr!("status.mirror_on")
                } else {
                    String::new()
                };
                self.mirror_hint.set_text(&mirror_text);
                // 同 app_panel：分支串先落局部变量（E0716 规避）。
                let mirror_note = if mirror {
                    tr!("log.mirror_on")
                } else {
                    tr!("log.mirror_off")
                };
                logsink::push_ui(LogLevel::Info, &mirror_note);
            }
            UiMessage::SecureShot(path) => {
                // 文件不在（抓取失败/未提权）→ 卡片内**如实说明**，不留空白。
                let file = gio::File::for_path(&path);
                if file.query_exists(None::<&gio::Cancellable>) {
                    self.guide_screen.set_file(Some(&file));
                    self.guide_screen.set_visible(true);
                    logsink::push_ui(LogLevel::Info, &tr!("log.secure_shot"));
                } else {
                    self.set_secure_status(&tr!("status.secure_unavailable"));
                }
            }
            UiMessage::HostCommandReport(report) => {
                // ②e：网格回执路由——网格流激活时按 payload 形状分流（数组 =
                // ②b 目录、{"app_id"} = ②c 启动 echo）；已消费 → 不落通用
                // 「主机指令」状态行（那是流化中会话的语义）。
                if self.route_grid_report(&report) {
                    return;
                }
                // R3 一键重启回执（Host 受理后回传 / 主机侧自身留痕）：
                // 观看页/日志面板均提示「主机正在重启，几秒后断开，将自动重连」
                // ——断线由既有 1s→8s 退避自动重连承接，不需要用户操作。
                logsink::push_ui(
                    match report.outcome {
                        HostCommandOutcome::Accepted => LogLevel::Info,
                        HostCommandOutcome::Unsupported => LogLevel::Warn,
                    },
                    &trf!(
                        "st.host_cmd",
                        &[("o", report.outcome.label()), ("d", &report.detail)]
                    ),
                );
                if self.page.get() == PAGE_WATCH {
                    self.watch_stats.set_text(&trf!(
                        "status.host_cmd_full",
                        &[
                            ("label", report.outcome.label()),
                            ("detail", &report.detail)
                        ]
                    ));
                }
                self.header_status.set_text(&trf!(
                    "status.host_cmd",
                    &[("label", report.outcome.label())]
                ));
            }
            UiMessage::Failed(kind, m) => {
                self.session_active.set(false);
                logsink::push_ui(LogLevel::Error, &trf!("log.connect_failed", &[("m", &m)]));
                self.on_failed(kind, &m)
            }
            // ra_host_status 的「已连接 xx」会话摘要（stats 标签已同源展示）。
            UiMessage::HostTick(s) => {
                logsink::push_ui(LogLevel::Info, &s);
            }
            UiMessage::Status(s) => {
                logsink::push_ui(LogLevel::Info, &s);
                if self.page.get() == PAGE_WATCH {
                    self.watch_stats.set_text(&s);
                    self.watch_stats.set_tooltip_text(Some(&s));
                } else if self.host_mode.get() {
                    // 主机侧会话状态（等待握手/客户端码错/环境自检等）落在本机卡状态行。
                    self.ra_host_status.set_text(&s);
                }
            }
            UiMessage::Secured(s) => {
                logsink::push_ui(LogLevel::Info, &trf!("log.secured", &[("s", &s)]));
                // R203 功能点测试：stdout 可见的会话建立标记（调试构建 fmt 层
                // 输出到 stdout；同机双实例 e2e 阶段 3 以此为客观成功判据，
                // 不靠「我以为点到了」）。主机/客户端进程各自标记本侧。
                tracing::info!("会话已建立：{s}");
                // 过早装钩子会连本机自己的按键一起吞掉（用户无法操作本机）。
                // 用户态钩子收不到也不拦截 Ctrl+Alt+Del（系统安全关注键）。
                if self.game_mode_on.get() {
                    let combo = self.game_exit_combo.borrow().clone();
                    let status =
                        crate::game_mode::install(crate::game_mode::default_blocked_list(), &combo);
                    if status.installed {
                        logsink::push_ui(LogLevel::Info, &tr!("log.game_on"));
                    } else {
                        logsink::push_ui(
                            LogLevel::Warn,
                            &trf!("st.game_fail", &[("d", &status.detail)]),
                        );
                    }
                }
                if self.page.get() == PAGE_WATCH {
                    self.watch_title
                        .set_text(&trf!("status.watching_stats", &[("s", &s.to_string())]));
                }
                // 「切采集屏」意图——首连即生效，不必让用户重连。
                {
                    let pending = self.pending_monitor.borrow_mut().take();
                    if let Some(index) = pending {
                        let target = self.input_target.borrow().clone();
                        if let Some(rt) = self.runtime.borrow().as_ref() {
                            match rt.send_host_command(
                                hermitix_core::HostCommand::SetCaptureMonitor { index },
                                &target,
                            ) {
                                Ok(()) => {
                                    tracing::info!("R1：已请求主机采集显示器 {index}");
                                    logsink::push_ui(
                                        LogLevel::Info,
                                        &trf!("st.switch_disp_ok", &[("i", &index.to_string())]),
                                    );
                                }
                                Err(e) => {
                                    // 极少见：Secured 之后理论上必然可用。真失败就
                                    // 如实说，不静默——用户该知道请求没送到。
                                    tracing::warn!("R1：切采集屏请求发送失败：{e}");
                                    logsink::push_ui(
                                        LogLevel::Warn,
                                        &trf!("st.switch_disp_fail", &[("e", &e.to_string())]),
                                    );
                                }
                            }
                        }
                    }
                }
                // ②e 两级导航：客户端握手完成后不直接进流化——网格页接管
                // （grid_pending 只在客户端连接路径置位；主机侧 Secured 不进）。
                if self.grid_pending.get() {
                    self.show_grid_page();
                }
            }
            UiMessage::Stats(s) => {
                let text = if s.host {
                    trf!(
                        "st.host_stats",
                        &[
                            ("fps", &format!("{:.0}", s.fps)),
                            ("mbps", &format!("{:.1}", s.mbps)),
                            ("chunks", &s.chunks.to_string())
                        ]
                    )
                } else {
                    let audio = if s.audio_ms > 0 || s.underruns > 0 {
                        trf!(
                            "st.audio_jitter",
                            &[
                                ("ms", &s.audio_ms.to_string()),
                                ("u", &s.underruns.to_string())
                            ]
                        )
                    } else {
                        String::new()
                    };
                    // R1 HDR（v0.7 P2-C）：HDR 流实时标注（host=false 分支；
                    // 空 = SDR 现状，不追加）。与设置页「HDR 桌面」实况分立：
                    // 那是主机采集侧，这里是观看侧收到的实际流转。
                    let hdr_live = if s.hdr.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", s.hdr)
                    };
                    trf!(
                        "st.watch_stats",
                        &[
                            ("fps", &format!("{:.0}", s.fps)),
                            ("mbps", &format!("{:.1}", s.mbps)),
                            ("lost", &s.lost.to_string()),
                            ("audio", &audio),
                            ("hdr", &hdr_live)
                        ]
                    )
                };
                if s.host {
                    self.host_stats.set_text(&text);
                    // R4：设置页「当前生效编码器」实况（随每秒统计刷新）。
                    if !s.encoder.is_empty() {
                        self.effective_encoder.set_text(&s.encoder);
                    }
                    // R1 P1：设置页「HDR 桌面」实况（随每秒统计刷新）。
                    if !s.hdr.is_empty() {
                        self.hdr_state.set_text(&s.hdr);
                    }
                } else {
                    self.watch_stats.set_text(&text);
                }
            }
            UiMessage::AudioStatus(s) => self.watch_audio_info.set_text(&s),
            UiMessage::AudioLevel(ms) => self
                .watch_audio_info
                .set_text(&trf!("status.audio_buffer", &[("ms", &ms.to_string())])),
            UiMessage::Update(phase) => {
                // describe() 已全键化（upd.*），此前缀键只包「更新：」外壳。
                let phase_desc = phase.describe();
                logsink::push_ui(
                    LogLevel::Info,
                    &trf!("log.update_phase", &[("p", &phase_desc)]),
                );
                // 缓存「最新版本」供设置页「最新版本」行与下载按钮联动。
                if let Some(v) = updater::phase_known_latest(&phase) {
                    *self.latest_known.borrow_mut() = Some(v);
                }
                if let UpdatePhase::Staged { dir, .. } = &phase {
                    *self.staged_dir.borrow_mut() = Some(dir.clone());
                }
                self.update_status.set_text(&phase.describe());
                // 放在 describe() 之后：apply_update_now 的「正在应用/失败」
                // 状态不被覆盖；**真实会话**（有人在看/正在连）进行中则排队到
                // 结束后应用，不打断正在进行的连接。
                // 「默认开主机」用户的自动更新永远停在 deferred 装不上。
                if let UpdatePhase::Staged { latest, .. } = &phase {
                    if self.config.borrow().auto_apply {
                        if self.session_active.get() {
                            *self.pending_auto_apply.borrow_mut() = true;
                            self.update_status.set_text(&trf!(
                                "status.update_staged",
                                &[("latest", latest.as_str())]
                            ));
                            updater::log_event("info", "auto-apply deferred: session active");
                        } else {
                            updater::log_event("info", "auto-apply: staged, applying now");
                            self.apply_update_now();
                        }
                    }
                }
            }
            UiMessage::UpdateCheckStamp(ts) => {
                self.last_check.store(ts, Ordering::SeqCst);
                self.config.borrow_mut().last_update_check = ts;
                if let Err(e) = self.config.borrow().save() {
                    logsink::push_ui(
                        LogLevel::Warn,
                        &trf!("log.last_check_save_failed", &[("e", &e.to_string())]),
                    );
                }
            }
            UiMessage::Error(e) => {
                logsink::push_ui(LogLevel::Error, &e);
                if self.page.get() == PAGE_WATCH {
                    self.watch_stats
                        .set_text(&trf!("status.warn", &[("e", &e.to_string())]));
                } else if self.host_mode.get() {
                    self.ra_host_status
                        .set_text(&trf!("status.warn", &[("e", &e.to_string())]));
                }
            }
            // 协议 §12：接管请求提示（5s 内主人确认；超时自动拒绝）。
            UiMessage::TakeoverRequest { fingerprint } => {
                let name = self
                    .host_clients
                    .borrow()
                    .iter()
                    .find(|c| c.fingerprint == fingerprint)
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| fingerprint.clone());
                self.takeover_label.set_text(&trf!(
                    "status.takeover_request",
                    &[("name", &name.to_string())]
                ));
                self.takeover_box.set_visible(true);
                // 低-1：接管超时用专用世代号——feedback_serial 被无关反馈操作共享
                // 自增，5s 内任一操作都会令下方超时闭包判世代不符 → Break（盒不
                // 自动隐藏、confirm_takeover(false) 不调）→ 控制层 pending 残留。
                let serial = self.takeover_serial.get().wrapping_add(1);
                self.takeover_serial.set(serial);
                let box_timeout = self.takeover_box.clone();
                let app_ser = self
                    .self_ref
                    .borrow()
                    .as_ref()
                    .expect("App 自引用未初始化")
                    .clone();
                glib::timeout_add_local(Duration::from_secs(5), move || {
                    if app_ser.takeover_serial.get() != serial {
                        return glib::ControlFlow::Break;
                    }
                    // 超时 = 无响应 = 拒绝（协议 §12）。
                    crate::runtime::confirm_takeover(false);
                    box_timeout.set_visible(false);
                    glib::ControlFlow::Break
                });
            }
            UiMessage::InputNack(nack) => {
                // v0.6 按键映射（修 A6）：主机输入回执。seq 命中自检在途探针 →
                // 该条目标注「未在对端生效」并给出原因；未命中（普通按键注入
                // 失败）只进日志（观看页状态行不打扰，按键映射 4.7 边界表）。
                self.on_input_nack(nack.seq, &nack.reason, nack.code);
            }
            UiMessage::TrayShow => {
                // 托盘图标恢复：窗口不可见时 set_visible + present 才有前台效果；
                // 最小化态先 unminimize 再 present（缺 unminimize 时仅闪一下托盘）。
                self.restore_from_tray();
            }
            UiMessage::TrayQuit => {
                // 托盘「退出」与菜单「退出」同一路径：落盘/停会话/拆托盘/退出。
                self.exit_app();
            }
            UiMessage::Frame(_fid, bgra, w, h) => {
                // 键鼠回传归一化基准：记住最新帧尺寸（1×1 防除零）。
                self.frame_size.set((w, h));
                // 客户端纯色画面识别：主机锁屏/冻屏/远程客户端最小化或采集
                // 异常时收到的帧会是纯色（无错误码，画面照推）。持续 3s 提示
                // 客户端可见出口（主机侧另有状态栏/日志告警）。
                if crate::runtime::frame_is_uniform(&bgra) {
                    let since = *self
                        .watch_uniform
                        .borrow_mut()
                        .get_or_insert_with(std::time::Instant::now);
                    if !self.watch_uniform_hint.get()
                        && since.elapsed() >= std::time::Duration::from_secs(3)
                    {
                        self.watch_uniform_hint.set(true);
                        // 低-2：提示走观看页 guide_card（浮在画面之上、观看期间可见）。
                        // 不再写 client_error：它只挂载于连接页，观看期间不可见、切回
                        // 连接页即被清空——用户实际永远看不到这条提示。
                        self.show_uniform_frame_card();
                    }
                } else {
                    *self.watch_uniform.borrow_mut() = None;
                    // 纯色提示标志复位（恢复后若再持续纯色 3s 可重新提示）。
                    self.watch_uniform_hint.set(false);
                    // 真实帧恢复（主机桌面已恢复输出）：引导卡片使命完成，
                    // 自动收起——否则用户看着正常画面却挡着一张旧卡片。
                    self.hide_guide_card();
                }
                if let Some(pic) = weak_pic.upgrade() {
                    let bytes = gtk4::glib::Bytes::from_owned(bgra);
                    let stride = w as usize * 4;
                    let tex = gtk4::gdk::MemoryTexture::new(
                        w as i32,
                        h as i32,
                        gtk4::gdk::MemoryFormat::B8g8r8a8,
                        &bytes,
                        stride,
                    );
                    pic.set_paintable(Some(&tex));
                }
            }
        }
    }
}
