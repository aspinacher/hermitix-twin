//! app_session（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! `impl App` 的方法分组；方法改 pub(crate) 后由母文件调用（公开路径不变）。

use super::*;
impl App {
    /// 停止当前会话并回到主机库（客户端页）：菜单「退出」、两个停止按钮
    /// （主机「停止共享」/观看「断开连接」）与设置页主机开关共用。
    /// R3 一键重启（破坏性动作）：二次确认对话框 → 确认后发指令。
    /// 主机先回执后执行；断开与重连由既有退避链自动承接（观看页提示
    /// 「主机正在重启，几秒后断开，将自动重连」，本会话随之 Failed/重连）。
    pub(crate) fn confirm_reboot_host(self: &AppRef) {
        // v4_6 下不 deprecated 的标准模态确认（AlertDialog 需 v4_10，启用会把
        // 全项目 ComboBoxText 暴露成 deprecation 警告——下拉迁移是独立工程）。
        let win = self.win.clone();
        let dialog = gtk4::MessageDialog::builder()
            .modal(true)
            .message_type(gtk4::MessageType::Warning)
            .title(tr!("reboot.confirm.title"))
            .text(tr!("reboot.confirm.message"))
            .secondary_text(tr!("reboot.confirm.detail"))
            .transient_for(&win)
            .buttons(gtk4::ButtonsType::OkCancel)
            .build();
        let app = self.clone();
        dialog.connect_response(move |d, resp| {
            d.destroy();
            if resp == gtk4::ResponseType::Ok {
                app.send_reboot_host();
            }
        });
        dialog.show();
    }

    /// R3：发送重启指令（确认后调用；发送结果直接写状态行）。
    pub(crate) fn send_reboot_host(self: &AppRef) {
        let target = self.input_target.borrow().clone();
        match self.runtime.borrow().as_ref() {
            Some(rt) => match rt.send_host_command(HostCommand::Reboot, &target) {
                Ok(()) => {
                    self.watch_stats.set_text(&tr!("status.reboot_sent"));
                    logsink::push_ui(LogLevel::Info, &tr!("log.reboot_sent"));
                }
                Err(e) => {
                    self.watch_stats
                        .set_text(&trf!("status.reboot_failed", &[("e", &e.to_string())]));
                    logsink::push_ui(
                        LogLevel::Warn,
                        &trf!("log.reboot_send_failed", &[("e", &e.to_string())]),
                    );
                }
            },
            None => {
                self.watch_stats
                    .set_text(&tr!("status.session_not_established"));
            }
        }
    }

