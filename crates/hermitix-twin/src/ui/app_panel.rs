//! app_panel（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! `impl App` 的方法分组；方法改 pub(crate) 后由母文件调用（公开路径不变）。

use super::*;
impl App {
    /// 日志面板展开时调用：把 logsink 中未渲染的新行按级别着色追加到日志视图，
    /// 并滚动到底部。缓冲行数回退（被清空）时整体重建。
    pub(crate) fn refresh_log_panel(&self) {
        let lines = logsink::snapshot();
        let mut rendered = self.log_rendered.get();
        if lines.len() < rendered {
            self.log_view.buffer().set_text("");
            rendered = 0;
        }
        if lines.len() > rendered {
            let buffer = self.log_view.buffer();
            let mut end = buffer.end_iter();
            for line in lines.iter().skip(rendered) {
                buffer.insert_with_tags_by_name(
                    &mut end,
                    &logsink::render(line),
                    &[line.level.tag_name()],
                );
                buffer.insert(&mut end, "\n");
            }
            self.log_rendered.set(lines.len());
            // 追加后滚到底：adjustment 上限在本轮 layout 后才更新，迟一帧再置值。
            let adj = self.log_panel.vadjustment();
            glib::idle_add_local(move || {
                adj.set_value(adj.upper() - adj.page_size());
                glib::ControlFlow::Break
            });
        }
    }

    // ---- 日志区域显示/隐藏（设置页开关与收起按钮共用）----

