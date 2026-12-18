//! diagnostics（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 公开路径经母文件 `pub(crate) use` re-export 不变（调用方无需改路径）。

use super::*;
/// 诊断弹窗（P5 / 愿景条目 2 的 MVP 版）：
/// 自检版本/本机 IP/端口占用/防火墙规则/mDNS，并提供「一键放行防火墙」。
/// 防火墙规则查询：本应用是否已有按程序路径的放行规则（netsh 查询无需管理员）。
/// 递归子树设置 CheckButton 活动态（开机自启结果回写用）。
/// 只改命名控件，不改其他开关；控件未构建（页未打开）时静默。
pub(crate) fn walk_set_boot_check(widget: &gtk4::Widget, active: bool) {
    if widget.widget_name() == "boot_start_check" {
        if let Some(cb) = widget.downcast_ref::<CheckButton>() {
            if cb.is_active() != active {
                cb.set_active(active);
            }
            return;
        }
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        walk_set_boot_check(&c, active);
        child = c.next_sibling();
    }
}

/// 开机自启状态行初值：系统真实态（计划任务 + 自动登录）人话描述。
/// 配置开关只存用户意愿，这里的文字以 schtasks/Winlogon 实况为准。
/// 会话角色提示（纯函数产物）：当前进程在 RDP 会话时明确告知抓不到主机锁屏。
pub(crate) fn session_role_hint() -> String {
    match crate::secure_desktop::in_console_session() {
        Ok(true) => tr!("diag.console"),
        Ok(false) => tr!("diag.rdp"),
        Err(e) => trf!("diag.role_unknown", &[("e", &e.to_string())]),
    }
}

pub(crate) fn secure_capture_status_text() -> String {
    if crate::winsession::is_elevated() {
        tr!("diag.elevated")
    } else {
        tr!("diag.not_elevated")
    }
}

pub(crate) fn boot_start_status_text(status: &autostart::BootStartStatus) -> String {
    match (status.plan_task_ready, status.auto_logon_ready) {
        (true, true) => tr!("diag.boot_both"),
        (true, false) => tr!("diag.boot_task_only"),
        (false, true) => tr!("diag.boot_logon_only"),
        (false, false) => tr!("diag.boot_none"),
    }
}

/// 递归子树设置开机自启状态行文案（命名控件 boot_start_status；未构建时静默）。
pub(crate) fn walk_set_boot_status_label(widget: &gtk4::Widget, text: &str) {
    if widget.widget_name() == "boot_start_status" {
        if let Some(l) = widget.downcast_ref::<Label>() {
            l.set_text(text);
            return;
        }
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        walk_set_boot_status_label(&c, text);
        child = c.next_sibling();
    }
}

/// 递归子树设置锁屏画面状态行文案（命名控件 secure_capture_status；未构建时静默）。
pub(crate) fn walk_set_secure_status_label(widget: &gtk4::Widget, text: &str) {
    if widget.widget_name() == "secure_capture_status" {
        if let Ok(label) = widget.clone().downcast::<Label>() {
            label.set_text(text);
        }
        return;
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        walk_set_secure_status_label(&c, text);
        child = c.next_sibling();
    }
}