    /// R3 开机自启：收集口令（强告知）→ 暂存 → 提权拉起自身 apply 子命令
    /// → 轮询结果文件。UI 线程全程不阻塞（UAC 期间用户可继续操作）。
    pub(crate) fn enable_boot_start(self: &AppRef) {
        let dialog = gtk4::Window::builder()
            .modal(true)
            .title(tr!("bootstart.dialog.title"))
            .default_width(460)
            .build();
        if let Some(root) = self
            .stack
            .root()
            .and_then(|o| o.downcast::<gtk4::ApplicationWindow>().ok())
        {
            dialog.set_transient_for(Some(&root));
        }
        let box_ = Box::new(Orientation::Vertical, 10);
        box_.set_margin_start(20);
        box_.set_margin_end(20);
        box_.set_margin_top(16);
        box_.set_margin_bottom(20);

        // 强告知：口令会写入系统自动登录注册表（与系统 netplwiz 机制同级），
        // 管理员或同机高权限程序可读。确认后才进入口令输入。
        let notice = Label::new(Some(&tr!("bootstart.password.notice")));
        notice.set_wrap(true);
        notice.set_xalign(0.0);
        notice.set_css_classes(&["dim-label"]);
        box_.append(&notice);

        // 账号/域/口令表单（账号/域按当前会话预填）。
        let form = Box::new(Orientation::Vertical, 6);
        let user_row = Box::new(Orientation::Horizontal, 8);
        let user_entry = Entry::new();
        user_entry.set_text(&autostart::current_account());
        user_entry.set_placeholder_text(Some(&tr!("bootstart.username")));
        user_row.append(&Label::new(Some(&tr!("bootstart.username"))));
        user_row.append(&user_entry);
        let domain_row = Box::new(Orientation::Horizontal, 8);
        let domain_entry = Entry::new();
        domain_entry.set_text(&autostart::current_domain());
        domain_row.append(&Label::new(Some(&tr!("bootstart.domain"))));
        domain_row.append(&domain_entry);
        form.append(&user_row);
        form.append(&domain_row);
        box_.append(&form);

        let pass_entry = gtk4::PasswordEntry::new();
        pass_entry.set_show_peek_icon(true);
        pass_entry.set_placeholder_text(Some(&tr!("bootstart.password")));
        box_.append(&pass_entry);

        let err = Label::new(None);
        err.set_wrap(true);
        err.set_xalign(0.0);
        err.add_css_class("error");
        box_.append(&err);

        let btn_row = Box::new(Orientation::Horizontal, 8);
        btn_row.set_halign(Align::End);
        let cancel = Button::with_label(&tr!("reboot.confirm.cancel"));
        let confirm = Button::with_label(&tr!("bootstart.enable"));
        confirm.add_css_class("suggested-action");
        btn_row.append(&cancel);
        btn_row.append(&confirm);
        box_.append(&btn_row);
        dialog.set_child(Some(&box_));

        {
            let dialog_c = dialog.clone();
            cancel.connect_clicked(move |_| dialog_c.destroy());
        }
        {
            let dialog_state = dialog.clone();
            let err = err.clone();
            let user_entry = user_entry.clone();
            let domain_entry = domain_entry.clone();
            let app_w = self.clone();
            confirm.connect_clicked(move |_| {
                let account = user_entry.text().trim().to_string();
                let domain = domain_entry.text().trim().to_string();
                let password = pass_entry.text().to_string();
                if account.is_empty() || password.is_empty() {
                    err.set_text(&tr!("bootstart.empty_fields"));
                    return;
                }
                if dialog_state.is_sensitive() {
                    dialog_state.set_sensitive(false);
                }
                app_w.boot_start_enable_flow(&account, &domain, &password, &err);
                // 关窗与结果轮询并行（提权窗口在后台干活）。
                dialog_state.destroy();
            });
        }
        dialog.show();
    }

    /// 开机自启开启流程：暂存口令 → 提权子命令 → 结果轮询（120s 上限）。
    /// 口令 String 在本函数入口即被消费（暂存后原值不再引用）。
    pub(crate) fn boot_start_enable_flow(
        self: &AppRef,
        account: &str,
        domain: &str,
        password: &str,
        err: &Label,
    ) {
        let staged = match autostart::stage_password(password) {
            Ok(p) => p,
            Err(e) => {
                self.show_boot_start_error(&e);
                err.set_text(&e.user_message);
                return;
            }
        };
        // 口令已暂存到磁盘：本堆上的明文 String 自此不再被引用（参数按值传入，
        // 调用方在传参后无副本留存）。
        // 父/子各自用本进程 pid 推路径永远对不上，父进程只会误报超时。
        let result_path = match autostart::staged_result_path() {
            Some(p) => p,
            None => {
                // 日志侧文案走词条（err.boot_tmp_dir）：en 环境日志面板不漏中文；
                // UI 状态行另走 err.tmp_dir（下方，已词条化）。
                self.show_boot_start_error(&autostart::BootStartError::new(tr!(
                    "err.boot_tmp_dir"
                )));
                // **口令已暂存到磁盘** -> 这条提前 return 也必须删掉它
                // 的契约在这条 path 上被破坏）。
                let _ = std::fs::remove_file(&staged);
                err.set_text(&tr!("err.tmp_dir"));
                return;
            }
        };
        // 先清陈旧结果再发起（上次异常退出可能残留同 pid 文件，避免误读旧结论）。
        autostart::clear_apply_result(&result_path);
        let param = autostart::build_apply_param(
            "enable",
            &staged.display().to_string(),
            &result_path.display().to_string(),
            account,
            domain,
        );
        if let Err(e) = autostart::elevate_apply(&param) {
            // UAC 被取消/系统拒绝：清理暂存文件，如实告知。
            let _ = std::fs::remove_file(&staged);
            autostart::clear_apply_result(&result_path);
            err.set_text(&e.user_message);
            logsink::push_ui(
                LogLevel::Warn,
                &trf!("err.autostart_off", &[("e", &e.user_message)]),
            );
            return;
        }
        logsink::push_ui(LogLevel::Info, &tr!("boot.elev_awaiting"));
        self.poll_boot_start_result(result_path, 0);
    }

