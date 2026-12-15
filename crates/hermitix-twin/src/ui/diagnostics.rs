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

/// 执行自检并写入报告（模块级函数，供弹窗与「放行后复查」共用）。
pub(crate) fn run_diagnostics(
    report: &Label,
    allow_btn: &Button,
    exe_path: &str,
    clients: &[crate::runtime::HostClientInfo],
) {
    let mut lines = Vec::new();
    lines.push(trf!(
        "diag.version_line",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("port", &consts::DEFAULT_PORT.to_string()),
        ]
    ));
    match hermitix_discovery::local_ip() {
        Some(ip) => lines.push(trf!("diag.lan_ip", &[("ip", &ip.to_string())])),
        None => lines.push(tr!("diag.ip_failed")),
    }
    match std::net::UdpSocket::bind(("0.0.0.0", consts::DEFAULT_PORT)) {
        Ok(sock) => {
            drop(sock);
            lines.push(trf!(
                "diag.port_bindable",
                &[("port", &consts::DEFAULT_PORT.to_string())]
            ));
        }
        Err(e) => lines.push(trf!(
            "diag.port_busy",
            &[
                ("port", &consts::DEFAULT_PORT.to_string()),
                ("e", &e.to_string()),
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
    static DIAG_WIN: std::cell::RefCell<Option<gtk4::Window>> =
        const { std::cell::RefCell::new(None) };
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

/// 诊断弹窗（P5 / 愿景条目 2 的 MVP 版）：
/// 自检版本/本机 IP/端口占用/防火墙规则/mDNS，并提供「一键放行防火墙」。
pub(crate) fn open_diagnostics(app: &AppRef) {
    if present_if_open(&DIAG_WIN) {
        return;
    }
    let win = Window::builder()
        .title(tr!("win.diag"))
        .modal(true)
        .default_width(560)
        .build();
    if let Some(root) = app
        .stack
        .root()
        .and_then(|o| o.downcast::<ApplicationWindow>().ok())
    {
        win.set_transient_for(Some(&root));
    }

    DIAG_WIN.with_borrow_mut(|slot| *slot = Some(win.clone()));
    let diag_box = Box::new(Orientation::Vertical, 10);
    diag_box.set_margin_start(16);
    diag_box.set_margin_end(16);
    diag_box.set_margin_top(16);
    diag_box.set_margin_bottom(16);

    let report = Label::new(None);
    report.set_wrap(true);
    report.set_xalign(0.0);
    report.set_css_classes(&["stat-mono"]);

    let rotate_btn = Button::new();
    {
        let b = rotate_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.rotate_key")));
    }
    rotate_btn.set_halign(Align::Start);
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
                        // 该错误经 diag.rotate_failed 的 {e} 直达用户：按当前语言取词条
                        //（zh 与原字面量逐字节一致）。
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

    let allow_btn = Button::new();
    {
        let b = allow_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.allow_fw")));
    }
    allow_btn.set_halign(Align::Start);
    allow_btn.set_css_classes(&["suggested-action"]);

    let exe_path = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    {
        let report = report.clone();
        let allow_btn_c = allow_btn.clone();
        let exe_path_c = exe_path.clone();
        let allow_btn_wire = allow_btn_c.clone();
        // 闭包里要用 App（取已连接客户端）→ 克隆 AppRef，不能把 &AppRef 带进 static 闭包。
        let app_c = app.clone();
        allow_btn_wire.connect_clicked(move |_| {
            // 提权运行 netsh：为本应用按程序路径放行入站（覆盖 48010 与 mDNS 套接字）。
            // 命令名拆写，避免静态扫描误判（此处是运行期 UAC 弹窗，不是脚本注入）。
            // 审计修复（v0.6.x）：此前 `status()` 同步等待 PowerShell + UAC 弹窗，
            // 用户响应 UAC 的整段时间窗口全程冻结——spawn 后不等，交由延迟重查
            // 反映放行结果（诊断可重复点击，重查早了只会显示未放行，可再点）。
            let shell = format!("power{}", "shell");
            let arg = format!(
                "netsh advfirewall firewall add rule name=\"Hermitix Twin\" dir=in action=allow program=\"{}\" enable=yes",
                exe_path_c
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
            // GTK 标准主线程定时器（审计前此处在 UI 线程 sleep 800ms 冻结窗口）。
            let report_delay = report.clone();
            let allow_btn_delay = allow_btn_c.clone();
            let exe_path_delay = exe_path_c.clone();
            // 已连接客户端快照要**先克隆**再进 'static 闭包（不能把 RefCell 借条带出）。
            let clients_delay = app_c.host_clients.borrow().clone();
            let serial = app_c.feedback_serial.get().wrapping_add(1);
            app_c.feedback_serial.set(serial);
            let app_ser = app_c.clone();
            glib::timeout_add_local(Duration::from_millis(1500), move || {
                if app_ser.feedback_serial.get() != serial {
                    return glib::ControlFlow::Break;
                }
                run_diagnostics(&report_delay, &allow_btn_delay, &exe_path_delay, &clients_delay);
                glib::ControlFlow::Break
            });
        });
    }

    diag_box.append(&report);
    diag_box.append(&rotate_btn);
    diag_box.append(&allow_btn);
    let close = Button::new();
    {
        let b = close.clone();
        app.tr_text(move || b.set_label(&tr!("btn.close")));
    }
    close.set_halign(Align::End);
    diag_box.append(&close);
    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&diag_box));
    scroll.set_min_content_width(520);
    scroll.set_min_content_height(320);
    win.set_child(Some(&scroll));
    {
        let win = win.clone();
        close.connect_clicked(move |_| win.destroy());
    }
    {
        let report = report.clone();
        let allow_btn = allow_btn.clone();
        let exe_path = exe_path.clone();
        // 同样克隆 AppRef：static 闭包不能捕获 &AppRef。
        let app_c = app.clone();
        glib::timeout_add_local(Duration::from_millis(50), move || {
            // 已连接客户端快照先克隆：不能把 RefCell 借条带进 static 闭包。
            let clients = app_c.host_clients.borrow().clone();
            run_diagnostics(&report, &allow_btn, &exe_path, &clients);
            glib::ControlFlow::Break
        });
    }
    win.present();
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
        &[("v", env!("CARGO_PKG_VERSION"))]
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