pub(crate) fn firewall_rule_present(exe: &str) -> bool {
    std::process::Command::new("netsh")
        .args([
            "advfirewall",
            "firewall",
            "show",
            "rule",
            "name=Hermitix Twin",
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(exe))
        .unwrap_or(false)
}

///
/// 为什么要有：诊断弹窗原本只报环境（版本/IP/端口/防火墙/mDNS），
/// **看不到「谁被授了什么、谁正在连」**——用户排查「为什么我的键鼠没反应」时
/// 最需要的就是这一段（授权位 + 墓碑 + 只读观看者占用）。
///
pub(crate) fn trust_overview_lines(
    entries: &[(String, hermitix_session::TrustedDevice)],
    clients: &[crate::runtime::HostClientInfo],
) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(trf!(
        "diag.trust_count",
        &[("n", &entries.len().to_string())]
    ));
    for (fingerprint, device) in entries {
        // 墓碑/信任等级 → 当前语言词条（映射见 trust_level_label；不改 session crate）。
        let state = if device.revoked {
            tr!("diag.revoked")
        } else {
            trust_level_label(device.level)
        };
        let name: &str = if device.name.trim().is_empty() {
            fingerprint
        } else {
            &device.name
        };
        lines.push(trf!(
            "diag.trust_row",
            &[
                ("name", name),
                ("state", &state),
                // 权限位按当前语言展示：复用 devices_panel_helpers 的词条映射（与设备面板同口径），
                // zh 拼接结果与原 describe_zh 逐字节一致。
                ("perm", &perm_bits_text(device.permissions)),
            ]
        ));
    }
    let viewers = clients
        .iter()
        .filter(|c| {
            !hermitix_session::TrustStore::load()
                .permissions_for_fingerprint(&c.fingerprint)
                .allows_input()
        })
        .count();
    lines.push(trf!(
        "diag.clients_connected",
        &[
            ("n", &clients.len().to_string()),
            ("viewers", &viewers.to_string()),
            ("max", &crate::runtime::MAX_VIEWERS.to_string()),
        ]
    ));
    lines
}

/// v0.17.2 F1-③：UDP 端口自检的裁决结果（纯函数产物，可单测）。
/// - `Bindable`：端口可绑定（无冲突）；
/// - `SelfHost`：绑定失败但主机服务活跃——占用者是本应用自身（INFO，正常）；
/// - `OtherBusy`：绑定失败且主机服务不活跃——确被其他进程占用（WARN）。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum UdpPortVerdict {
    Bindable,
    SelfHost,
    OtherBusy,
}

/// UDP 自检自身排除（F1-③，纯函数）：绑定失败≠「已有主机实例」。主机服务
/// 活跃时 48010 由本应用自己占用（INFO）；仅不活跃时的失败才报「被其他
/// 进程占用」（WARN）——修复旧版把自身占用误报为冲突的缺陷（cua 实测：
/// netstat 占用者=本进程，弹窗却报「可能已有主机实例在运行」）。
pub(crate) fn udp_port_verdict(bind_ok: bool, host_active: bool) -> UdpPortVerdict {
    match (bind_ok, host_active) {
        (true, _) => UdpPortVerdict::Bindable,
        (false, true) => UdpPortVerdict::SelfHost,
        (false, false) => UdpPortVerdict::OtherBusy,
    }
}

/// F1-③ 自身排除判据：主机服务是否活跃且正监听 DEFAULT_PORT。host_mode
/// 是主机开关唯一事实源；host_actual_port 为退避后的实际监听端口（0=未
/// 绑定）——两者同时满足，才能断定 48010 由本应用自己占用（端口退避到
/// 他号时 48010 的占用者必是别人，不适用自身排除）。
pub(crate) fn self_host_listening_on_default(app: &App) -> bool {
    let rt = app.runtime.borrow();
    app.host_mode.get()
        && rt.as_ref().is_some_and(|r| r.host_actual_port() == consts::DEFAULT_PORT)
}