    /// 轮询提权子命令结果（1.2s 间隔，120 次 = 144s 上限后超时收尾）。
    /// 临时 Label 上，对话框一销毁 root() 即 None、轮询链当场断裂，
    /// 成功/失败结果都到不了界面）；落点 = 日志 + 设置页「boot_start_status」
    /// 状态行（存在时）+ 开关勾选态回写。
    pub(crate) fn poll_boot_start_result(
        self: &AppRef,
        result_path: std::path::PathBuf,
        attempt: u32,
    ) {
        const MAX_ATTEMPTS: u32 = 120;
        if attempt > MAX_ATTEMPTS {
            let msg = tr!("err.autostart_timeout");
            self.show_boot_start_error(&autostart::BootStartError::new(msg));
            autostart::clear_apply_result(&result_path);
            // 子进程可能没读完口令就没了：暂存明文不得比流程活得更久。
            autostart::clear_staged_password();
            return;
        }
        match autostart::read_apply_result(&result_path) {
            Some(outcome) => {
                autostart::clear_apply_result(&result_path);
                // 正常链路下子进程已读删；此处兜底（enable 失败/异常路径同）。
                autostart::clear_staged_password();
                if let Some(msg) = outcome.strip_prefix("ERR:") {
                    self.set_boot_start_status(msg);
                    logsink::push_ui(LogLevel::Warn, &trf!("err.autostart_off", &[("e", msg)]));
                } else {
                    self.set_boot_start_status(&tr!("status.autostart_on"));
                    logsink::push_ui(LogLevel::Info, &tr!("boot.on_applied"));
                    self.reflect_boot_start_switch(true);
                }
            }
            None => {
                // 轮询链不挂控件生命周期：路径经 Rc 逐 tick 传递（FnMut 闭包
                // 不能吞走捕获变量，clone Rc 即可）。
                let path_rc = std::rc::Rc::new(result_path);
                let app_c = self.clone();
                let path_c = path_rc.clone();
                glib::timeout_add_local(Duration::from_millis(1200), move || {
                    app_c.poll_boot_start_result((*path_c).clone(), attempt + 1);
                    glib::ControlFlow::Break
                });
            }
        }
    }

    /// 开机自启状态行落点（设置页「boot_start_status」命名 Label；页面不在时仅日志）。
    pub(crate) fn set_boot_start_status(&self, text: &str) {
        if let Some(page) = self
            .stack
            .child_by_name(PAGE_SET)
            .and_then(|c| c.downcast::<gtk4::Box>().ok())
        {
            walk_set_boot_status_label(page.upcast_ref::<gtk4::Widget>(), text);
        }
    }

    pub(crate) fn set_secure_status(&self, text: &str) {
        if let Some(page) = self
            .stack
            .child_by_name(PAGE_SET)
            .and_then(|c| c.downcast::<gtk4::Box>().ok())
        {
            walk_set_secure_status_label(page.upcast_ref::<gtk4::Widget>(), text);
        }
    }
    /// 关闭开机自启：清 Winlogon 四项 + 删计划任务（同样走提权子命令）。
    pub(crate) fn disable_boot_start(self: &AppRef) {
        let dialog = gtk4::MessageDialog::builder()
            .modal(true)
            .message_type(gtk4::MessageType::Warning)
            .title(tr!("bootstart.disable.title"))
            .text(tr!("bootstart.disable.message"))
            .transient_for(&self.win)
            .buttons(gtk4::ButtonsType::OkCancel)
            .build();
        let app_w = self.clone();
        dialog.connect_response(move |d, resp| {
            d.destroy();
            if resp == gtk4::ResponseType::Ok {
                // 与开启同协议：结果路径父进程定、经命令行传提权子进程。
                let Some(result_path) = autostart::staged_result_path() else {
                    logsink::push_ui(LogLevel::Warn, &tr!("err.autostart_tmp"));
                    return;
                };
                autostart::clear_apply_result(&result_path);
                let param = autostart::build_apply_param(
                    "disable",
                    "",
                    &result_path.display().to_string(),
                    "",
                    "",
                );
                if let Err(e) = autostart::elevate_apply(&param) {
                    autostart::clear_apply_result(&result_path);
                    logsink::push_ui(
                        LogLevel::Warn,
                        &trf!("err.autostart_disable_failed", &[("e", &e.user_message)]),
                    );
                    return;
                }
                logsink::push_ui(LogLevel::Info, &tr!("boot.elev_awaiting"));
                app_w.poll_boot_start_result(result_path, 0);
            }
        });
        dialog.show();
    }

