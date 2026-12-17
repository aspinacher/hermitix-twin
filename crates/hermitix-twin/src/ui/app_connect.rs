use super::*;
impl App {
    /// 发起客户端连接（连接页唯一入口；界面重构 R203 后全应用只有这一处）。
    /// PIN 输入框留空且本机信任库认该主机为 Mutual 时走 fast_path（协议层
    /// 快速通道不使用 PIN，权威判定在主机侧按长期公钥查库）。
    pub(crate) fn start_client(&self) {
        // 主机来自首页磁贴选中：在线发现主机（id=地址）或静态主机
        // （F-DIS-003，id=static:addr:port，port=登记值）。端口一律取
        // DeviceInfo.port——静态主机为登记端口，发现主机为 mDNS 报文端口；
        // 0 值经 Runtime 层语义回落协议默认端口。
        let pin = self.ra_pin_entry.text().trim().to_string();
        let r = self.start_client_with_pin(&pin);
        if let Err(msg) = r {
            // 错误双落点：配对卡内红字（卡开着就地重试）+ 错误药丸（§3.5）。
            self.set_connect_error(&msg);
            self.show_status_pill(&msg, true);
        }
    }

    /// 打开配对卡（§3.3）：主机名 + 互信免码提示 + 6 位码输入 + 确认/取消；
    /// 错误=卡内 danger 小字，不用系统弹窗。
    pub(crate) fn open_pair_card(&self, host_name: &str, fast: bool) {
        self.pair_host.set_text(host_name);
        self.pair_fast_hint.set_visible(fast);
        self.pair_error.set_text("");
        self.pair_error.set_visible(false);
        self.set_connect_form_enabled(true);
        self.pair_dim.set_visible(true);
        self.pair_card.set_visible(true);
        self.ra_pin_entry.grab_focus();
    }

    /// 收起配对卡（取消/点底衬/离开首页/会话建立时调用）。
    pub(crate) fn hide_pair_card(&self) {
        self.pair_dim.set_visible(false);
        self.pair_card.set_visible(false);
        self.pair_error.set_text("");
    }

    pub(crate) fn set_connect_notice(&self, text: &str) {
        self.client_error.set_css_classes(&["muted"]);
        self.client_error.set_text(text);
    }

    pub(crate) fn set_connect_error(&self, text: &str) {
        self.client_error.set_css_classes(&["error-text"]);
        self.client_error.set_text(text);
        // §3.3：配对卡开着时错误同步落卡内红字（就地重试，不用系统弹窗）。
        if self.pair_card.is_visible() {
            self.pair_error.set_visible(true);
            self.pair_error.set_text(text);
        }
    }

    /// 连接表单（连接页「连接」按钮 + 配对码输入框）的**唯一启停入口**
    /// （两件必须同启同停，散落裸调用会不同步——R-159 口径）。
    pub(crate) fn set_connect_form_enabled(&self, on: bool) {
        self.connect_btn.set_sensitive(on);
        self.ra_pin_entry.set_sensitive(on);
    }

    pub(crate) fn start_client_with_pin(&self, pin: &str) -> Result<(), String> {
        let pin = pin.trim().to_string();
        let (host_addr, host_port, host_name) = match self.selected_host.borrow().as_ref() {
            Some(d) => (d.addr.clone(), d.port, d.name.clone()),
            None => {
                let msg = if self.devices.borrow().is_empty() {
                    &tr!("err.no_host")
                } else {
                    &tr!("err.pick_host")
                };
                return Err(msg.to_string());
            }
        };
        let pin_ok = pin.len() == 6 && pin.bytes().all(|b| b.is_ascii_digit());
        let fast = pin.is_empty() && TrustStore::load().has_mutual_named(&host_name);
        if !pin_ok && !fast {
            return Err(tr!("err.pin_format"));
        }
        if fast {
            self.set_connect_notice(&trf!(
                "notice.mutual_connecting",
                &[("host", &host_name.to_string())]
            ));
        }
        // 流化顶栏主机名（§3.2：主机名 + 会话统计）。
        self.watch_host_name.set_text(&host_name);
        self.connect_to_host(&host_addr, host_port, &host_name, &pin);
        Ok(())
    }

    /// 连接主机的公共尾部：UI 态置起 → Runtime 启动客户端 → 失败分类。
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
        self.client_error.set_text("");
        self.header_status
            .set_text(&tr!("status.client_connecting"));
        self.set_connect_form_enabled(false);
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
                // ②e 两级导航：客户端连接发起即网格流生效——握手成功后不直接
                // 进流化页，先经应用网格页选桌面/应用（目录查询挂 Phase::Watching，
                // 指令通道彼时必在线；连接失败由 on_failed 清标志兜底）。
                self.grid_pending.set(true);
                *self.runtime.borrow_mut() = Some(runtime);
                *self.input_handle.borrow_mut() =
                    Some(self.runtime.borrow().as_ref().unwrap().input_handle());
                // 凭证/指令/输入回传的对端端口 = 本次连接的握手端口
                // （静态主机可自定义端口；0 = 协议默认端口）——曾硬编码默认
                let peer_port = crate::runtime::session_peer_port(host_port);
                *self.input_target.borrow_mut() = format!("{host_addr}:{peer_port}");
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
                logsink::push_ui(LogLevel::Info, &tr!("log.game_mode_off"));
            }
        }
        if let Some(mut rt) = self.runtime.borrow_mut().take() {
            rt.stop();
        }
        *self.input_handle.borrow_mut() = None;
    }

    pub(crate) fn on_failed(&self, kind: FailKind, msg: &str) {
        // 连接按钮恢复口径 = 是否有选中主机（与 build_home_page 同口径——
        // 从未选过 peer 的用户保持禁用；R203 低-4）。
        self.set_connect_form_enabled(self.selected_host.borrow().is_some());
        self.connect_spinner.stop();
        // 不该被下一次连接（可能是连别的机器）误发。
        *self.pending_monitor.borrow_mut() = None;
        // ②e：网格流随连接失败终止（过期目录/启动回执与超时不再被路由）。
        self.grid_pending.set(false);
        *self.grid_launching.borrow_mut() = None;
        // GRID 页 = 握手后（游戏模式钩子已在 Secured 装好）——与 WATCH 同口径
        // 失败必须硬卸载；否则钩子残留吞本机按键（end_watch_session 文档）。
        if self.page.get() == PAGE_WATCH || self.page.get() == PAGE_GRID {
            self.end_watch_session();
        }
        // 失败必须被看见：回到首页（配对卡开着就留在卡内红字就地重试；
        // 卡已关则错误落反馈行 + 错误药丸驻留到下一次操作）。
        self.page.set(PAGE_HOME);
        self.stack.set_visible_child_name(PAGE_HOME);
        self.sync_nav_selection();
        self.sync_session_chip();
        self.sync_shell_chrome(); // G1：连接失败回首页（列表页）→ 还原三层带。
        self.header_status.set_text(&tr!("status.client_failed"));
        let prefix = match kind {
            FailKind::PinMismatch => "❌",
            FailKind::Timeout => "⏱",
            FailKind::RePair => "🔁",
            // F-DIS-004：限速锁定 = 「等一会儿」，不是「你错了」也不是「报错」。
            FailKind::RateLimited => "⏳",
            FailKind::Other => "⚠",
        };
        let text = format!("{prefix} {msg}");
        self.set_connect_error(&text);
        // 药丸错误档：卡关着时它是唯一的失败出口（卡开着时与卡内红字同源）。
        self.show_status_pill(&text, true);
    }
}