    /// 打开/关闭底部日志区域。只切换状态栏内部的日志面板（状态行 + 折叠
    /// 按钮恒可见）：打开 = 面板按 config.log_panel_height 恢复高度（分隔条
    /// 可再拖）；关闭 = 仅面板收起，状态栏仍留一行「摘要 + 显示日志 ▾」。
    /// 沉浸态例外：整个状态栏随 chrome 一起隐藏（set_immersive 负责）。
    pub(crate) fn set_log_area_visible(self: &AppRef, visible: bool) {
        if self.log_area_visible.get() == visible {
            return;
        }
        self.log_area_visible.set(visible);
        // 持久化：设置页点击是低频操作，同步落盘（失败仅记日志，不阻断交互）。
        self.config.borrow_mut().log_area_visible = visible;
        if let Err(e) = self.config.borrow().save() {
            logsink::push_ui(
                LogLevel::Warn,
                &trf!("log.log_area_save_failed", &[("e", &e.to_string())]),
            );
        }
        self.log_panel.set_visible(visible);
        // 分隔面板末端 Box 不会自动拉伸子部件：打开时必须让面板 vexpand
        // 吃掉分隔条划出的高度，否则底部会留一条空白带。
        self.log_panel.set_vexpand(visible);
        // 「显示日志 ▾」，展开态下按钮文字与面板状态自相矛盾）。
        self.log_toggle.set_label(&log_toggle_label(visible));
        if visible {
            self.snap_log_sash_to_log_height();
            self.refresh_log_panel();
        } else {
            // 收起：GtkPaned 不会因子件隐藏而自动收缩窗格——sash 位置原样
            // 等隐藏生效后的下一轮 layout 才刷新，故迟一拍重试收敛
            // （幂等：每次都钳到当前 max_position）。
            let app = self.clone();
            let mut tries = 0u32;
            glib::timeout_add_local(Duration::from_millis(50), move || {
                tries += 1;
                if app.snap_log_sash_to_collapsed() || tries >= 20 {
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
        }
        // 分支串先落局部变量再取引用：if/else 作实参时 tr! 临时量会被提前释放（E0716）。
        let log_area_note = if visible {
            tr!("log.log_area_open")
        } else {
            tr!("log.log_area_close")
        };
        logsink::push_ui(LogLevel::Info, &log_area_note);
    }

    /// 设置页「显示日志区域」开关与收起按钮共用的开关。
    pub(crate) fn toggle_log_area(self: &AppRef) {
        self.set_log_area_visible(!self.log_area_visible.get());
    }

    // ---- 治理 wave G1（割裂源①③）：工作区页三层常驻壳收束/还原 ----

    /// 壳收束统一入口：三层带（HeaderBar + 图标轨 + 状态栏）可见性由状态
    /// 单点计算——沉浸态（set_immersive 管理）或工作区页（watch/grid 窗口态）
    /// → 收束；列表页（首页/主机/应用/设置）→ 还原三件。
    /// 幂等且纯状态驱动（R2）：重复/乱序调用不产生不可逆状态；图标轨锚点
    /// 未找到时保持可见（fail-open，宁可多显不可死锁）。L1/L3 契约：收束后
    /// 观看页不再被三带包围（「多窗口感」主因消除）；退出路径仍可用——观看页
    /// 自带薄工具条（鼠标唤起 3s 自隐）与 overlay gear，网格页页头常驻 gear。
    pub(crate) fn sync_shell_chrome(&self) {
        let workspace = self.page.get() == PAGE_WATCH || self.page.get() == PAGE_GRID;
        let show = !self.immersive.get().is_immersive() && !workspace;
        self.header.set_visible(show);
        set_rail_visible(self, show);
        self.status_bar.set_visible(show);
    }

    /// 切换沉浸态：窗口形态 + 界面 chrome 同步收束/还原 + 状态播报。
    /// 中途态（从全屏到无边框）也走同一路径，避免两条切换路径行为漂移。
    pub(crate) fn set_immersive(self: &AppRef, mode: ImmersiveMode) {
        let prev = self.immersive.get();
        if prev == mode {
            return;
        }
        self.immersive.set(mode);
        match mode {
            // 与系统按钮在建窗时一次性去掉，不再随沉浸态切换——否则自绘
            // 内容区子件，无边框窗口 = maximize + chrome 隐藏
            // （header/状态栏 set_visible）。
            ImmersiveMode::Fullscreen => {
                // 无边框→全屏：先离开铺满态再 fullscreen，否则 maximize 态会闪一下。
                if prev == ImmersiveMode::Borderless {
                    self.win.unmaximize();
                }
                self.win.fullscreen();
            }
            ImmersiveMode::Borderless => {
                if prev == ImmersiveMode::Fullscreen {
                    self.win.unfullscreen();
                }
                self.win.maximize();
            }
            ImmersiveMode::Windowed => match prev {
                ImmersiveMode::Fullscreen => self.win.unfullscreen(),
                ImmersiveMode::Borderless => self.win.unmaximize(),
                ImmersiveMode::Windowed => {}
            },
        }
        let immersive = mode.is_immersive();
        // G1：三层带可见性交 sync_shell_chrome 单点计算（沉浸 ∨ 工作区页 → 收）——
        // 沉浸退出时若仍在 watch/grid 页保持收束（不还原三带），其余页照常还原；
        // 沉浸态本身行为口径不变（header/状态栏随沉浸隐藏、退出还原）。
        self.sync_shell_chrome();
        // P10 §3.2：观看页顶/底 overlay 条改由 wake_stream_chrome 统一管理
        // （鼠标唤起 3s 自隐）；沉浸态先随 chrome 一起收起，退出沉浸时
        // 还原并安排一次自隐（避免常驻遮挡画面）。
        self.watch_title_row.set_visible(!immersive);
        self.watch_controls.set_visible(!immersive);
        // 沉浸态画面贴边（去掉页边距），退出时还原。
        let margin = if immersive { 0 } else { 16 };
        self.watch_page_root.set_margin_start(margin);
        self.watch_page_root.set_margin_end(margin);
        let vmargin = if immersive { 0 } else { 10 };
        self.watch_page_root.set_margin_top(vmargin);
        self.watch_page_root.set_margin_bottom(vmargin);
        self.immersive_hint.set_visible(immersive);
        // P4 组合工具条：常规态常显，沉浸态隐藏（由 motion 控制器唤起）。
        self.combo_overlay.set_visible(!immersive);
        if !immersive {
            self.apply_combo_state();
        }
        if let Some(tx) = self.tx.borrow().as_ref() {
            let note = if immersive {
                // label() 词条化后返回 String（低-7 A）：借用临时值作 trf! 参数。
                trf!("status.immersive_entered", &[("mode", &mode.label())])
            } else {
                tr!("status.immersive_exited")
            };
            let _ = tx.send_blocking(UiMessage::Status(note));
        }
        if immersive {
            self.schedule_immersive_hint_fade();
        } else if self.page.get() == PAGE_WATCH {
            // 退出沉浸回观看页：overlay 条已还原，安排一次 3s 自隐。
            self.schedule_stream_chrome_fade();
        }
    }

    // ---- P10 §3.2 流化 overlay：鼠标移动/触摸唤起，3s 自动隐藏 ----

    /// 唤起观看页顶/底 overlay 条（进入观看页、鼠标移动、触摸时调用）。
    /// 节流：显示期间的高频 motion 不重启计时器（防计时器风暴）。
    pub(crate) fn wake_stream_chrome(&self) {
        if self.page.get() != PAGE_WATCH {
            return;
        }
        let now = std::time::Instant::now();
        let recent = self
            .stream_last_wake
            .get()
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(500));
        if recent && self.watch_title_row.is_visible() {
            return;
        }
        self.stream_last_wake.set(Some(now));
        self.watch_title_row.set_visible(true);
        self.watch_controls.set_visible(true);
        // 沉浸态的组合工具条随同节律唤起/淡出（常规态本来就常显，不受影响）。
        if self.immersive.get().is_immersive() && !self.combo_overlay.is_visible() {
            self.combo_overlay.set_visible(true);
        }
        self.schedule_stream_chrome_fade();
    }

    /// 3s 后自动隐藏 overlay 条（§3.2）。世代号防「旧计时器把新唤起的条
    /// 提前收掉」；隐藏时若用户已离开观看页则不动作。
    pub(crate) fn schedule_stream_chrome_fade(&self) {
        let serial = self.stream_serial.get().wrapping_add(1);
        self.stream_serial.set(serial);
        // App 自引用取 owned 克隆（&self 无法 clone 出 'static 的 AppRef）。
        let Some(app) = self.self_ref.borrow().clone() else {
            return;
        };
        glib::timeout_add_local(Duration::from_secs(3), move || {
            if app.stream_serial.get() != serial {
                return glib::ControlFlow::Break; // 又有新唤起：交给最新一个
            }
            if app.page.get() == PAGE_WATCH {
                app.watch_title_row.set_visible(false);
                app.watch_controls.set_visible(false);
                if app.immersive.get().is_immersive() {
                    app.combo_overlay.set_visible(false);
                }
            }
            glib::ControlFlow::Break
        });
    }

    /// 浮动退出条 4 秒后淡出（太长时间挂右上角会挡画面；鼠标移到画面顶部可再唤起
    /// —— 由 motion 控制器在沉浸态调用本方法重启计时）。
    pub(crate) fn schedule_immersive_hint_fade(self: &AppRef) {
        let app = self.clone();
        let serial = app.feedback_serial.get().wrapping_add(1);
        app.feedback_serial.set(serial);
        glib::timeout_add_local(Duration::from_secs(4), move || {
            if app.feedback_serial.get() != serial {
                return glib::ControlFlow::Break;
            }
            // 期间用户可能已退出沉浸：仅仍沉浸才淡出。
            if app.immersive.get().is_immersive() {
                app.immersive_hint.set_visible(false);
                // P4 组合工具条与退出条同节律淡出（Q2：不占画面的常驻悬浮层）。
                app.combo_overlay.set_visible(false);
            }
            glib::ControlFlow::Break
        });
    }

    // ---- 组合工具条（按键映射 P4，设计 4.1 L2 固定集八项）----

    /// 应用折叠态：收起 = 隐藏按钮容器、只留折叠把手（不占画面宽度）。
    pub(crate) fn apply_combo_state(self: &AppRef) {
        let collapsed = self.combo_collapsed.get();
        self.combo_buttons.set_visible(!collapsed);
    }

    /// 折叠/展开把手（Q2：常规态常显可折叠；沉浸态由画面侧唤起，与本态无关）。
    pub(crate) fn toggle_combo_collapsed(self: &AppRef) {
        let next = !self.combo_collapsed.get();
        self.combo_collapsed.set(next);
        self.apply_combo_state();
    }

    /// 按主机输入能力位（ACK 尾字节）预置组合工具条（按键映射 P4 组合
    /// 工具条预提示）
    ///
    /// bit0 表示 WIN 修饰不可注入：此时依赖 WIN 的固定集项置灰 +
    /// tooltip 追加原因；其余项复位原 hint。caps=0（旧主机/新会话前）
    /// 表示整体复位。按钮 dossier 与 `COMBO_TOOLBAR_ITEMS` 同序逐项对回。
    pub(crate) fn apply_combo_host_caps(self: &AppRef, caps: u8) {
        self.combo_host_caps.set(caps);
        let buttons = self.combo_btn_widgets.borrow();
        for (i, b) in buttons.iter().enumerate() {
            let Some(item) = COMBO_TOOLBAR_ITEMS.get(i) else {
                continue;
            };
            if combo_item_blocked_by_host(caps, item) {
                b.set_sensitive(false);
                b.set_tooltip_text(Some(&combo_blocked_tooltip(&tr!(item.hint_key))));
            } else {
                b.set_sensitive(true);
                b.set_tooltip_text(Some(&tr!(item.hint_key)));
            }
        }
    }

    /// 发送一条固定集组合（Tap = 主机侧原子序列展开）。未连接时回执写
    /// 状态行并进日志，不发空事件；发送成功只显示一次确认（不打断画面）。
    ///
    /// P4 组合工具条预提示：被主机能力位置灰的项（Win 修饰不可注入）入口
    /// 拒绝——按钮已置灰时正常路径点不到；键盘加速器/编程触发等旁路仍
    /// 先经本判定，不静默丢弃也不装作发送。
    pub(crate) fn send_combo(self: &AppRef, item: &ComboToolbarItem) {
        if !self.session_active.get() {
            // combo_send_status 词条化后返回 String（低-7 C）：按 &str 消费点取借用。
            self.set_combo_status(&combo_send_status(false));
            logsink::push_ui(LogLevel::Warn, &combo_send_status(false));
            return;
        }
        if combo_item_blocked_by_host(self.combo_host_caps.get(), item) {
            // 主机能力位预判不可注入（Win 修饰）：入口拒绝并如实告知，
            // 不静默丢弃、不装作发送成功。
            let msg = combo_blocked_status(item.label);
            self.set_combo_status(&msg);
            logsink::push_ui(LogLevel::Warn, &msg);
            return;
        }
        let target = self.input_target.borrow().clone();
        // tracked 发送：回传线序号，主机以同一 seq 回 Nack 时才能把
        // 「是哪一个组合被拒」对回具体按钮（设计 4.7 toast 的前提）。
        let sent = self
            .runtime
            .borrow()
            .as_ref()
            .map(|rt| {
                rt.send_input_tracked(combo_event_for(item), &target)
                    .map(|seq| seq as u32)
            })
            .transpose();
        match sent {
            Ok(Some(seq)) => {
                self.set_combo_status(&combo_send_status(true));
                self.combo_sent.borrow_mut().push((
                    seq,
                    item.label.to_string(),
                    std::time::Instant::now(),
                ));
                // item.label = 协议键名（Alt+Tab 等，术语豁免）；只键化外壳。
                logsink::push_ui(
                    LogLevel::Info,
                    &trf!("log.combo_sent", &[("l", item.label)]),
                );
            }
            other => {
                let msg = match other {
                    Err(e) => trf!("err.combo_send", &[("e", &e.to_string())]),
                    _ => combo_send_status(false),
                };
                self.set_combo_status(&msg);
                logsink::push_ui(LogLevel::Warn, &msg);
            }
        }
    }

    /// 组合工具条状态行写入（观看页未构建时静默丢弃——结果仅 UI 消费）。
    pub(crate) fn set_combo_status(self: &AppRef, text: &str) {
        if let Some(label) = self.combo_status.borrow().as_ref() {
            label.set_text(text);
            label.set_visible(true);
        }
    }

    /// 命中并摘除一条在途组合记录（seq → 组合名）。未命中返回 None，
    /// 由调用方继续走自检/日志分支（组合与探针共用一个 Nack 通道）。
    pub(crate) fn take_combo_sent(self: &AppRef, seq: u32) -> Option<String> {
        let pos = self
            .combo_sent
            .borrow()
            .iter()
            .position(|(s, _, _)| *s == seq)?;
        let (_, label, _) = self.combo_sent.borrow_mut().remove(pos);
        Some(label)
    }

    /// 组合 Nack 的 3 秒非模态 toast（设计 4.7）：与状态行同一浮层上位，
    /// 防「新 toast 被旧计时器 1.5 秒就收掉」。
    pub(crate) fn show_combo_toast(self: &AppRef, text: &str) {
        if let Some(label) = self.combo_toast.borrow().as_ref() {
            label.set_text(text);
            label.set_visible(true);
        }
        // 世代号 +1：旧计时器到期时世代已不匹配，不再隐藏。
        let serial = self.combo_toast_serial.get().wrapping_add(1);
        self.combo_toast_serial.set(serial);
        let app = self.clone();
        glib::timeout_add_local(Duration::from_secs(3), move || {
            // 期间又有新 toast 或页面已销毁：本计时器作废。
            if app.combo_toast_serial.get() != serial {
                return glib::ControlFlow::Break;
            }
            if let Some(label) = app.combo_toast.borrow().as_ref() {
                label.set_visible(false);
            }
            glib::ControlFlow::Break
        });
    }

    /// 连接成功进入观看页时，按设置应用「自动进入」模式（默认常规，不改变用户习惯）。
    ///
    /// `client_display.window_mode`（唯一存储，旧键只做一次性迁移）。
    pub(crate) fn apply_window_mode_on_connect(self: &AppRef) {
        let want = immersive_from_window_mode(self.config.borrow().client_display.window_mode);
        self.set_immersive(want);
    }

    /// 弹出/刷新引导卡片：主机回报会话不可用（RDP 占用/锁屏安全桌面/未知）时，
    /// 把 L3「会话不可用」从纯色画面升级为「原因 + 可自助的恢复步骤」。
    /// Available 一律隐藏——主机正常时卡片不占画面。
    pub(crate) fn show_guide_card(&self, state: HostSessionState) {
        if !state.needs_guidance() {
            self.hide_guide_card();
            return;
        }
        let (title, reason, steps) = guide_content(state);
        self.guide_title.set_text(&title);
        self.guide_reason.set_text(&reason);
        self.guide_steps.set_text(&steps);
        self.guide_card.set_visible(true);
        *self.guide_state.borrow_mut() = Some(state);
        // 抓取会失败，由引导步骤文字说明，不阻断启动/连接）。
        if matches!(
            state,
            HostSessionState::RdpRemote | HostSessionState::SecureDesktop
        ) {
            // 经既有消息泵回流（tx = runtime→UI 无界队列；与帧合并同一入口），
            let tx = self.tx.borrow().clone();
            if let Some(tx) = tx {
                let _ = std::thread::Builder::new()
                    .name("secure-shot".into())
                    .spawn(move || {
                        let dir = crate::secure_desktop::shot_dir();
                        let id = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        let out = dir.join(format!("secure-{id}.jpg"));
                        let msg = match crate::secure_desktop::capture_to_jpeg(&out) {
                            Ok(_) => UiMessage::SecureShot(out.display().to_string()),
                            Err(e) => {
                                UiMessage::Status(trf!("err.secure_shot", &[("e", &e.to_string())]))
                            }
                        };
                        let _ = tx.send_blocking(msg);
                    });
            }
        }
        // title 已键化（guide.*）；reason 为 session crate 契约串（接受残留，另行登记）。
        logsink::push_ui(
            LogLevel::Warn,
            &trf!("log.guide", &[("t", &title), ("r", &reason)]),
        );
    }

    /// 收起引导卡片（用户「知道了」、真实帧恢复、断开/停会话时调用）。
    pub(crate) fn hide_guide_card(&self) {
        self.guide_card.set_visible(false);
        *self.guide_state.borrow_mut() = None;
    }

    /// 纯色帧提示专用显示路径（低-2）：纯色帧识别是客户端侧观察（主机锁屏/
    /// 冻屏/采集异常 → 帧持续纯色 ≥3s），不是 HostSessionState，故不走
    /// show_guide_card 的状态模型；复用卡片的可见/内容机制直接显示纯色帧文案
    /// （卡片浮在画面之上，取代静默纯色画面）。真实帧恢复时由调用方（Frame
    /// 分支）hide_guide_card 收起。
    pub(crate) fn show_uniform_frame_card(&self) {
        self.guide_title.set_text(&tr!("status.uniform_frame"));
        self.guide_reason.set_text("");
        self.guide_steps.set_text("");
        // 不混入此前会话遗留的主机锁屏截图：纯色帧意味着「无真实桌面输出」，
        // 旧截图会误导用户以为画面已恢复。
        self.guide_screen.set_visible(false);
        self.guide_card.set_visible(true);
    }

    /// 轮询同步窗口真实状态（用户可能用系统手势/alt-tab 退出全屏）：
    /// 模式记录为全屏但窗口已不在全屏 → 回落到常规（chrome 一并还原）。
    /// Rc 本体而非借用），调用方为消息泵里的 `app_msg: Rc<App>`。
    pub(crate) fn sync_immersive_from_window(self: &AppRef) {
        if self.immersive.get() != ImmersiveMode::Fullscreen {
            return;
        }
        if !self.win.is_fullscreen() {
            self.set_immersive(ImmersiveMode::Windowed);
        }
    }

    /// 分隔条拖拽回调（position-notify，由持有 AppRef 的信号回调驱动）：
    /// 仅日志区域打开时有 sash 可见；以「总高 - sash 位置 - 底部余量」
    /// 换算当前面板高度。返回 true = 高度有变化，调用方应安排持久化。
    pub(crate) fn on_log_sash_dragged(&self) -> bool {
        if self.log_sash_guard.get() {
            return false; // 程序内 set_position：非用户拖拽
        }
        if !self.log_area_visible.get() {
            return false; // 隐藏态无 sash
        }
        let total = self.log_pane.height();
        if total <= 1 {
            return false; // 布局未完成
        }
        let pos = self.log_pane.position();
        let log_h = clamp_log_height(total - pos - LOG_AREA_EXTRA_PX);
        if self.log_height.get() != log_h {
            self.log_height.set(log_h);
            return true;
        }
        false
    }

    /// 打开态：把分隔条放到「面板可见高度 = log_height」的位置。
    /// 面板可见高度 = 分隔面板总高 - sash 位置 - 底部余量（状态行+间距+边距）。
    /// 布局未完成（窗口未映射/高度为 0）时返回 false 供调用方稍后重试。
    pub(crate) fn snap_log_sash_to_log_height(&self) -> bool {
        let total = self.log_pane.height();
        if total <= 1 {
            return false;
        }
        let want = self.log_height.get() as i32 + LOG_AREA_EXTRA_PX;
        // 末端窗格（状态行 + 日志面板）的最小高度用 measure 取，钳制上界
        // 保证底部拿到不低于最小内容的高度。不依赖 GtkPaned:max_position——
        // 该属性默认 INT_MAX 且不按子件最小高度折算，靠它钳制无效（越界
        // 分配会触发 "Allocation height too small" 并把状态栏挤没）。
        let end_min = self.status_bar.measure(Orientation::Vertical, -1).0;
        let lo = self.log_pane.min_position();
        let hi = (total - end_min).max(lo);
        let pos = (total - want).clamp(lo, hi);
        self.log_sash_guard.set(true);
        self.log_pane.set_position(pos);
        self.log_sash_guard.set(false);
        true
    }

    /// 收起态：把分隔条压到底——末端窗格只剩状态栏一行（摘要 + 折叠按钮），
    /// 不给「面板已隐藏但 sash 位置没动」留下空白带。GtkPaned 不会因子件
    /// 由 GTK 按末端当前最小高度折算，正好压在底部。布局未完成返回 false
    /// 供调用方稍后重试。与打开态 snap 同理经 log_sash_guard 落位，
    /// position-notify 不会把收起位置当成面板高度持久化。
    pub(crate) fn snap_log_sash_to_collapsed(&self) -> bool {
        let total = self.log_pane.height();
        if total <= 1 {
            return false;
        }
        // 收起后末端窗格只剩状态行：分隔条压到「总高 - 状态栏最小高度」。
        // 不用 GtkPaned:max_position——该属性默认 INT_MAX 且不按子件最小
        // 用户报障「显示日志按钮消失」）。
        let end_min = self.status_bar.measure(Orientation::Vertical, -1).0;
        if end_min <= 0 {
            return false; // 状态行尚未完成测量，交由调用方重试兜底
        }
        self.log_sash_guard.set(true);
        self.log_pane.set_position(total - end_min);
        self.log_sash_guard.set(false);
        true
    }
}