    /// 提权子命令返回的错误统一播报（状态行 + 日志）。
    pub(crate) fn show_boot_start_error(&self, e: &autostart::BootStartError) {
        // 日志前缀走词条（err.autostart_enable_failed，与 err.autostart_disable_failed
        // 同口径）：en 环境随当前语言；{e} 段来自 BootStartError（boot.* 族已词条化）。
        logsink::push_ui(
            LogLevel::Warn,
            &trf!("err.autostart_enable_failed", &[("e", &e.user_message)]),
        );
    }

    /// 开关状态同步：设置页开关勾选状态随系统实际状态翻转（开启成功=true，
    /// 关闭成功=false）。通过递归子树遍历找到命名控件（设置页构建时已
    /// set_widget_name("boot_start_check")），无需把控件挂进 App 字段。
    pub(crate) fn reflect_boot_start_switch(&self, active: bool) {
        if let Some(page) = self
            .stack
            .child_by_name(PAGE_SET)
            .and_then(|c| c.downcast::<gtk4::Box>().ok())
        {
            walk_set_boot_check(page.upcast_ref::<gtk4::Widget>(), active);
        }
    }

    pub(crate) fn stop_session(&self) {
        self.session_active.set(false);
        // ②e：网格流随会话终止（过期目录/启动回执与超时不再被路由）。
        self.grid_pending.set(false);
        *self.grid_launching.borrow_mut() = None;
        // 按键映射 P4 组合工具条预提示：断开后复位主机能力位——下一主机
        // 可能支持全部组合，不复用上一会话的置灰（工具条按钮全恢复可点、
        // tooltip 回落原始说明）。
        self.combo_host_caps.set(0);
        let buttons = self.combo_btn_widgets.borrow();
        for (i, b) in buttons.iter().enumerate() {
            b.set_sensitive(true);
            if let Some(item) = COMBO_TOOLBAR_ITEMS.get(i) {
                // tooltip 回落原始说明：hint 已词条化（低-7 B），此处按当前语言解析。
                b.set_tooltip_text(Some(&tr!(item.hint_key)));
            }
        }
        // 注意：这里是**主机**停止共享，不卸载游戏模式钩子——钩子只在
        // 观看端会话建立时安装（见 UiMessage::Secured）。主机端装钩子会
        // 吞掉本机用户自己的按键，没有意义也有害。
        if let Some(mut rt) = self.runtime.borrow_mut().take() {
            rt.stop();
        }
        *self.input_handle.borrow_mut() = None;
        *self.advertiser.borrow_mut() = None;
        self.host_mode.set(false);
        self.hide_guide_card();
        self.pin_refresh_anchor.set(None);
        // M4-E：显示模式区复位（断开后下拉禁用、状态行清空）。
        self.display_current.set(None);
        self.watch_display_combo.set_sensitive(false);
        self.watch_display_combo.set_active_id(None);
        self.watch_display_status.set_text("");
        // R6 P2（v0.11）：复制模式复位（铺满态与提示行不得跨会话残留——
        // 下一次连接若非复制模式，画面与坐标映射都必须是 CONTAIN 语义）。
        self.mirror_fill.set(false);
        self.watch_picture
            .set_content_fit(gtk4::ContentFit::Contain);
        self.mirror_hint.set_text("");
        // 配对码清空——停止共享后界面上不留可复用的旧码）。
        self.ra_host_switch.set_active(false);
        self.ra_host_code.set_visible(false);
        self.ra_host_status.set_text("");
        self.ra_host_stop.set_sensitive(false);
        self.ra_host_pin.set_text("");
        self.host_stats.set_text("");
        // R4：编码器实况行回落提示（推流中会随统计重新上报）。
        self.effective_encoder
            .set_text(&tr!("status.not_streaming"));
        // R1 P1：HDR 桌面实况行回落提示（推流中会随统计重新上报）。
        self.hdr_state.set_text(&tr!("status.not_streaming"));
        self.page.set(PAGE_HOME);
        self.stack.set_visible_child_name(PAGE_HOME);
        self.hide_pair_card();
        self.sync_nav_selection();
        self.sync_session_chip();
        self.sync_shell_chrome(); // G1：停会话回首页（列表页）→ 还原三层带。
        self.header_status.set_text(&tr!("status.ready"));
        // 表单启用口径 = 是否选中了主机（与 build_home_page 同口径）——
        // 纯主机用户从未选过 peer 时按钮/输入框不应可点；原先无条件 true
        // 与连接页「未选中主机不可点」口径矛盾（R203 低-4）。
        self.set_connect_form_enabled(self.selected_host.borrow().is_some());
        self.connect_spinner.stop();
        self.client_error.set_text("");
        self.apply_pending_update();
    }