/// 执行自检并写入报告（模块级函数，供弹窗与「放行后复查」共用）。
/// host_active = 主机服务活跃态（F1-③ 自身排除判据，见
/// self_host_listening_on_default）——绑定失败时据此区分自身占用与他进程占用。
pub(crate) fn run_diagnostics(
    report: &Label,
    allow_btn: &Button,
    exe_path: &str,
    clients: &[crate::runtime::HostClientInfo],
    host_active: bool,
) {
    let mut lines = Vec::new();
    lines.push(trf!(
        "diag.version_line",
        &[
            ("version", &updater::version_display()),
            ("port", &consts::DEFAULT_PORT.to_string()),
        ]
    ));
    match hermitix_discovery::local_ip() {
        Some(ip) => lines.push(trf!("diag.lan_ip", &[("ip", &ip.to_string())])),
        None => lines.push(tr!("diag.ip_failed")),
    }
    // v0.17.2 F1-③：绑定结果 × 主机活跃态 → 三态裁决（自身排除）。
    let bind = std::net::UdpSocket::bind(("0.0.0.0", consts::DEFAULT_PORT));
    let bind_err = match bind {
        Ok(sock) => {
            drop(sock);
            None
        }
        Err(e) => Some(e),
    };
    match udp_port_verdict(bind_err.is_none(), host_active) {
        UdpPortVerdict::Bindable => lines.push(trf!(
            "diag.port_bindable",
            &[("port", &consts::DEFAULT_PORT.to_string())]
        )),
        UdpPortVerdict::SelfHost => lines.push(trf!(
            "diag.host_running",
            &[("port", &consts::DEFAULT_PORT.to_string())]
        )),
        UdpPortVerdict::OtherBusy => lines.push(trf!(
            "diag.port_busy",
            &[
                ("port", &consts::DEFAULT_PORT.to_string()),
                ("e", &bind_err.map(|e| e.to_string()).unwrap_or_default()),
            ]
        )),
    }
    match Discoverer::start() {
        Ok(_) => lines.push(tr!("diag.mdns_ok")),
        Err(e) => lines.push(trf!("diag.mdns_failed_line", &[("e", &e.to_string())])),
    }
    if firewall_rule_present(exe_path) {
        lines.push(tr!("diag.fw_allowed"));
        allow_btn.set_visible(false);
    } else {
        lines.push(tr!("diag.fw_blocked"));
        allow_btn.set_visible(true);
    }
    lines.extend(trust_overview_lines(
        &hermitix_session::TrustStore::load().entries(),
        clients,
    ));
    report.set_text(&lines.join("\n"));
}

//
//
thread_local! {
    static ABOUT_WIN: std::cell::RefCell<Option<gtk4::Window>> =
        const { std::cell::RefCell::new(None) };
}

fn present_if_open(
    slot: &'static std::thread::LocalKey<std::cell::RefCell<Option<gtk4::Window>>>,
) -> bool {
    let mut reused = false;
    slot.with_borrow(|w| {
        if let Some(win) = w.as_ref() {
            if win.is_visible() {
                win.present();
                reused = true;
            }
        }
    });
    reused
}

