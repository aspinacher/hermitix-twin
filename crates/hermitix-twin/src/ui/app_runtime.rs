//! app_runtime（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! `impl App` 的方法分组；方法改 pub(crate) 后由母文件调用（公开路径不变）。

use super::*;
impl App {
    /// 发起客户端连接（P3 → P4）。PIN 输入框留空且本机信任库认该主机为
    /// Mutual 时走互信免 PIN 快速通道（v0.7.1 设备管理报障修复：协议层
    /// fast_path 不使用 PIN，权威判定在主机侧按长期公钥查库）。
    pub(crate) fn start_client(&self) {
        // 主机来自「远程协助他人」下拉：在线发现主机（id=地址）或静态主机
        // （F-DIS-003，id=static:addr:port，port=登记值）。端口一律取
        // DeviceInfo.port——静态主机为登记端口，发现主机为 mDNS 报文端口；
        // 0 值经 Runtime 层语义回落协议默认端口。
        self.connect_origin_page.set(PAGE_RA);
        let pin = self.ra_pin_entry.text().trim().to_string();
        let r = self.start_client_with_pin(&pin);
        if let Err(msg) = r {
            self.client_error.set_text(&msg);
        }
    }

    /// 连接入口的**纯逻辑核心**（2026-12-13 交互重构阶段 1 ✓）：主机解析 + 校验 + 发起。
    /// 错误以 `Err(人话)` 返回 ✓ 由调用方决定显示在哪 ✓（ra 页 client_error ✓ /
    /// 设备页 dev_select_hint ✓ —— 连接一体化后**两页都能就地发起** ✓）✓。
    pub(crate) fn start_client_with_pin(&self, pin: &str) -> Result<(), String> {
        let pin = pin.trim().to_string();
        let (host_addr, host_port, host_name) = match self.selected_host.borrow().as_ref() {
            Some(d) => (d.addr.clone(), d.port, d.name.clone()),
            None => {
                let msg = if self.devices.borrow().is_empty() {
                    "暂未发现主机——请确认对方已在「远程协助本机」开启共享，且与本机处于同一网络；主机出现后将自动加入列表。"
                } else {
                    "请先选择一台主机。"
                };
                return Err(msg.to_string());
            }
        };
        let pin_ok = pin.len() == 6 && pin.bytes().all(|b| b.is_ascii_digit());
        let fast = pin.is_empty() && TrustStore::load().has_mutual_named(&host_name);
        if !pin_ok && !fast {
            return Err("请输入 6 位配对码。".to_string());
        }
        if fast {
            self.client_error
                .set_text(&format!("互信设备「{host_name}」免配对码直连中…"));
        }
        self.connect_to_host(&host_addr, host_port, &host_name, &pin);
        Ok(())
    }

    /// 连接主机的公共尾部：UI 态置起 → Runtime 启动客户端 → 失败分类。
    /// `pin` 为空串 = 互信免 PIN 快速通道（v0.7.1 设备管理页直连复用）。
    /// `host_port`：目标握手端口——静态主机（F-DIS-003）携带自定义端口，
    /// 发现主机恒为 mDNS 报文端口（DeviceInfo.port，当前协议下即默认端口）。
    pub(crate) fn connect_to_host(
        &self,
        host_addr: &str,
        host_port: u16,
        host_name: &str,
        pin: &str,
    ) {
        let tx = match self.tx.borrow().as_ref() {
            Some(t) => t.clone(),
            None => return,
        };
        self.connect_origin_page.set(self.page.get());
        self.client_error.set_text("");
        self.header_status.set_text("客户端 · 连接中…");
        self.connect_btn.set_sensitive(false);
        self.dev_connect_btn.set_sensitive(false);
        self.connect_spinner.start();
        let mut runtime = Runtime::new();
        runtime.set_volume(self.volume_scale.value() as f32);
        let audio_on = self.client_audio.is_active();
        let device_name = self.config.borrow().device_name.clone();
        let jitter_ms = self.config.borrow().jitter_ms;
        match runtime.start_client(
            tx,
            host_addr,
            host_port,
            host_name,
            pin,
            audio_on,
            &device_name,
            jitter_ms,
        ) {
            Ok(()) => {
                *self.runtime.borrow_mut() = Some(runtime);
                *self.input_handle.borrow_mut() =
                    Some(self.runtime.borrow().as_ref().unwrap().input_handle());
                // 凭证/指令/输入回传的对端端口 = 本次连接的握手端口
                // （静态主机可自定义端口；0 = 协议默认端口）——曾硬编码默认
                // 端口导致自定义端口主机登录/输入全部不可达（v0.9.7 修复）。
                let peer_port = crate::runtime::session_peer_port(host_port);
                *self.input_target.borrow_mut() = format!("{host_addr}:{peer_port}");
                // v0.14.0（R1 客户端多屏选择）：暂存「看主机哪块屏」的意图。
                //
                // **为什么暂存而不是立即发**：`start_client()` 返回时加密握手
                // 可能尚未完成，`send_host_command` 必然返回「会话未建立」。
                // 立即发会把首连变成「不生效，要重连才行」——那是把时序问题
                // 转嫁给用户。暂存后由 `UiMessage::Secured`（握手完成）补发，
                // 首连即生效。
                {
                    let sel = self.config.borrow().client_display.profile.screens.clone();
                    if hermitix_core::screen_selection_needs_host_switch(&sel) {
                        // 主机实际屏数未知（在主机侧），这里只递意图索引；
                        // 主机 enumer 后校验，越界会忽略并回报。
                        let target_index =
                            hermitix_core::resolve_capture_monitor(&sel, u32::MAX).unwrap_or(0);
                        *self.pending_monitor.borrow_mut() = Some(target_index);
                        tracing::debug!(
                            "R1：切采集屏意图已暂存（{target_index}），待握手完成后发送"
                        );
                    }
                }
            }
            Err(e) => {
                let (kind, msg) = classify_failure_public(&e);
                self.on_failed(kind, &msg);
            }
        }
    }