    /// 前置条件（无排队项/无暂存目录/无 auto_apply 开关）即静默返回；
    /// 进入 apply_update_now 前先清标志，防止其内部 stop_session 回调
    /// 递归再次触发（apply_update_now 失败路径会调 stop_session）。
    pub(crate) fn apply_pending_update(&self) {
        if !self.pending_auto_apply.replace(false) {
            return;
        }
        if !self.config.borrow().auto_apply || self.staged_dir.borrow().is_none() {
            return;
        }
        self.update_status.set_text(&tr!("status.update_applying"));
        self.apply_update_now();
    }

    /// P10：一键解锁 PIN 限速（分享本机页「立即解锁」按钮）。进程内直调
    /// Runtime::unlock_pin_locks（清全部锁定+计数，对端立即可再试）；远程
    /// 对端无路径触发。解锁后立即刷新警示行（不等下一个 tick）。
    pub(crate) fn unlock_pin_locks(&self) {
        if let Some(rt) = self.runtime.borrow().as_ref() {
            rt.unlock_pin_locks();
        }
        if let Some(app_rc) = self.self_ref.borrow().as_ref() {
            refresh_pin_lock_banner(app_rc);
        }
    }

    /// 主机模式（投屏共享）开关：分享本机页/设置页开关的唯一入口。
    /// 开 = 启动主机（识别码卡展示配对码）；关 = 停止共享回连接页。幂等。
    pub(crate) fn toggle_host_mode(&self, on: bool) {
        if on {
            if !self.host_mode.get() {
                self.start_host();
            }
        } else if self.host_mode.get() {
            self.stop_session();
        }
    }

    /// 图标轨导航切页（会话进行中不锁页；会话后台继续）。
    /// P10：首页清反馈行并收配对卡；设置页清保存错误（诊断仅弹窗打开时刷新）；
    /// 错误药丸驻留到「下一次操作」——切页即该操作的落点之一（§3.5）。
    pub(crate) fn switch_nav_page(&self, page: &'static str) {
        self.page.set(page);
        self.stack.set_visible_child_name(page);
        self.sync_nav_selection();
        if page == PAGE_HOME {
            self.client_error.set_text("");
            self.hide_pair_card();
        }
        if page == PAGE_SET {
            // 上次保存失败的遗留错误不跨访问驻留（页面态不会随关窗销毁）。
            if let Some(weak) = self.set_error_label.borrow().as_ref() {
                if let Some(label) = weak.upgrade() {
                    label.set_text("");
                }
            }
            // 2026-12-18 裁决：诊断区不再固定底部——仅弹窗打开时刷新（未开=弱引用 None 跳过）。
            run_diagnostics_section(self);
        }
        self.hide_status_pill();
        self.sync_session_chip();
        self.sync_shell_chrome(); // G1：列表页 → 还原三层带（与收束同一入口，状态驱动）。
    }

