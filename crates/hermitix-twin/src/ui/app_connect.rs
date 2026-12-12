//! app_connect（按规则 22 从 `app_runtime.rs` 拆出：单文件 ≤800 行 ✓）。
//!
//! 连接流程一家 ✓：start_client / 消息分级 helper（R-154 ✓）/
//! start_client_with_pin / connect_to_host / end_watch_session / on_failed ✓。
//! `impl App` 方法改 pub(crate) 后由母文件调用（公开路径不变 ✓）。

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
    /// 连接卡消息行（`client_error`）的**分级写入**（2026-12-13 R-154 ✓）。
    /// 为什么要有这对 helper ✓：这个 Label 的 css 类决定**语义颜色** ✗ ——
    /// 旧代码一律 `set_css_classes(&["error-text"])` ✓ 于是「免配对码直连中…」
    /// 这种**进行中提示**也显示成红色 ✗（严重性误标 = 狼来了同族 ✗ 用户开始忽略红字 ✗）✓。
    /// 分级口径 ✓：`notice` = 灰字常态提示（选中了谁 / 对方离线 / 进行中 ✓）✓；
    /// `error` = 红字（真的连不上 / 输入不合法 ✓）✓。**分级必须显式** ✓ 不靠默认 ✗。
    pub(crate) fn set_connect_notice(&self, text: &str) {
        self.client_error.set_css_classes(&["muted"]);
        self.client_error.set_text(text);
    }

    pub(crate) fn set_connect_error(&self, text: &str) {
        self.client_error.set_css_classes(&["error-text"]);
        self.client_error.set_text(text);
    }

    /// 连接表单（ra 页「连接」按钮 + 设备页内嵌 配对码输入/连接按钮）的**唯一启停入口**
    /// （R-159 ✓）：三件必须同步 ✗ 裸 set_sensitive 散落调用会漏件 ✗
    /// （R-151 修过一次 ✓ 本次审计仍发现多处不同步 ✗ —— 主机下线后按钮还能点 ✓
    /// 点了才提示「请先选择一台主机」✗ 正是 R-155 同族 ✗）✓。
    /// 守卫 connect_form_enable_must_have_single_entry 锁「裸调用只许在本函数体内」✓。
    pub(crate) fn set_connect_form_enabled(&self, on: bool) {
        self.connect_btn.set_sensitive(on);
        self.dev_connect_btn.set_sensitive(on);
        self.dev_pin_entry.set_sensitive(on);
    }

    /// 设备页选中反馈行（dev_select_hint）的**分级写入**（R-160 ✓）
    /// —— 与 ra 页 client_error 同口径 ✓：错误必须红字（error-text ✓）✗
    /// 提示灰字（muted ✓）✗ 旧实现一律灰字 ✗ 用户分不清「已选主机」和「连接失败」✗
    /// （R-154 狼来了同族 ✗）✓。守卫 dev_hint_error_must_be_red_text 锁裸 set_text 收口 ✓。
    pub(crate) fn set_dev_notice(&self, text: &str) {
        self.dev_select_hint.set_css_classes(&["muted"]);
        self.dev_select_hint.set_text(text);
    }

    pub(crate) fn set_dev_error(&self, text: &str) {
        self.dev_select_hint.set_css_classes(&["error-text"]);
        self.dev_select_hint.set_text(text);
    }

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
            self.set_connect_notice(&trf!(
                "notice.mutual_connecting",
                &[("host", &host_name.to_string())]
            ));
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
        self.set_connect_form_enabled(true);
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
        self.header_status.set_text(&tr!("status.client_failed"));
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
            self.set_dev_error(&text); // R-160 ✓ 设备页失败必须红字 ✓
        } else {
            self.set_connect_error(&text);
        }
    }
}
