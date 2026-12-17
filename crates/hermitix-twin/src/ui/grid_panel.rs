//! grid_panel（P10 规范 v2 §3.0/§3.1 · 二期②e）：AppTile 应用网格页——两级导航第二级。
//!
//! 流程（②e 修正契约，三端统一）：
//! 1. 客户端连接发起（connect_to_host）→ grid_pending 置位；
//! 2. 握手成功（Secured）→ 切到本页（视频页保持隐藏；管线已随 start_client 上线、
//!    主机缺采桌面 = startMedia 立即，契约第 1/4 条）；
//! 3. Phase::Watching → 发起 ListApps 查询（指令通道在握手线程注册后必在线；
//!    Secured 早于 command_handle 注册，故查询挂在此处而非 Secured）；
//!    成功 → 重建网格（桌面磁贴首位 + 目录每条目一磁贴）；失败/超时（5s，与②b
//!    同口径）→ 自动进流化页 + 状态药丸「应用目录不可用，已直接串流桌面」（不阻塞）；
//! 4. 点磁贴 → CaptureTarget(app_id)（start_app 先；B 启动语义 = 主机附加或
//!    启动 + 等窗）→ 回执照旧受理 → 才进 enter_watch_page（showStreaming 后；
//!    ②c live 已证流中切源安全）；拒收/超时（15s，GRID_LAUNCH_TIMEOUT_SECS）/
//!    发送失败 → 状态提示驻留 + 留网格页不起流。
//!
//! 磁贴形态（v1，§3.1）：首字母占位砖（accent-dim 底 + 大首字，色值取
//! theme::current_palette——与②d apps_panel 同款纪律，不硬编码）+ 名称下方；
//! 桌面磁贴 = 显示器图标砖（保留 id = CAPTURE_TARGET_DESKTOP，即现有整屏串流
//! 行为）。网格列数自适应 2-6、radius 14、间距 12（规范既有值）。远程封面
//! = 待验证 V1 + artwork 传输协议缺；运行点 = AppEntry 无 running 字段——两者
//! 均 backlog 不做。
//!
//! 回执路由口径与客户端分发同构（hermitix-client dispatch.rs）：payload 数组 =
//! ②b 目录；带 app_id 对象 = ②c 回执 echo（受理/拒收由 outcome 定性，两者都带
//! payload——拒收无 payload 会被「消费即弃」丢弃）。
use super::*;

use hermitix_core::{AppEntry, HostCommandReport, CAPTURE_TARGET_DESKTOP};

/// 目录查询回执等待上限（秒）：②b 口径（hermitix-client LIST_APPS_TIMEOUT
/// 同值 5s）。
const GRID_ACK_TIMEOUT_SECS: u64 = 5;

/// 启动回执等待上限（秒）：B 启动语义下主机附加或启动 + 等窗 ≤10s
///（hostcmd LAUNCH_WINDOW_TIMEOUT）+ 5s 余量；与 hermitix-client
/// START_APP_TIMEOUT 同口径。
const GRID_LAUNCH_TIMEOUT_SECS: u64 = 15;

/// 应用磁贴砖边长（px）：v1 首字母占位砖（§3.1；横版封面对待 V1 校准）。
const GRID_BRICK_PX: i32 = 88;

/// 磁贴宽度请求（px）：砖 + 名称下方；FlowBox 单行列数自适应 2-6。
const GRID_TILE_W: i32 = 132;

/// 磁贴砖内容（§3.1 v1 形态）：桌面 = 显示器图标；应用条目 = 首字母占位。
enum GridBrick {
    DesktopIcon,
    Letter(char),
}

/// 占位砖首字：名称首字符、空名回落「·」——与②d apps_panel 占位砖同口径。
pub(crate) fn grid_initial(name: &str) -> char {
    name.chars().next().unwrap_or('·')
}

/// 回执 payload 路由（纯函数，单测钉死形状）：数组 = ②b 目录；带 app_id
/// 对象 = ②c echo；无 payload/不识别形状 = 不归网格（走通用「主机指令」路径）。
#[derive(Debug, PartialEq)]
pub(crate) enum GridRoute {
    NotGrid,
    Catalog(usize),
    LaunchEcho(String),
}