    /// 把图标轨选中态同步到当前页（程序置位；回调借 nav_syncing 防重入）。
    /// 首页与观看页同属「观看」项（观看入口）。
    pub(crate) fn sync_nav_selection(&self) {
        let name = match self.page.get() {
            // ②e：网格页与首页/观看页同属「观看」项（两级导航同一层语义）。
            PAGE_HOME | PAGE_WATCH | PAGE_GRID => "nav:rail.watch",
            PAGE_HOST => "nav:rail.share",
            PAGE_APPS => "nav:rail.apps",
            _ => "nav:rail.settings",
        };
        self.nav_syncing.set(true);
        if let Some(row) = nav_row_by_name(self, name) {
            self.nav_list.select_row(Some(&row));
        }
        self.nav_syncing.set(false);
        // G1 兜底：一切切页路径（含 HT_UI_SHOT 调试钩子等程序侧直切）都经本
        // 函数——此处同步壳可见性（幂等；与显式调用点重复执行无副作用）。
        self.sync_shell_chrome();
    }

    /// 「回到观看」chip 可见性（R203）：会话进行中且不在观看页时显示。
    /// session_active 每次变化与每次切页后都要调用——单一事实源是两态。
    pub(crate) fn sync_session_chip(&self) {
        let show = self.session_active.get() && self.page.get() != PAGE_WATCH;
        self.watch_return_btn.set_visible(show);
    }

    /// 进入观看页（图标轨 chip 与运行时共用入口）：唤起 overlay 条（3s 自隐）。
    pub(crate) fn enter_watch_page(&self) {
        self.page.set(PAGE_WATCH);
        self.stack.set_visible_child_name(PAGE_WATCH);
        self.wake_stream_chrome();
        self.sync_nav_selection();
        self.sync_session_chip();
        self.sync_shell_chrome(); // G1：进观看页（窗口态）→ 收三层带（L3 整壳隐藏）。
    }