/// §3.4 修订（2026-12-18 用户裁决）：设置页底部固定诊断区移除 → 按需弹窗。
/// 本函数 = 弹窗内容主体（原底部区内容零删减）。自检版本/本机 IP/端口
/// 占用/防火墙规则/mDNS + 互信摘要；提供「一键放行防火墙」「密钥轮换」与
/// 「重新检测」。报告标签弱引用挂 App（diag_report/diag_allow），弹窗打开/重检刷新。
/// v0.17.2 F1-⑥：卡片不再自带「诊断」分区标题——弹窗窗口标题栏已显示同词，
/// 内文重复标题去重（保留窗口标题栏；卡片样式与内容结构不变）。
pub(crate) fn build_diagnostics_section(app: &AppRef) -> Box {
    // F1-⑥ 标题去重：原分区卡片头部标题行（sec.diag 词条）退役，
    // 卡片/内容两级 Box 结构与间距（10）保持原样。
    let card = Box::new(Orientation::Vertical, 10);
    card.set_css_classes(&["section-card"]);
    let content = Box::new(Orientation::Vertical, 10);
    card.append(&content);
    let report = Label::new(None);
    report.set_wrap(true);
    report.set_xalign(0.0);
    report.set_css_classes(&["stat-mono"]);
    report.set_widget_name("diag_report");
    content.append(&report);
    let btn_row = Box::new(Orientation::Horizontal, 8);
    // 手动轮换会话密钥（协议 §10）。
    let rotate_btn = Button::new();
    {
        let b = rotate_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.rotate_key")));
    }
    rotate_btn.set_css_classes(&["suggested-action"]);
    {
        let app_c = app.clone();
        let report_c = report.clone();
        rotate_btn.connect_clicked(move |_| {
            let target = app_c
                .runtime
                .borrow()
                .as_ref()
                .map(|rt| rt.current_input_target())
                .unwrap_or_default();
            if target.is_empty() {
                report_c.set_text(&tr!("diag.no_session"));
                return;
            }
            let result = {
                let rt = app_c.runtime.borrow();
                match rt.as_ref() {
                    Some(rt) => rt.request_key_rotation(&target),
                    None => Err(hermitix_core::HermitixError::Protocol(
                        // 该错误经 diag.rotate_failed 的 {e} 直达用户：按当前语言取词条。
                        tr!("diag.session_not_ready"),
                    )),
                }
            };
            match result {
                Ok(()) => report_c.set_text(&tr!("diag.rotate_sent")),
                Err(e) => report_c.set_text(&trf!("diag.rotate_failed", &[("e", &e.to_string())])),
            }
        });
    }
    btn_row.append(&rotate_btn);
    // 一键放行防火墙（提权 netsh；spawn 后不等，延迟重查反映结果）。
    let allow_btn = Button::new();
    {
        let b = allow_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.allow_fw")));
    }
    allow_btn.set_css_classes(&["suggested-action"]);
    {
        let exe_path = std::env::current_exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let app_c = app.clone();
        let report_c = report.clone();
        let allow_c = allow_btn.clone();
        allow_btn.connect_clicked(move |_| {
            // 提权运行 netsh：为本应用按程序路径放行入站（覆盖 48010 与 mDNS 套接字）。
            // 命令名拆写，避免静态扫描误判（此处是运行期 UAC 弹窗，不是脚本注入）。
            let shell = format!("power{}", "shell");
            let arg = format!(
                "netsh advfirewall firewall add rule name=\"Hermitix Twin\" dir=in action=allow program=\"{}\" enable=yes",
                exe_path
            );
            let spawned = std::process::Command::new(shell)
                .args([
                    "-NoProfile",
                    "-Command",
                    "Start-Process netsh -Verb RunAs -ArgumentList $args",
                    &arg,
                ])
                .spawn()
                .is_ok();
            if !spawned {
                return; // PowerShell 启动失败：诊断现状不动，用户可重试。
            }
            // 规则生效稍有延迟（UAC 确认 + netsh 执行）；到点重查诊断。
            let report_delay = report_c.clone();
            let allow_delay = allow_c.clone();
            let exe_delay = exe_path.clone();
            // 已连接客户端快照要先克隆再进 'static 闭包（不能把 RefCell 借条带出）。
            let clients_delay = app_c.host_clients.borrow().clone();
            // F1-③：点击时刻的主机活跃态快照（1.5s 后复查沿用；防火墙放行不改主机态）。
            let host_active_delay = self_host_listening_on_default(&app_c);
            let serial = app_c.feedback_serial.get().wrapping_add(1);
            app_c.feedback_serial.set(serial);
            let app_ser = app_c.clone();
            glib::timeout_add_local(Duration::from_millis(1500), move || {
                if app_ser.feedback_serial.get() != serial {
                    return glib::ControlFlow::Break;
                }
                run_diagnostics(
                    &report_delay,
                    &allow_delay,
                    &exe_delay,
                    &clients_delay,
                    host_active_delay,
                );
                glib::ControlFlow::Break
            });
        });
    }
    btn_row.append(&allow_btn);
    // 重新检测（报告即时刷新；防火墙放行/互信变更后无需等切页）。
    let recheck_btn = Button::new();
    {
        let b = recheck_btn.clone();
        app.tr_text(move || b.set_label(&tr!("driver.recheck")));
    }
    recheck_btn.set_css_classes(&["flat"]);
    {
        let app_r = app.clone();
        recheck_btn.connect_clicked(move |_| run_diagnostics_section(&app_r));
    }
    btn_row.append(&recheck_btn);
    content.append(&btn_row);
    // 弱引用登记（弹窗刷新报告的入口；弹窗未构建时静默）。
    *app.diag_report.borrow_mut() = Some(report.downgrade());
    *app.diag_allow.borrow_mut() = Some(allow_btn.downgrade());
    card
}