    /// Failed 消息落位（P5 异常态）。
    /// 会话收尾：停 runtime 并**卸载游戏模式钩子**。
    ///
    /// 卸载是硬要求：全局键盘钩子若在会话结束后残留，会继续吞用户本机的
    /// Win 键/组合键——用户连本机都没法操作。宁可多卸一次（幂等）也不漏卸。
    pub(crate) fn end_watch_session(&self) {
        if crate::game_mode::is_active() {
            let status = crate::game_mode::uninstall();
            if status.installed {
                logsink::push_ui(LogLevel::Info, "游戏模式已关闭，按键隔离解除");
            }
        }
        if let Some(mut rt) = self.runtime.borrow_mut().take() {
            rt.stop();
        }
        *self.input_handle.borrow_mut() = None;
    }

    pub(crate) fn on_failed(&self, kind: FailKind, msg: &str) {
        self.connect_btn.set_sensitive(true);
        self.dev_connect_btn.set_sensitive(true);
        self.connect_spinner.stop();
        // v0.14.0（R1）：连接失败时丢弃暂存的切屏意图——它属于这次连接，
        // 不该被下一次连接（可能是连别的机器）误发。
        *self.pending_monitor.borrow_mut() = None;
        if self.page.get() == PAGE_WATCH {
            self.end_watch_session();
        }
        self.page.set(PAGE_RA);
        self.stack.set_visible_child_name(PAGE_RA);
        self.sync_nav_selection();
        self.header_status.set_text("客户端 · 连接失败");
        let prefix = match kind {
            FailKind::PinMismatch => "❌",
            FailKind::Timeout => "⏱",
            // v0.4.3：互信失效/配对码轮换——图标语义是「重新走配对流程」而非报错。
            FailKind::RePair => "🔁",
            // F-DIS-004：限速锁定 = 「等一会儿」，不是「你错了」也不是「报错」。
            FailKind::RateLimited => "⏳",
            FailKind::Other => "⚠",
        };
        let text = format!("{prefix} {msg}");
        if self.connect_origin_page.get() == PAGE_DEV {
            // R-152 ✓：设备页发起 → 就地报错、不跳页 ✗（R-147「0 次换页」承诺 ✓）✓
            self.dev_select_hint.set_text(&text);
        } else {
            self.client_error.set_text(&text);
        }
    }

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
                    logsink::push_ui(LogLevel::Info, "托盘图标已启用：关闭按钮将最小化到通知区域");
                } else {
                    logsink::push_ui(
                        LogLevel::Warn,
                        "托盘图标启动失败，关闭按钮退化为最小化到任务栏",
                    );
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

    /// 真正退出应用（菜单「退出」/托盘「退出」共用）：同步落盘 → 停会话 →
    /// 拆托盘 → 退出 GApplication。
    pub(crate) fn exit_app(&self) {
        write_log_panel_height(self);
        self.stop_session();
        self.shutdown_tray();
        if let Some(gapp) = self
            .stack
            .root()
            .and_then(|root| root.downcast::<gtk4::Window>().ok())
            .and_then(|window| window.application())
        {
            gapp.quit();
        }
    }

    // ---- 自动更新（impl App 方法）----

    /// （重）启动周期检查线程：停旧起新；interval_min=0 表示仅手动（线程即退）。
    /// **分钟粒度**（v0.5.0）：检查间隔可配置、最短 1 分钟（用户规格下限）。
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
                // 这正是 busy 标志要防的事（v0.5.0 持续轮询后概率大增）。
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
            self.update_status.set_text("正在检查或下载更新，请稍候…");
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
            self.update_status.set_text("正在检查或下载更新，请稍候…");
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
                .set_text("没有可应用的更新，请先下载并校验");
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
                self.update_status.set_text(&format!("应用更新失败：{e}"));
            }
        }
    }

    pub(crate) fn handle_message(self: &AppRef, msg: UiMessage, weak_pic: &glib::WeakRef<Picture>) {
        match msg {
            UiMessage::HostClients(clients) => {
                // R-14：主机侧「谁正在看」快照 → 设备页标注 + 删除按钮升级为「撤销并断开」。
                *self.host_clients.borrow_mut() = clients;
                // 连接态变了 → 互信列表的「已连接」标注与重建签名都要更新。
                *self.trusted_sig.borrow_mut() = String::new();
                let devices = self.devices.borrow().clone();
                rebuild_trusted_list(self, &devices);
            }
            UiMessage::Phase(Phase::StreamingHost { client }) => {
                // v0.5.4：真实对端推流中 = 自动更新的「会话进行中」判据置真。
                self.session_active.set(true);
                logsink::push_ui(LogLevel::Info, &format!("主机 · 推流中（{client}）"));
                self.header_status
                    .set_text(&format!("主机 · 推流中（{client}）"));
                self.ra_host_status
                    .set_text(&format!("已连接 {client}，对方正在观看本机画面。"));
                // v0.4.0：不再切「投屏/副屏」页面（已移除）——用户留在当前页，
                // 本机识别码卡（含配对码/统计）即在远程协助页原地更新。
            }
            UiMessage::Phase(Phase::Watching) => {
                self.session_active.set(true);
                logsink::push_ui(LogLevel::Info, "客户端 · 进入观看页");
                self.header_status.set_text("客户端 · 观看中");
                self.watch_title.set_text("观看中");
                self.watch_stats.set_text("统计：等待首帧…");
                self.page.set(PAGE_WATCH);
                self.stack.set_visible_child_name(PAGE_WATCH);
                // 沉浸模式（v0.3.5）：按设置的「自动进入」应用（默认常规窗口）。
                self.apply_window_mode_on_connect();
            }
            UiMessage::Phase(Phase::HostWaiting) => {
                // 客户端断开、主机回到等待态：无真实对端流量，会话标志置假
                // （v0.5.4——后台广播不得再拖住自动更新的自动安装）。
                self.session_active.set(false);
                logsink::push_ui(LogLevel::Warn, "主机 · 客户端断开，等待重连");
                self.header_status.set_text("主机 · 等待连接");
                self.ra_host_status
                    .set_text("共享服务仍在运行，等待下一个连接…");
                self.host_stats.set_text("");
                // R4：编码器实况行回落提示（推流中会随统计重新上报）。
                self.effective_encoder
                    .set_text("尚未推流（启动共享后显示）");
                // R1 P1：HDR 桌面实况行回落提示（推流中会随统计重新上报）。
                self.hdr_state.set_text("尚未推流（启动共享后显示）");
                // v0.4.0：客户端断开不强行切页（原主机页已移除）——停留在当前页，
                // 远程协助页本机卡的状态行已同步。
            }
            UiMessage::Phase(Phase::Connecting { .. }) => {
                // 握手在途：尚未建立会话，但同样不该被自动重启打断——置真。
                self.session_active.set(true);
            }
            UiMessage::Phase(Phase::Reconnecting { target, attempt }) => {
                self.session_active.set(true);
                logsink::push_ui(
                    LogLevel::Warn,
                    &format!("客户端 · 自动重连第 {attempt} 次 → {target}"),
                );
                // 断线自动重连：留在观看页，明确告知后台正在重连（不闪回连接页）。
                self.header_status.set_text("客户端 · 自动重连中");
                self.watch_title.set_text("正在自动重连…");
                self.watch_stats
                    .set_text(&format!("第 {attempt} 次重连 → {target}"));
                self.watch_stats
                    .set_tooltip_text(Some(&format!("与 {target} 的连接中断，正在自动重新握手。")));
            }
            UiMessage::Pin(p) => {
                // 远程协助本机区同步（主机启动/刷新后的当前生效配对码）。
                self.ra_host_pin.set_text(&p);
            }
            UiMessage::HostState(state) => {
                // M4-A/v0.3.6：主机回报的会话状态（ACK 尾部 1 字节解析而来）。
                // 不可用/未知 → 弹 M4-B 引导卡片；可用 → 确保不弹。
                logsink::push_ui(
                    LogLevel::Info,
                    &format!("主机会话状态回报：{}", state.reason()),
                );
                self.show_guide_card(state);
            }
            UiMessage::HostInputCaps(caps) => {
                // 按键映射 P4 组合工具条预提示：主机 ACK 尾字节回报输入能力位
                // （bit0 = WIN 修饰不可注入）。据此把 Win 系组合置灰——
                // 用户点不到注定被拒的组合，而不是发了再收 Nack toast。
                // OS 级吞键不在此预判（无副作用实测不可行），Nack 兜底不变。
                logsink::push_ui(
                    LogLevel::Info,
                    &format!(
                        "主机输入能力回报：Win 修饰{}",
                        if caps & ACK_INPUT_CAP_FLAG_NO_WIN != 0 {
                            "不可注入（Win 系组合已置灰）"
                        } else {
                            "可注入"
                        }
                    ),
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
                self.mirror_hint.set_text(if mirror {
                    "复制模式：画面铺满（镜像主显示器）"
                } else {
                    ""
                });
                logsink::push_ui(
                    LogLevel::Info,
                    if mirror {
                        "主机处于复制显示模式：客户端画面铺满"
                    } else {
                        "主机已退出复制显示模式：画面恢复等比显示"
                    },
                );
            }
            UiMessage::SecureShot(path) => {
                // v0.13.0：进程内直抓的安全桌面截图 → 引导卡展示；
                // 文件不在（抓取失败/未提权）→ 卡片内**如实说明**，不留空白。
                let file = gio::File::for_path(&path);
                if file.query_exists(None::<&gio::Cancellable>) {
                    self.guide_screen.set_file(Some(&file));
                    self.guide_screen.set_visible(true);
                    logsink::push_ui(LogLevel::Info, "已获取主机当前画面（锁屏/登录界面）");
                } else {
                    self.set_secure_status("画面暂不可用（未提权或抓取失败）——可在设置页开启锁屏画面抓取（一次管理员授权）");
                }
            }
            UiMessage::HostCommandReport(report) => {
                // R3 一键重启回执（Host 受理后回传 / 主机侧自身留痕）：
                // 观看页/日志面板均提示「主机正在重启，几秒后断开，将自动重连」
                // ——断线由既有 1s→8s 退避自动重连承接，不需要用户操作。
                logsink::push_ui(
                    match report.outcome {
                        HostCommandOutcome::Accepted => LogLevel::Info,
                        HostCommandOutcome::Unsupported => LogLevel::Warn,
                    },
                    &format!("主机指令：{} — {}", report.outcome.label(), report.detail),
                );
                if self.page.get() == PAGE_WATCH {
                    self.watch_stats.set_text(&format!(
                        "主机指令：{} — {}",
                        report.outcome.label(),
                        report.detail
                    ));
                }
                self.header_status
                    .set_text(&format!("主机指令：{}", report.outcome.label()));
            }
            UiMessage::Failed(kind, m) => {
                // v0.5.4：致命失败 = 会话终结（自动更新「会话进行中」判据置假）。
                self.session_active.set(false);
                logsink::push_ui(LogLevel::Error, &format!("连接失败：{m}"));
                self.on_failed(kind, &m)
            }
            // v0.4.0.1 修复：Host 每秒 fps 诊断行只进日志面板，不再覆盖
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
                logsink::push_ui(LogLevel::Info, &format!("加密通道已建立（{s}）"));
                // v0.14.0 游戏模式：会话建立后才装全局键盘钩子。
                // **为什么必须在这里而不是连接时**：连接前会话未建立，
                // 过早装钩子会连本机自己的按键一起吞掉（用户无法操作本机）。
                // 用户态钩子收不到也不拦截 Ctrl+Alt+Del（系统安全关注键）。
                if self.game_mode_on.get() {
                    let combo = self.game_exit_combo.borrow().clone();
                    let status =
                        crate::game_mode::install(crate::game_mode::default_blocked_list(), &combo);
                    if status.installed {
                        logsink::push_ui(
                            LogLevel::Info,
                            "游戏模式已启用：Win 键与系统组合键已屏蔽",
                        );
                    } else {
                        logsink::push_ui(
                            LogLevel::Warn,
                            &format!("游戏模式启用失败：{}", status.detail),
                        );
                    }
                }
                if self.page.get() == PAGE_WATCH {
                    self.watch_title.set_text(&format!("观看中 · {s}"));
                }
                // v0.14.0（R1）：握手完成 = 指令通道可用。此时补发暂存的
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
                                        &format!("已通知主机切换到显示器 {index}"),
                                    );
                                }
                                Err(e) => {
                                    // 极少见：Secured 之后理论上必然可用。真失败就
                                    // 如实说，不静默——用户该知道请求没送到。
                                    tracing::warn!("R1：切采集屏请求发送失败：{e}");
                                    logsink::push_ui(
                                        LogLevel::Warn,
                                        &format!("切换采集显示器失败：{e}"),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            UiMessage::Stats(s) => {
                let text = if s.host {
                    format!(
                        "↑ {:.0} fps · {:.1} Mbps · {} 片/s",
                        s.fps, s.mbps, s.chunks
                    )
                } else {
                    let audio = if s.audio_ms > 0 || s.underruns > 0 {
                        format!(" · 音频 {}ms({})", s.audio_ms, s.underruns)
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
                    format!(
                        "↓ {:.0} fps · {:.1} Mbps · 丢 {}{}{}",
                        s.fps, s.mbps, s.lost, audio, hdr_live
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
                .set_text(&format!("播放中 · 缓冲 {ms}ms")),
            UiMessage::Update(phase) => {
                logsink::push_ui(LogLevel::Info, &format!("更新：{}", phase.describe()));
                // 缓存「最新版本」供设置页「最新版本」行与下载按钮联动。
                // 口径抽在 `updater::phase_known_latest` ✓（UI 与测试**同源** ✓）——
                // 写在 match 里没人能单测 ✓ → 阶段一变多就漏挂 ✓（实测漏过 ✓）。
                if let Some(v) = updater::phase_known_latest(&phase) {
                    *self.latest_known.borrow_mut() = Some(v);
                }
                if let UpdatePhase::Staged { dir, .. } = &phase {
                    *self.staged_dir.borrow_mut() = Some(dir.clone());
                }
                self.update_status.set_text(&phase.describe());
                // v0.5.0 auto_apply：下载校验通过即自动安装并重启（可配置开关）。
                // 放在 describe() 之后：apply_update_now 的「正在应用/失败」
                // 状态不被覆盖；**真实会话**（有人在看/正在连）进行中则排队到
                // 结束后应用，不打断正在进行的连接。
                // v0.5.4：判据从 `runtime.is_some()` 改为 `session_active`——
                // v0.5.1 起冷启动默认开主机，后台广播也会造出 runtime，旧判据下
                // 「默认开主机」用户的自动更新永远停在 deferred 装不上。
                if let UpdatePhase::Staged { latest, .. } = &phase {
                    if self.config.borrow().auto_apply {
                        if self.session_active.get() {
                            *self.pending_auto_apply.borrow_mut() = true;
                            self.update_status
                                .set_text(&format!("v{latest} 已就绪，将在当前会话结束后自动应用"));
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
                    logsink::push_ui(LogLevel::Warn, &format!("保存「上次检查时间」失败：{e}"));
                }
            }
            UiMessage::Error(e) => {
                logsink::push_ui(LogLevel::Error, &e);
                if self.page.get() == PAGE_WATCH {
                    self.watch_stats.set_text(&format!("⚠ {e}"));
                } else if self.host_mode.get() {
                    self.ra_host_status.set_text(&format!("⚠ {e}"));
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
                self.takeover_label
                    .set_text(&format!("「{name}」请求接管控制权——5 秒内未确认则拒绝"));
                self.takeover_box.set_visible(true);
                let box_timeout = self.takeover_box.clone();
                glib::timeout_add_local(Duration::from_secs(5), move || {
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
                // v0.3.7 起主机不再本机预览（用户裁决）：解码帧只服务观看页。
                // 键鼠回传归一化基准：记住最新帧尺寸（1×1 防除零）。
                self.frame_size.set((w, h));
                // 客户端纯色画面识别：主机锁屏/冻屏/远程客户端最小化或采集
                // 异常时收到的帧会是纯色（无错误码，画面照推）。持续 3s 提示
                // 一次，画面恢复即清除——用户现场报障「推流纯色背景」的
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
                        self.client_error.set_text(
                            "收到的画面持续为纯色——主机桌面可能处于锁屏/冻屏/远程客户端最小化状态，或主机采集异常；请让主机方恢复桌面显示后重试",
                        );
                    }
                } else {
                    *self.watch_uniform.borrow_mut() = None;
                    if self.watch_uniform_hint.replace(false) {
                        self.client_error.set_text("");
                    }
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