    /// 启动主机角色（分享本机页「共享本机屏幕」开关 / 设置页投屏共享开关）。
    pub(crate) fn start_host(&self) {
        let tx = match self.tx.borrow().as_ref() {
            Some(t) => t.clone(),
            None => return,
        };
        let mut runtime = Runtime::new();
        runtime.set_volume(self.volume_scale.value() as f32);
        // B1 阶段2b PIN 可选化：「审批模式」勾选 = 空配对码（审批列表模式：陌生
        // 设备走挂起协议进待批准清单，需在本机批准）；未勾选 = 随机配对码（PIN 流程原样）。
        let pin = if approval_mode_checked() {
            String::new()
        } else {
            random_pin6().unwrap_or_else(|_| "000000".into())
        };
        let ip = local_ip()
            .map(|v| v.to_string())
            .unwrap_or_else(|| "127.0.0.1".into());
        // 不能广播空名——对端列表会显示空白行。回退 hermitix-<pid> 与保存兜底一致。
        let device_name = {
            let name = self.config.borrow().device_name.trim().to_string();
            if name.is_empty() {
                format!("hermitix-{}", std::process::id())
            } else {
                name
            }
        };
        let device = DeviceInfo {
            id: format!("host-{}", std::process::id()),
            name: device_name.clone(),
            addr: ip.clone(),
            port: self.config.borrow().port,
            caps: "role=host".into(),
            last_seen: 0,
        };
        match Advertiser::start(device.clone()) {
            Ok(adv) => {
                *self.advertiser.borrow_mut() = Some(adv);
                // 「共享系统声音」勾选随主机页移除，设置页/远程协助客户端侧同源）。
                let audio_on = self.config.borrow().audio_enabled;
                let video_settings = VideoSettings::from(&*self.config.borrow());
                match runtime.start_host(tx, device.clone(), video_settings, &pin, audio_on) {
                    Ok(()) => {
                        // R6（免重配对）关键一步：自动端口模式下监听可能退避到
                        // 非宣告端口。若广播仍宣告旧端口，客户端会连到无人监听的
                        // 端口，已互信设备也得重新配对。这里把实际端口重新广播出去。
                        let actual = runtime.host_actual_port();
                        // fell_back：自动端口退避确实发生（actual 才是真实监听端口）。
                        let fell_back = actual != 0 && actual != device.port;
                        if fell_back {
                            let mut adv = self.advertiser.borrow_mut();
                            if let Some(advertiser) = adv.as_mut() {
                                if let Err(e) = advertiser.update_port(actual) {
                                    tracing::warn!("重新广播主机端口失败: {e}");
                                }
                            }
                        }
                        *self.runtime.borrow_mut() = Some(runtime);
                        *self.input_handle.borrow_mut() =
                            Some(self.runtime.borrow().as_ref().unwrap().input_handle());
                        *self.input_target.borrow_mut() =
                            format!("127.0.0.1:{}", consts::DEFAULT_PORT);
                        self.host_mode.set(true);
                        self.header_status.set_text(&tr!("status.host_waiting"));
                        // 不强行跳页——用户留在分享本机页即可看到本机共享信息。
                        self.ra_host_switch.set_active(true);
                        self.ra_host_code.set_visible(true);
                        // 识别码必须显示**实际监听端口**：端口退避时 actual ≠ config.port，
                        // 显示旧端口会让用户照识别码手连必失败（mDNS 发现不受影响——
                        // 它走重新广播的 actual）。只在此处置一次：原先退避分支单独
                        // 置一次、这里又无条件用旧端口覆盖回去（R203 中-1）。
                        let display_port = if fell_back { actual } else { device.port };
                        self.ra_host_ident.set_text(&trf!(
                            "status.host_ident",
                            &[
                                ("device", device_name.as_str()),
                                ("ip", ip.as_str()),
                                ("port", &display_port.to_string())
                            ]
                        ));
                        self.ra_host_pin.set_text(&pin);
                        // PIN 可选化：空码 = 审批模式——配对码卡切提示行（大字/刷新/复制隐藏）。
                        approval_panel::sync_pin_card_mode(self);
                        // 双机等同自动化取码通道（HT_DUMP_PIN，仅调试构建；
                        // 正式构建中该调用整体剔除，配对码绝不落盘）。
                        #[cfg(debug_assertions)]
                        dump_host_pin(&pin);
                        self.ra_host_status.set_text(&tr!("status.host_started"));
                        self.ra_host_stop.set_sensitive(true);
                        self.pin_refresh_anchor.set(Some(std::time::Instant::now()));
                    }
                    Err(e) => {
                        *self.advertiser.borrow_mut() = None;
                        self.pin_refresh_anchor.set(None);
                        self.ra_host_switch.set_active(false);
                        self.ra_host_code.set_visible(false);
                        self.ra_host_status
                            .set_text(&trf!("status.host_start_failed", &[("e", &e.to_string())]));
                    }
                }
            }
            Err(e) => {
                self.ra_host_switch.set_active(false);
                self.ra_host_status
                    .set_text(&trf!("status.mdns_failed", &[("e", &e.to_string())]));
            }
        }
    }

    /// 在途会话不受影响）→ 界面三处同步（本机配对码大字/状态行/日志），
    /// 重置自动轮换锚点。手动按钮与 30s ticker 共用本方法。
    pub(crate) fn refresh_host_pin(&self) {
        if !self.host_mode.get() {
            return; // 共享未开：无码可刷（幂等）
        }
        if approval_mode_checked() {
            return; // 审批模式（空配对码）：无码可轮换——自动轮换与手动刷新均空操作。
        }
        let Some(new_pin) = random_pin6().ok() else {
            self.ra_host_status.set_text(&tr!("status.pin_rng_failed"));
            logsink::push_ui(LogLevel::Error, &tr!("err.pin_rng_unavailable"));
            return;
        };
        // runtime 侧写入（无活动会话/异常时仅界面刷新，不影响使用）。
        if let Some(rt) = self.runtime.borrow().as_ref() {
            if let Err(e) = rt.set_host_pin(&new_pin) {
                self.ra_host_status
                    .set_text(&trf!("status.pin_refresh_failed", &[("e", &e.to_string())]));
                return;
            }
        }
        self.ra_host_pin.set_text(&new_pin);
        self.pin_refresh_anchor.set(Some(std::time::Instant::now()));
        self.ra_host_status.set_text(&trf!(
            "status.pin_refreshed",
            &[("pin", &new_pin.to_string())]
        ));
        logsink::push_ui(LogLevel::Info, &tr!("log.pin_refreshed"));
    }
}