pub(crate) fn grid_route_payload(payload: Option<&str>) -> GridRoute {
    let Some(payload) = payload else {
        return GridRoute::NotGrid;
    };
    if let Ok(entries) = serde_json::from_str::<Vec<AppEntry>>(payload) {
        return GridRoute::Catalog(entries.len());
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(payload) {
        if let Some(app_id) = value.get("app_id").and_then(|v| v.as_str()) {
            return GridRoute::LaunchEcho(app_id.to_string());
        }
    }
    GridRoute::NotGrid
}

/// 安装网格页 CSS（显示级一次性，APPLICATION 档与 theme.rs/apps_panel 相同）。
///
/// 只含本文件专用类：`.app-grid-brick` 占位砖（accent-dim 底 = brand_200，
/// §3.1）与 `.app-grid-letter`/`.app-grid-icon` 前景。色值取
/// [`theme::current_palette`]——与 §1 色板同源，不做第二份硬编码色板
/// （范围纪律：本任务不改 theme.rs 本体，与②d 同款）。
fn ensure_grid_css() {
    static INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if INSTALLED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    let p = theme::current_palette();
    let css_text = format!(
        ".app-grid-brick {{ background-color: {c}; border-radius: 14px; }} \
         .app-grid-letter {{ font-size: 36px; font-weight: 700; color: {t}; }} \
         .app-grid-icon {{ color: {t}; }}",
        c = p.brand_200,
        t = p.text_1,
    );
    let css = CssProvider::new();
    css.load_from_data(&css_text);
    style_context_add_provider_for_display(
        &display,
        &css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// 单个应用磁贴（§3.1 v1 形态）：占位砖/桌面图标砖 + 名称下方。widget_name
/// = app_id（桌面磁贴 = CAPTURE_TARGET_DESKTOP），child_activated 取 id 发起。
fn build_grid_tile(app_id: &str, name: &str, brick: GridBrick) -> FlowBoxChild {
    let child = FlowBoxChild::new();
    // 磁贴自然高度封顶（同首页 host_tile 口径：砖块观感，不被格高拉伸）。
    child.set_valign(Align::Start);
    let tile = Box::new(Orientation::Vertical, 8);
    tile.set_valign(Align::Start);
    tile.set_width_request(GRID_TILE_W);
    let brick_box = Box::new(Orientation::Vertical, 0);
    brick_box.set_size_request(GRID_BRICK_PX, GRID_BRICK_PX);
    brick_box.set_halign(Align::Center);
    brick_box.set_css_classes(&["app-grid-brick"]);
    match brick {
        GridBrick::DesktopIcon => {
            let img = Image::from_icon_name("computer-symbolic");
            img.set_pixel_size(40);
            img.set_halign(Align::Center);
            img.set_valign(Align::Center);
            img.set_hexpand(true);
            img.set_vexpand(true);
            img.set_css_classes(&["app-grid-icon"]);
            brick_box.append(&img);
        }
        GridBrick::Letter(ch) => {
            let letter = Label::new(Some(&ch.to_string()));
            letter.set_halign(Align::Center);
            letter.set_valign(Align::Center);
            letter.set_hexpand(true);
            letter.set_vexpand(true);
            letter.set_css_classes(&["app-grid-letter"]);
            brick_box.append(&letter);
        }
    }
    tile.append(&brick_box);
    let name_label = Label::new(Some(name));
    name_label.set_css_classes(&["tile-name"]);
    name_label.set_xalign(0.5);
    name_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    name_label.set_width_request(GRID_TILE_W);
    tile.append(&name_label);
    child.set_child(Some(&tile));
    child.set_widget_name(app_id);
    child.set_tooltip_text(Some(name));
    child
}

/// 网格页（两级导航第二级，§3.0）：页头工具行（治理 wave G2：单行 16px 标题
/// + 主机名 + 出口，≤40px）+ 状态行（独立功能行：长错误文案不被带高截断，
/// R2）+ 磁贴网格（可滚动）。页在 app_build 注册进 stack（PAGE_GRID）；
/// 内容随目录回执重建（[`App::render_app_catalog`]）。
pub(crate) fn build_grid_page(app: &AppRef) -> gtk4::Widget {
    ensure_grid_css();
    let page = Box::new(Orientation::Vertical, 12);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(20);

    // ---- 页头工具行（G2 L2）：标题 + 主机名 + 列表页出口，同排单行 ----
    let head = Box::new(Orientation::Horizontal, 10);
    head.append(&page_header(app, "grid.title"));
    let spacer = Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    head.append(&spacer);
    app.grid_host.set_css_classes(&["muted"]);
    app.grid_host.set_valign(Align::Center);
    app.grid_host.set_xalign(1.0);
    app.grid_host.set_max_width_chars(28);
    app.grid_host.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    head.append(&app.grid_host);
    // G1 禁止死胡同（R2）：壳收束后网格页须留常驻列表页出口——与流化页
    // overlay gear 同形态同语义（会话后台继续；复用既有词条键，零新增文案）。
    let gear = Button::from_icon_name("emblem-system-symbolic");
    gear.set_css_classes(&["flat"]);
    gear.set_tooltip_text(Some(&tr!("tip.stream_settings")));
    {
        let app_g = app.clone();
        gear.connect_clicked(move |_| app_g.switch_nav_page(PAGE_SET));
    }
    head.append(&gear);
    page.append(&head);

    // ---- 状态行：查询中/空目录提示/启动失败原因（错误档驻留，§3.5）----
    app.grid_status.set_xalign(0.0);
    app.grid_status.set_wrap(true);
    app.grid_status.set_css_classes(&["muted"]);
    app.grid_status.set_visible(false);
    page.append(&app.grid_status);

    // ---- 磁贴网格（§3.1）：列数自适应 2-6、间距 12；目录可能很长 → 滚动 ----
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .propagate_natural_height(false)
        .build();
    let flow = app.grid_flow.clone();
    flow.set_selection_mode(SelectionMode::Single);
    flow.set_max_children_per_line(6);
    flow.set_min_children_per_line(2);
    flow.set_row_spacing(12);
    flow.set_column_spacing(12);
    flow.set_homogeneous(false);
    {
        let app = app.clone();
        let flow_cb = flow.clone();
        // child-activated 只由用户交互触发（同首页磁贴口径）。
        flow.connect_child_activated(move |_, child| {
            let id = child.widget_name();
            if id.is_empty() {
                return;
            }
            // 点击即发起语义：不留选中态（选中视觉归会话 chip/首页磁贴）。
            flow_cb.unselect_all();
            let id = id.to_string();
            app.launch_grid_app(&id);
        });
    }
    scroll.set_child(Some(&flow));
    page.append(&scroll);
    page.into()
}

impl App {
    /// ②e：显示网格页（Secured/Phase::Watching 调用）：切页 + 清砖 + 状态行复位。
    ///
    /// grid_pending 只在客户端连接路径置位（connect_to_host）；主机侧 Secured
    /// 永不进网格分支。重复调用幂等（Secured 与 Phase::Watching 各一次）。
    pub(crate) fn show_grid_page(&self) {
        ensure_grid_css();
        let serial = self.grid_serial.get().wrapping_add(1);
        self.grid_serial.set(serial);
        *self.grid_launching.borrow_mut() = None;
        while let Some(child) = self.grid_flow.first_child() {
            self.grid_flow.remove(&child);
        }
        self.grid_status.set_css_classes(&["muted"]);
        self.grid_status.set_text(&tr!("grid.querying"));
        self.grid_status.set_visible(true);
        let host = self
            .selected_host
            .borrow()
            .as_ref()
            .map(|d| d.name.clone())
            .unwrap_or_default();
        self.grid_host.set_text(&host);
        self.header_status.set_text(&tr!("status.grid_picking"));
        self.page.set(PAGE_GRID);
        self.stack.set_visible_child_name(PAGE_GRID);
        self.sync_nav_selection();
        self.sync_session_chip();
        self.sync_shell_chrome(); // G1：进网格页（窗口态）→ 收三层带（L3 整壳隐藏）。
    }

    /// ②e：发起目录查询（ListApps）。发送失败/无运行时会话 = 立即降级；
    /// 回执等待 5s（②b 同口径），超时 = 旧主机/异常 → 降级直接串流桌面。
    pub(crate) fn query_app_catalog(&self) {
        let target = self.input_target.borrow().clone();
        let sent = match self.runtime.borrow().as_ref() {
            Some(rt) => rt
                .send_host_command(HostCommand::ListApps, &target)
                .map_err(|e| e.to_string()),
            None => Err(tr!("status.session_not_established")),
        };
        if let Err(e) = sent {
            tracing::warn!("②e：ListApps 发送失败：{e}");
            self.grid_fallback_to_desktop();
            return;
        }
        let serial = self.grid_serial.get();
        let Some(app) = self.self_ref.borrow().clone() else {
            return;
        };
        glib::timeout_add_local(Duration::from_secs(GRID_ACK_TIMEOUT_SECS), move || {
            // 世代不符 = 被更新的查询/回执顶替；流程已解 = 无需降级。
            if app.grid_serial.get() != serial || !app.grid_pending.get() {
                return glib::ControlFlow::Break;
            }
            tracing::warn!("②e：ListApps 回执超时 → 降级直接串流桌面");
            app.grid_fallback_to_desktop();
            glib::ControlFlow::Break
        });
    }

    /// ②e 降级：目录不可用（旧主机/超时/异常）→ 自动进流化页（主机缺省采
    /// 桌面）+ 状态药丸（信息档，不阻塞用户——契约第 4 条）。
    pub(crate) fn grid_fallback_to_desktop(&self) {
        self.grid_pending.set(false);
        let serial = self.grid_serial.get().wrapping_add(1);
        self.grid_serial.set(serial);
        *self.grid_launching.borrow_mut() = None;
        self.enter_watch_page();
        self.grid_apply_window_mode();
        self.show_status_pill(&tr!("grid.fallback_pill"), false);
    }

    /// ②e：HostCommandReport 网格路由。返回 true = 已被网格流消费（不落通用
    /// 「主机指令」状态行）。仅网格流激活时路由；payload 形状口径与客户端
    /// 分发同构（[`grid_route_payload`]）。
    pub(crate) fn route_grid_report(&self, report: &HostCommandReport) -> bool {
        if !self.grid_pending.get() {
            return false;
        }
        match grid_route_payload(report.payload.as_deref()) {
            GridRoute::NotGrid => false,
            GridRoute::Catalog(_) => {
                let entries: Vec<AppEntry> =
                    serde_json::from_str(report.payload.as_deref().unwrap_or("[]"))
                        .unwrap_or_default();
                self.render_app_catalog(&entries);
                true
            }
            GridRoute::LaunchEcho(app_id) => self.on_capture_target_report(report, &app_id),
        }
    }

    /// ②e：目录回执消费 → 重建网格（桌面磁贴首位 + 每条目一磁贴）。
    fn render_app_catalog(&self, entries: &[AppEntry]) {
        let serial = self.grid_serial.get().wrapping_add(1); // 作废等待超时
        self.grid_serial.set(serial);
        while let Some(child) = self.grid_flow.first_child() {
            self.grid_flow.remove(&child);
        }
        // 桌面磁贴首位（§3.0：「桌面」入口 = 现有整屏串流行为；保留 id 语义）。
        self.grid_flow.append(&build_grid_tile(
            CAPTURE_TARGET_DESKTOP,
            &tr!("grid.desktop"),
            GridBrick::DesktopIcon,
        ));
        for entry in entries {
            self.grid_flow.append(&build_grid_tile(
                &entry.id,
                &entry.name,
                GridBrick::Letter(grid_initial(&entry.name)),
            ));
        }
        self.grid_flow.unselect_all();
        if entries.is_empty() {
            // 空目录：桌面磁贴仍可用；提示行说明加应用的位置（主机侧应用页）。
            self.grid_status.set_css_classes(&["muted"]);
            self.grid_status.set_text(&tr!("grid.empty"));
            self.grid_status.set_visible(true);
        } else {
            self.grid_status.set_visible(false);
        }
        logsink::push_ui(
            LogLevel::Info,
            &trf!(
                "grid.catalog_loaded",
                &[("n", &(entries.len() + 1).to_string())]
            ),
        );
    }

    /// ②e：点磁贴 → start_app（CaptureTarget；B 启动语义 = 主机附加或启动 +
    /// 等窗 ≤10s）→ 受理才进流化（修正契约第 3 条：start_app 先、showStreaming
    /// 后）。发送失败/拒收/超时 → 状态提示驻留 + 留网格页不起流。
    pub(crate) fn launch_grid_app(&self, app_id: &str) {
        if !self.grid_pending.get() {
            return; // 流程已解（降级/已进流化）：磁贴不再是发起入口
        }
        if self.grid_launching.borrow().is_some() {
            return; // 在途启动：忽略重复点击（单槽口径，后到覆盖先到）
        }
        let target = self.input_target.borrow().clone();
        let sent = match self.runtime.borrow().as_ref() {
            Some(rt) => rt
                .send_host_command(
                    HostCommand::CaptureTarget {
                        app_id: app_id.to_string(),
                    },
                    &target,
                )
                .map_err(|e| e.to_string()),
            None => Err(tr!("status.session_not_established")),
        };
        if let Err(e) = sent {
            self.grid_launch_failed(&trf!("grid.launch_send_failed", &[("e", &e)]));
            return;
        }
        *self.grid_launching.borrow_mut() = Some(app_id.to_string());
        self.grid_status.set_css_classes(&["muted"]);
        self.grid_status.set_text(&tr!("grid.launching"));
        self.grid_status.set_visible(true);
        // 回执等待 15s（GRID_LAUNCH_TIMEOUT_SECS：B 启动语义主机等窗 ≤10s +
        // 余量）：无应答 = 旧对端丢包/网络异常 → 驻留提示。
        let serial = self.grid_serial.get();
        let Some(app) = self.self_ref.borrow().clone() else {
            return;
        };
        glib::timeout_add_local(Duration::from_secs(GRID_LAUNCH_TIMEOUT_SECS), move || {
            if app.grid_serial.get() != serial
                || app.grid_launching.borrow().is_none()
                || !app.grid_pending.get()
            {
                return glib::ControlFlow::Break;
            }
            app.grid_launching.borrow_mut().take();
            app.grid_launch_failed(&tr!("grid.launch_timeout"));
            glib::ControlFlow::Break
        });
    }

    /// ②c 回执消费：受理 → 进流化页（showStreaming）；拒收 → 驻留提示 +
    /// 留网格页。返回 true = 已消费（echo 与在途 id 匹配）。
    fn on_capture_target_report(&self, report: &HostCommandReport, app_id: &str) -> bool {
        // 只消费与在途 id 匹配的 echo（防上一会话/上一点击的迟到回执串线）。
        if self.grid_launching.borrow().as_deref() != Some(app_id) {
            return false;
        }
        let serial = self.grid_serial.get().wrapping_add(1);
        self.grid_serial.set(serial);
        *self.grid_launching.borrow_mut() = None;
        match report.outcome {
            HostCommandOutcome::Accepted => {
                // start_app 已受理（主机采集源已切）→ 此刻才 showStreaming。
                self.grid_pending.set(false);
                self.enter_watch_page();
                self.grid_apply_window_mode();
            }
            HostCommandOutcome::Unsupported => {
                // 拒收 = 应用未运行/无可见窗口/id 不存在等 → 驻留提示不起流。
                let detail = if report.detail.trim().is_empty() {
                    tr!("grid.launch_rejected")
                } else {
                    report.detail.clone()
                };
                self.grid_launch_failed(&trf!("grid.launch_failed", &[("e", &detail)]));
            }
        }
        true
    }

    /// 按设置应用「自动进入流化模式」（既有入口 app_panel.rs；其 receiver 是
    /// &AppRef，这里从 self_ref 取 Rc 克隆转发）。
    fn grid_apply_window_mode(&self) {
        if let Some(app_rc) = self.self_ref.borrow().clone() {
            app_rc.apply_window_mode_on_connect();
        }
    }

    /// 启动失败（拒收/超时/发送失败）→ 状态提示驻留 + 留网格页不起流。
    /// 双落点（§3.5）：页内状态行（错误档）+ 错误药丸（驻留到下一次操作）。
    fn grid_launch_failed(&self, text: &str) {
        self.grid_status.set_css_classes(&["error-text"]);
        self.grid_status.set_text(text);
        self.grid_status.set_visible(true);
        self.show_status_pill(text, true);
        logsink::push_ui(LogLevel::Warn, text);
    }
}

/// 调试专用视觉 QA（HT_UI_SHOT=grid/gridpill，P10 截图同族）：网格页渲染
/// 合成目录（4 条目 + 桌面磁贴）；with_pill = 叠加降级状态药丸（信息档 3.5s
/// 自隐，4s 再唤起一次拉长 BitBlt 截图可见窗口）。release 构建整体剔除
/// （与 app_build HT_UI_SHOT 钩子同纪律）。
#[cfg(debug_assertions)]
pub(crate) fn debug_render_grid_shot(app: &AppRef, with_pill: bool) {
    app.show_grid_page();
    let host_demo = String::from("HERMITIX-QA");
    app.grid_host.set_text(&host_demo);
    let demo = vec![
        AppEntry {
            id: "app-qa-1".into(),
            name: "Notepad".into(),
            command: None,
            working_dir: None,
            exe_path: "C:\\Windows\\System32\\notepad.exe".into(),
            window_title_hint: None,
            artwork_path: None,
        },
        AppEntry {
            id: "app-qa-2".into(),
            name: "Calculator".into(),
            command: None,
            working_dir: None,
            exe_path: "C:\\Windows\\System32\\calc.exe".into(),
            window_title_hint: None,
            artwork_path: None,
        },
        AppEntry {
            id: "app-qa-3".into(),
            name: "Paint".into(),
            command: None,
            working_dir: None,
            exe_path: "C:\\Windows\\System32\\mspaint.exe".into(),
            window_title_hint: None,
            artwork_path: None,
        },
        AppEntry {
            id: "app-qa-4".into(),
            name: "Edge".into(),
            command: None,
            working_dir: None,
            exe_path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe".into(),
            window_title_hint: None,
            artwork_path: None,
        },
    ];
    app.render_app_catalog(&demo);
    if with_pill {
        let text = tr!("grid.fallback_pill");
        app.show_status_pill(&text, false);
        let app2 = app.clone();
        glib::timeout_add_seconds_local(4, move || {
            app2.show_status_pill(&text, false);
            glib::ControlFlow::Break
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_initial_letter_matches_apps_panel_rule() {
        // 与②d apps_panel 占位砖同口径：名称首字符、空名回落「·」。
        assert_eq!(grid_initial("Notepad"), 'N');
        assert_eq!(grid_initial("画图"), '画');
        assert_eq!(grid_initial(""), '·');
    }

    #[test]
    fn grid_route_payload_shapes_lock() {
        // ②b 目录 = 数组；②c echo = {"app_id"}；无 payload/不识别 = 不归网格。
        let catalog = serde_json::json!([
            { "id": "app-1", "name": "A", "exe_path": "C:\\a.exe" },
            { "id": "app-2", "name": "B", "exe_path": "C:\\b.exe" }
        ])
        .to_string();
        assert_eq!(grid_route_payload(Some(&catalog)), GridRoute::Catalog(2));
        let echo = serde_json::json!({ "app_id": "desktop" }).to_string();
        assert_eq!(
            grid_route_payload(Some(&echo)),
            GridRoute::LaunchEcho("desktop".into())
        );
        assert_eq!(grid_route_payload(None), GridRoute::NotGrid);
        assert_eq!(
            grid_route_payload(Some("{\"reboot\":true}")),
            GridRoute::NotGrid
        );
    }
}