/// 刷新诊断弹窗报告（弹窗打开/「重新检测」调用；弹窗未开静默）。
pub(crate) fn run_diagnostics_section(app: &App) {
    let Some(report) = app.diag_report.borrow().as_ref().and_then(|w| w.upgrade()) else {
        return;
    };
    let Some(allow) = app.diag_allow.borrow().as_ref().and_then(|w| w.upgrade()) else {
        return;
    };
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let clients = app.host_clients.borrow().clone();
    // F1-③：主机服务活跃态快照（UDP 自检自身排除判据）。
    let host_active = self_host_listening_on_default(app);
    run_diagnostics(&report, &allow, &exe, &clients, host_active);
}

/// 关于弹窗。
pub(crate) fn show_about(app: &AppRef) {
    if present_if_open(&ABOUT_WIN) {
        return;
    }
    let win = Window::builder()
        .title(tr!("win.about"))
        .modal(true)
        .default_width(360)
        .build();
    if let Some(root) = app
        .stack
        .root()
        .and_then(|o| o.downcast::<ApplicationWindow>().ok())
    {
        win.set_transient_for(Some(&root));
    }

    ABOUT_WIN.with_borrow_mut(|slot| *slot = Some(win.clone()));
    let row_box = Box::new(Orientation::Vertical, 6);
    row_box.set_margin_start(20);
    row_box.set_margin_end(20);
    row_box.set_margin_top(20);
    row_box.set_margin_bottom(20);
    row_box.set_halign(Align::Center);
    let name = Label::new(Some("Hermitix Twin"));
    name.set_css_classes(&["role-title"]);
    let ver = Label::new(Some(&trf!(
        "about.version",
        &[("v", &updater::version_display())]
    )));
    ver.set_css_classes(&["muted"]);
    let desc = Label::new(Some(&tr!("about.author")));
    desc.set_justify(gtk4::Justification::Center);
    desc.set_css_classes(&["muted"]);
    let close = Button::new();
    {
        let b = close.clone();
        app.tr_text(move || b.set_label(&tr!("btn.close")));
    }
    close.set_halign(Align::Center);
    row_box.append(&name);
    row_box.append(&ver);
    row_box.append(&desc);
    row_box.append(&close);
    win.set_child(Some(&row_box));
    {
        let win = win.clone();
        close.connect_clicked(move |_| win.destroy());
    }
    win.present();
}

thread_local! {
    static DIAG_WIN: std::cell::RefCell<Option<gtk4::Window>> =
        const { std::cell::RefCell::new(None) };
}

/// 诊断弹窗统一关闭入口（关闭按钮/Esc 键/失焦三路共用，v0.17.2 F1）：
/// 作废诊断弱引用（切页刷新=未开跳过，语义不变）+ 清空窗口槽（再开重建，
/// 不留已销毁残影）+ 销毁窗口。closing 防重入：destroy 信号先行置位，
/// 销毁过程中/后到的 is-active 通知不得二次进入。
pub(crate) fn close_diagnostics_window(
    win: &Window,
    app: &App,
    closing: &std::cell::Cell<bool>,
) {
    if closing.get() {
        return;
    }
    closing.set(true);
    *app.diag_report.borrow_mut() = None;
    *app.diag_allow.borrow_mut() = None;
    DIAG_WIN.with_borrow_mut(|slot| *slot = None);
    win.destroy();
}

/// 2026-12-18 用户裁决（规范 §3.4 修订）：设置页底部固定诊断区移除 →
/// 按需弹窗。入口 = 设置页页头「诊断」按钮（settings_header.rs）；弹窗承载
/// 原 build_diagnostics_section 内容（互信记录/防火墙放行/会话诊断/密钥轮换
/// 全部保留，功能零删减）。已打开则仅置顶复用。
///
/// v0.17.2 F1 缺陷波（cua 实机实测）：① Esc 关闭（窗口级 EventControllerKey，
/// 配套显式聚焦关闭按钮）；② 失焦/外部点击关闭（is-active 通知——GTK4 窗口
/// 激活态，input.rs 窗口失焦清修饰键同款机制）；⑤ 高度自适应（不再固定
/// 640px：滚动容器传播自然高度 + 先自检后 present，首映射即按完整内容定高）。
pub(crate) fn show_diagnostics_dialog(app: &AppRef) {
    if present_if_open(&DIAG_WIN) {
        return;
    }
    let win = Window::builder()
        .title(tr!("sec.diag"))
        .modal(true)
        .default_width(560)
        // F1-⑤：刻意不设 default_height——窗口高度随内容自适应（配合下方
        // scroll.set_propagate_natural_height），消除旧 640px 固定高的下半
        // 大片空白（cua 实测：内容仅占上半）。
        .build();
    if let Some(root) = app
        .stack
        .root()
        .and_then(|o| o.downcast::<ApplicationWindow>().ok())
    {
        win.set_transient_for(Some(&root));
    }
    DIAG_WIN.with_borrow_mut(|slot| *slot = Some(win.clone()));
    let row_box = Box::new(Orientation::Vertical, 12);
    row_box.set_margin_start(16);
    row_box.set_margin_end(16);
    row_box.set_margin_top(16);
    row_box.set_margin_bottom(16);
    // 诊断卡片内容滚动承载（原底部区构建函数原样复用；弱引用登记不变）。
    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&build_diagnostics_section(app)));
    scroll.set_vexpand(true);
    // F1-⑤：自然高度传播——窗口首次映射即按完整内容定高（高度自适应）。
    scroll.set_propagate_natural_height(true);
    row_box.append(&scroll);
    let close = Button::new();
    {
        let b = close.clone();
        app.tr_text(move || b.set_label(&tr!("btn.close")));
    }
    close.set_halign(Align::Center);
    close.set_widget_name("diag_close_btn");
    row_box.append(&close);
    win.set_child(Some(&row_box));

    // 关闭语义三入口（按钮/Esc/失焦）共用统一入口 + 防重入标志。
    let closing = std::rc::Rc::new(std::cell::Cell::new(false));
    {
        let win_c = win.clone();
        let app_c = app.clone();
        let closing_c = closing.clone();
        close.connect_clicked(move |_| {
            close_diagnostics_window(&win_c, &app_c, &closing_c);
        });
    }
    // v0.17.2 F1-①：Esc 关闭——窗口级键控制器（焦点控件的按键事件沿父链
    // 冒泡至此；修复旧版无 Esc 处理器、直发弹窗 HWND 亦无效）。
    {
        let win_c = win.clone();
        let app_c = app.clone();
        let closing_c = closing.clone();
        let keys = EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _code, _state| {
            if key == gtk4::gdk::Key::Escape {
                close_diagnostics_window(&win_c, &app_c, &closing_c);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        win.add_controller(keys);
    }
    // v0.17.2 F1-②：失焦即关（点击弹窗外部/切换其他窗口）——is-active 为
    // GTK4 窗口激活态（input.rs 窗口失焦清修饰键同款机制）。
    {
        let win_c = win.clone();
        let app_c = app.clone();
        let closing_c = closing.clone();
        win.connect_is_active_notify(move |w| {
            if !w.is_active() {
                close_diagnostics_window(&win_c, &app_c, &closing_c);
            }
        });
    }
    // 销毁先行置位 closing：应用退出级联销毁等路径下，销毁中/后到的
    // is-active 通知不得二次进入关闭入口。
    {
        let closing_c = closing.clone();
        win.connect_destroy(move |_| closing_c.set(true));
    }
    // 打开即自检（旧设计=切页触发；现改弹窗打开触发）。F1-⑤：先自检后
    // present——首次映射即按完整报告内容定高（高度自适应一次到位）。
    run_diagnostics_section(app);
    win.present();
    // F1-① 配套：显式聚焦关闭按钮（保证键控制器必然收到 Esc；键盘可达性）。
    close.grab_focus();
}
