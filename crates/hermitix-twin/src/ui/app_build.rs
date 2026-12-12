//! 主窗口装配（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! `build()` 组装窗口、导航与页面栈；页面本体在各自模块（ra_panel/watch_panel/devices_panel/settings_page）。
use super::*;

pub fn build(app: &Application, config: Config) {
    load_css();
    // 开机清扫陈旧的开机自启口令暂存文件 ✓（2026-12-12 补 ✓）：进程被杀/断电/崩溃
    // 不在任何清理 path 上 ✓ → tmp/autostart-pw-<pid>.txt 曾会**无限期滞留明文口令** ✗
    //（磁盘上躺着用户 Windows 登录口令 ✗）→ 启动时扫掉历史残留 ✓ 补上这条缝 ✓。
    crate::autostart::sweep_stale_password_files();
    register_local_icon_theme();
    let gtk_app = app.clone();
    let win = ApplicationWindow::builder()
        .application(app)
        .title("Hermitix Twin")
        // R-169 ✓：窗口尺寸走配置持久化（0 = 未设置 → 默认 1180×760 ✓ 最小窗红线不变 ✓）
        .default_width(if config.window_width > 0 {
            config.window_width as i32
        } else {
            1180
        })
        .default_height(if config.window_height > 0 {
            config.window_height as i32
        } else {
            760
        })
        // 硬性最小窗 ✓（2026-12-11 用户三要求之「布局合理性」✓）：
        // 旧实现只给 default_size ✗ → 用户可以把窗缩到内容不可用 ✗
        // （侧栏 188px + 标题栏 + 状态栏一挤 ✓ 主内容区被压没 ✗ —— 调研反模式第 6 条 ✓）。
        // 720×480 的取值依据 ✓：宽度扣掉**侧栏治理区间 208~240px** 仍余 480~512px
        // = 67%~71% ≥ 用户红线 60% ✓（2026-12-13 修 ✗：旧注释写「侧栏 188px」✓
        // 而代码里**根本没有 188 这个数** ✗ —— 那句话描述的是意图 ✓ 不是约束 ✗
        // → 与 R-116「已知错的数」同族 ✗ → 现已由 theme.rs 的 min/max-width 真落地 ✓）✓；
        // 高度扣掉标题栏 40px 与状态栏仍余 ~380px 给内容 ✓。
        .width_request(720)
        .height_request(480)
        .build();
    // CSD 架构（v0.4.9 引入 → v0.5.0 收口）：自绘窗口控制按钮（最小化/
    // 最大化/关闭）配对 GtkWindow 层 set_decorated(false)——原生标题栏与
    // 系统 □—× 一并去掉（v0.4.9 曾试 GdkToplevel 层单独关闭，实机未生效，
    // 导致原生按钮与自绘按钮「多了一份」，见 suppress_native_frame 文档）。
    // header 不注册为 titlebar（否则 decorated=false 时整体隐形），改为
    // 内容区顶部子件（见下方 shell 组装）。

    let stack = Stack::new();
    stack.set_transition_type(StackTransitionType::Crossfade);
    stack.set_vexpand(true);
    stack.set_hexpand(true);

    // ---- 内容区 / 底部状态栏分隔面板（先建控件：App 需持有它，供切换与拖拽共用）----
    // 日志区域打开时，日志面板是 Paned 的末端窗格：分隔条（sash）可手工拖动
    // 调整高度，窗口拉伸时长大的永远是内容区。
    let log_pane = Paned::new(Orientation::Vertical);
    log_pane.set_wide_handle(true); // 加宽 sash：拖高度更好抓
    log_pane.set_resize_start_child(true); // 窗口拉伸增量给内容区
    log_pane.set_resize_end_child(false); // 日志面板保持用户拖出的高度

    // 底部状态栏（v0.4.9 起）**恒可见**：不再随日志区域开关整体消失——
    // 折叠/展开按钮必须随时可达。日志区域的折叠态不再隐藏整个状态栏，
    // 改为仅折叠日志面板本身（面板在状态栏内部，见下方 append）。
    // 数据源 = logsink（tracing 事件 + UI 状态），发布版无控制台可查，
    // 这里是唯一的运行日志出口。
    let status_bar = Box::new(Orientation::Vertical, 4);
    status_bar.set_margin_start(12);
    status_bar.set_margin_end(12);
    status_bar.set_margin_bottom(8);
    status_bar.set_visible(true);
    let status_row = Box::new(Orientation::Horizontal, 8);

    let last_update_check = config.last_update_check;
    // App 构造会移走 config；日志区域初始可见性提前取样（状态栏恒在，
    // 仅日志面板据此决定初始折叠/展开）。
    let log_area_init = config.log_area_visible;
    // 统计行显隐初值同样提前取样（v0.5.4）：App 构造会移走 config。
    let show_stats_init = config.show_stats;
    let log_height = clamp_log_height(config.log_panel_height as i32);
    // 沉浸模式（v0.3.5）先建空壳容器：App 需要持有，观看页/HeaderBar 稍后往里装内容
    // （GTK 容器是共享堆对象，先建壳后填子件与后建再填等价）。
    let header_shell = HeaderBar::new();
    let watch_root_shell = Box::new(Orientation::Vertical, 8);
    let watch_title_row_shell = Box::new(Orientation::Horizontal, 10);
    let watch_controls_shell = Box::new(Orientation::Horizontal, 10);
    let immersive_hint_shell = Box::new(Orientation::Horizontal, 0);
    // P4 组合工具条：壳容器先建、内容后填（键鼠回传 send 闭包同模式）。
    // overlay = 浮层容器（App 持有，build_watch_page 装内容），
    // buttons = 八项固定集按钮容器（App 持有，折叠开关不问页面）。
    let combo_overlay_shell = Box::new(Orientation::Horizontal, 6);
    let combo_buttons_shell = Box::new(Orientation::Horizontal, 6);
    let app = Rc::new(App {
        config: RefCell::new(config),
        stack: stack.clone(),
        tx: RefCell::new(None),
        runtime: RefCell::new(None),
        advertiser: RefCell::new(None),
        discoverer: RefCell::new(None),
        devices: RefCell::new(Vec::new()),
        selected_host: RefCell::new(None),
        input_handle: RefCell::new(None),
        input_target: RefCell::new(format!("127.0.0.1:{}", consts::DEFAULT_PORT)),
        pending_monitor: RefCell::new(None),
        game_mode_on: Cell::new(false),
        game_exit_combo: RefCell::new(String::new()),
        page: Cell::new(PAGE_RA),
        connect_origin_page: Cell::new(PAGE_RA),
        host_mode: Cell::new(false),
        guide_card: Box::new(Orientation::Vertical, 10),
        guide_title: Label::new(None),
        guide_reason: Label::new(None),
        guide_steps: Label::new(None),
        guide_screen: gtk4::Picture::new(),
        guide_retry: Button::new(),
        guide_dismiss: Button::new(),
        guide_capture: Button::new(),
        guide_state: RefCell::new(None),
        host_pointer_hint: RefCell::new(None),
        pin_rotation_hint: Label::new(None),
        mirror_fill: std::cell::Cell::new(false),
        mirror_hint: Label::new(None),

        header_status: Label::new(None),
        session_role_status: Label::new(None),
        host_stats: Label::new(None),
        effective_encoder: Label::new(None),
        hdr_state: Label::new(None),

        ra_device_combo: ComboBoxText::new(),
        device_list: ListBox::new(),
        trusted_list: ListBox::new(),
        dev_select_hint: Label::new(None),
        trusted_snapshots: RefCell::new(Vec::new()),
        host_clients: RefCell::new(Vec::new()),
        client_error: Label::new(None),
        ra_pin_entry: Entry::new(),
        dev_pin_entry: Entry::new(),
        dev_connect_btn: Button::new(),
        connect_btn: Button::new(),
        connect_spinner: Spinner::new(),
        client_audio: CheckButton::new(),
        ra_disc_status: Label::new(None),
        ra_polls: Cell::new(0),
        ra_host_switch: Switch::new(),
        ra_host_code: Box::new(Orientation::Vertical, 8),
        ra_host_ident: Label::new(None),
        ra_host_pin: Label::new(None),
        ra_host_status: Label::new(None),
        ra_host_copy_pin: Button::new(),
        ra_host_copy_ip: Button::new(),
        ra_host_refresh_pin: Button::new(),
        ra_host_stop: Button::new(),
        // 协议 §12：接管请求提示（默认隐藏，收到请求时显示）。
        takeover_box: Box::new(Orientation::Vertical, 6),
        takeover_label: Label::new(None),
        takeover_allow: Button::new(),
        takeover_deny: Button::new(),
        ra_dev_count: Label::new(None),
        nav_list: ListBox::new(),
        nav_syncing: Cell::new(false),
        dev_syncing: Cell::new(false),
        ra_combo_sig: RefCell::new(String::new()),
        trusted_sig: RefCell::new(String::new()),
        trust_cache: RefCell::new(None),
        dev_list_sig: RefCell::new(String::new()),
        set_error_label: RefCell::new(None),

        watch_title: Label::new(None),
        watch_stats: Label::new(None),
        watch_picture: Picture::new(),
        watch_audio_info: Label::new(None),
        volume_scale: Scale::with_range(Orientation::Horizontal, 0.0, 1.0, 0.05),
        watch_display_combo: ComboBoxText::new(),
        watch_display_status: Label::new(None),
        display_current: Cell::new(None),
        // 最近一次解码帧尺寸（键鼠回传归一化基准；无帧时 1×1 防除零）。
        frame_size: Cell::new((1, 1)),
        // P4 组合工具条：默认展开（Q2 常规态常显可折叠——初始态可见，
        // 用户可一键收起；沉浸态由画面侧唤起，与本态无关）。
        combo_collapsed: Cell::new(false),
        combo_buttons: combo_buttons_shell,
        combo_overlay: combo_overlay_shell,
        combo_status: RefCell::new(None),
        combo_sent: RefCell::new(Vec::new()),
        combo_toast: RefCell::new(None),
        combo_toast_serial: Cell::new(0),
        feedback_serial: Cell::new(0), // R-164 ✓ 一次性反馈还原世代号 ✓
        combo_btn_widgets: RefCell::new(Vec::new()),
        combo_host_caps: Cell::new(0),

        update_status: Label::new(None),
        update_stop: RefCell::new(Arc::new(std::sync::atomic::AtomicBool::new(true))),
        last_check: Arc::new(AtomicU64::new(last_update_check)),
        update_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        latest_known: RefCell::new(None),
        staged_dir: RefCell::new(None),
        pending_auto_apply: RefCell::new(false),
        session_active: Cell::new(false),
        probe_run: RefCell::new(None),
        probe_status: RefCell::new(None),

        log_status: Label::new(None),
        log_toggle: Button::new(),
        log_panel: ScrolledWindow::new(),
        log_view: TextView::new(),
        log_area_visible: Cell::new(log_area_init),
        log_rendered: Cell::new(0),
        log_pane: log_pane.clone(),
        status_bar: status_bar.clone(),
        log_height: Cell::new(log_height),
        log_sash_guard: Cell::new(false),
        log_save_gen: Cell::new(0),
        pin_refresh_anchor: Cell::new(None),
        watch_uniform: RefCell::new(None),
        watch_uniform_hint: Cell::new(false),
        immersive: Cell::new(ImmersiveMode::Windowed),
        header: header_shell,
        watch_title_row: watch_title_row_shell,
        watch_controls: watch_controls_shell,
        watch_page_root: watch_root_shell,
        immersive_hint: immersive_hint_shell,
        reboot_btn: Button::new(),
        win: win.clone(),
        tray: RefCell::new(None),
        // 自引用：供行内闭包（设备页删除按钮等）持有 AppRef（v0.4.2）。
        self_ref: RefCell::new(None),
        i18n_refresh: RefCell::new(Vec::new()),
    });
    *app.self_ref.borrow_mut() = Some(app.clone());

    // ---- i18n 静态文案登记（R2 P1，v0.6）----
    // 按钮在 App 构造期以中文字面量创建（with_label），此处统一交词条表接管：
    // 登记即设值（构建即本地化），语言切换即时重设。动态文案（状态行/错误
    // 消息等 format! 产物）不登记——P1 重启生效，P2 全量抽取后入表
    // （v0.6 方案 3.2 分期）。
    {
        let b = app.connect_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.connect")));
        let b = app.ra_host_copy_pin.clone();
        app.tr_text(move || b.set_label(&tr!("btn.copy_pin")));
        let b = app.ra_host_copy_ip.clone();
        app.tr_text(move || b.set_label(&tr!("btn.copy_addr")));
        let b = app.ra_host_refresh_pin.clone();
        app.tr_text(move || b.set_label(&tr!("btn.refresh_pin")));
        let b = app.ra_host_stop.clone();
        app.tr_text(move || b.set_label(&tr!("btn.stop_share")));
        let b = app.guide_retry.clone();
        app.tr_text(move || b.set_label(&tr!("btn.back_hosts")));
        let b = app.guide_dismiss.clone();
        app.tr_text(move || b.set_label(&tr!("btn.got_it")));
        let c = app.client_audio.clone();
        app.tr_text(move || c.set_label(Some(&tr!("chk.play_audio"))));
        // R-163 ✓：以下字段按钮构造期曾硬编码中文 ✗ 语言切换后不变 ✗ 补登记 ✓
        let b = app.dev_connect_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.connect")));
        let b = app.guide_capture.clone();
        app.tr_text(move || b.set_label(&tr!("btn.capture_screen")));
        let b = app.takeover_allow.clone();
        app.tr_text(move || b.set_label(&tr!("btn.allow_takeover")));
        let b = app.takeover_deny.clone();
        app.tr_text(move || b.set_label(&tr!("btn.deny")));
    }

    app.client_audio
        .set_active(app.config.borrow().audio_enabled);
    app.client_audio.set_tooltip_text(Some(
        "是否播放对方主机的系统声音（与设置页「播放主机声音」同一开关）",
    ));
    app.volume_scale
        .set_value(app.config.borrow().audio_volume.clamp(0.0, 1.0) as f64);
    app.volume_scale.set_width_request(140);

    // ---- 主题色板（v0.4.8 颜色重构）：窗口建好后立即挂载，日志 TextTag 与
    // 页面控件都从这里取色；present 后按真实系统亮度再刷新一次（见函数尾部）。
    let theme_choice = app.config.borrow().theme;
    theme::apply_theme(&win, theme_choice);

    // ---- 顶栏（v0.5.2：标题回归标题栏 + 原生窗口控制按钮 + 状态 chip 移交状态栏）----
    // v0.5.0 曾把应用名从标题栏移除（当时侧栏品牌头是唯一名称展示位）；用户
    // 实机反馈「左上角多出来的标题」「标题应该在标题栏」——标题的正确位置是
    // 标题栏，侧栏不再重复。应用名+版本号 pack_start 于标题栏左侧。
    // 状态 chip（「主机，等待连接」等）v0.4.0 起放在标题栏中央（带底色药丸），
    // 用户 v0.5.2 裁决：这行字应该在状态栏而不是标题栏，且其底色与周围不一致
    // ——移入底部状态栏首行，去药丸底色，与日志摘要同排展示。
    // 窗口控制按钮（最小化/最大化/关闭）不再自绘：GTK4 HeaderBar 在 root 为
    // GtkWindow 时会自动挂载原生 GtkWindowControls（贴窗口右上角，标准 –□×
    // 顺序），v0.4.9 起的自绘按钮与之并存形成「右上角两套按钮」（用户实机
    // 反馈）。v0.5.2 删除自绘实现；原生按钮样式由 theme.rs 统一收编
    // （透明底 + hover 反馈 + 关闭键 hover 红，选择器 button.minimize 等）。
    let header = app.header.clone();
    // 标题走 HeaderBar 默认 title_widget 机制（不 pack_start 自摆、不占位
    // 抑制）：GtkHeaderBar 的标题槽位承载「应用名 + 版本」，居中显示
    // （GTK 默认布局；title_widget 非空即不回落显示 GtkWindow::title，
    // 中央无重复标题）。v0.5.2 用户裁决：标题在标题栏、仅此一份。
    let title_row = Box::new(Orientation::Horizontal, 6);
    let app_title = Label::new(Some("Hermitix Twin"));
    app_title.set_css_classes(&["app-title"]);
    app_title.set_valign(Align::Center);
    let app_title_ver = Label::new(Some(&format!("v{}", env!("CARGO_PKG_VERSION"))));
    app_title_ver.set_css_classes(&["app-title-version"]);
    app_title_ver.set_valign(Align::Center);
    title_row.append(&app_title);
    title_row.append(&app_title_ver);
    header.set_title_widget(Some(&title_row));
    // 状态 chip 已移入底部状态栏（见状态栏组装段，用户裁决）。
    // 标题栏 = 左侧标题（title_widget）+ 右侧原生窗口按钮。

    // ---- 标题栏拖动移窗（v0.4.9）：GtkWindow 不会给内容区子件自动挂
    //      移动手势（gtkwindow.c 只有 resize 边缘热区；GtkWindowHandle 才自带
    //      拖动），而本平台原生标题栏已被 set_decorated(false) 去掉——窗口
    //      会陷入「不能移动」。这里补一个与 GtkWindowHandle 同机制的 drag
    //      手势：超过拖动阈值才 claim 并 begin_move；按钮自身的 click 手势
    //      先到先得，二者互不抢占（点按钮=点击，拖空白=移窗）。
    {
        let drag = GestureDrag::new();
        drag.set_touch_only(false);
        let win_drag = win.clone();
        drag.connect_drag_update(move |gesture, offset_x, offset_y| {
            // 拖动阈值 6px（对齐 GTK gtk_drag_check_threshold 默认）。
            if offset_x * offset_x + offset_y * offset_y < 36.0 {
                return;
            }
            gesture.set_state(EventSequenceState::Claimed);
            // 与 GtkWindowHandle 一致：全屏态先退出全屏，否则 begin_move 无窗口可移。
            win_drag.unfullscreen();
            let toplevel = win_drag
                .surface()
                .and_then(|s| s.downcast::<gtk4::gdk::Toplevel>().ok());
            let device = gesture.device();
            if let (Some(toplevel), Some(device)) = (toplevel, device) {
                let (sx, sy) = gesture.start_point().unwrap_or((0.0, 0.0));
                let time = gesture.last_event(None).map(|e| e.time()).unwrap_or(0);
                toplevel.begin_move(&device, 1, sx, sy, time);
            }
        });
        header.add_controller(drag);
    }

    // ---- 三页 + 左侧导航（v0.4.0：远程协助 / 设备 / 设置；观看为会话态栈页）----
    let ra_page = build_ra_page(&app);
    let devices_page = build_devices_page(&app);
    let settings_page = build_settings_page(&app);
    let watch_page = build_watch_page(&app);
    stack.add_named(&ra_page, Some(PAGE_RA));
    stack.add_named(&devices_page, Some(PAGE_DEV));
    stack.add_named(&settings_page, Some(PAGE_SET));
    stack.add_named(&watch_page, Some(PAGE_WATCH));
    // 默认首屏 = 远程协助（本机识别码 + 协助他人双卡）。
    stack.set_visible_child_name(PAGE_RA);

    // HeaderBar 不再注册为窗口 titlebar（v0.5.0 CSD 收口）：改为窗口内容区
    // 顶部第一子件（见下方 shell 组装）。原因：v0.4.9 起 GdkToplevel 层
    // `set_decorated(false)` 在实机未生效，原生 □—× 与自绘按钮并存
    // （用户反馈「多了一份」）；GtkWindow 层 `set_decorated(false)` 实证
    // 可清 Win32 样式位，但会把 set_titlebar 注册的 title_box 整体置不可见
    // （update_csd_visibility），故 header 必须退回到内容区。

    // CSD 兜底：realize 时（surface 已存在、窗口尚未映射）从 GdkToplevel
    // 层再关一次原生边框——主路径是 build 尾部的 GtkWindow 层
    // set_decorated(false)，这里是 v0.4.9 遗留的双保险。present 后另有
    // 兜底调用（见文件末尾）。
    {
        let win_realize = win.clone();
        win.connect_realize(move |_| suppress_native_frame(&win_realize));
    }

    // ---- 底部状态栏 + 可折叠日志面板（默认折叠；展开后分隔条可拖拽调高度）----
    // v0.4.9：状态栏恒可见（见上方 status_bar 构造），折叠按钮改为普通
    // 非 flat 按钮——常驻状态下需要明确的控件边界，避免用户找不到入口。
    // v0.5.2：状态 chip（角色/连接状态）自标题栏移入状态栏首行（用户裁决
    // 「主机等待连接这几个字应该在状态栏而不是标题栏」），去药丸底色，
    // 与日志摘要同排：[角色状态] [日志摘要…] [显示日志 ▾]。
    app.header_status.set_text(&tr!("status.ready"));
    status_row.append(&app.header_status);
    // v0.13.0：会话角色提示——RDP 会话里抓不到主机控制台锁屏，必须让用户一眼看到。
    app.session_role_status.set_css_classes(&["dim-label"]);
    app.session_role_status.set_text(&session_role_hint());
    status_row.append(&app.session_role_status);
    app.log_status.set_css_classes(&["bar-status"]);
    app.log_status.set_hexpand(true);
    app.log_status.set_xalign(0.0);
    app.log_status
        .set_ellipsize(gtk4::pango::EllipsizeMode::End);
    app.log_status.set_text(&logsink::latest_status());
    app.log_toggle.set_label(&log_toggle_label(log_area_init));
    app.log_toggle.set_tooltip_text(Some(
        "展开/收起日志面板；展开后也可拖动上方分隔条手工调整高度",
    ));
    status_row.append(&app.log_status);
    status_row.append(&app.log_toggle);
    status_bar.append(&status_row);
    app.log_view.set_editable(false);
    app.log_view.set_cursor_visible(false);
    app.log_view.set_monospace(true);
    app.log_view.set_top_margin(6);
    app.log_view.set_bottom_margin(6);
    app.log_view.set_left_margin(8);
    app.log_view.set_right_margin(8);
    app.log_view.add_css_class("log-view");
    {
        let buffer = app.log_view.buffer();
        // 日志级别色随主题色板（v0.4.8）：v0.4.2 起的固定 #e53935/#e08a00/
        // #9aa0a6 在亮/暗两主题下对比度不一致——error 亮板 4.19:1、暗板 2.50:1。
        // 改为从 theme::current_palette() 取语义前景（danger/warning/info/
        // text_dim，WCAG AA 校准）；主题切换时由 sync_log_tag_colors 整表刷新。
        // info 行显式给信息色：空 color 属性才触发 Gtk-WARNING（v0.2.9 教训），
        // 给实际色值无此问题。
        let p = theme::current_palette();
        buffer.create_tag(
            Some("log-error"),
            &[("foreground", &p.danger_fg), ("weight", &700i32)],
        );
        buffer.create_tag(Some("log-warn"), &[("foreground", &p.warning_fg)]);
        buffer.create_tag(Some("log-info"), &[("foreground", &p.info_fg)]);
        buffer.create_tag(Some("log-debug"), &[("foreground", &p.text_dim)]);
    }
    let log_frame = Frame::new(None);
    log_frame.set_child(Some(&app.log_view));
    app.log_panel.set_child(Some(&log_frame));
    // 日志面板初始折叠态随 config.log_area_visible（默认收起）；
    // 面板藏在状态栏内部，收起 = 状态栏只剩一行「摘要 + 显示日志 ▾」。
    app.log_panel.set_visible(log_area_init);
    app.log_panel.set_vexpand(log_area_init);
    // 统计行初始可见性随 config.show_stats（默认显示）；设置页开关即时改写同一字段。
    app.host_stats.set_visible(show_stats_init);
    app.watch_stats.set_visible(show_stats_init);
    app.log_panel.set_min_content_height(180);
    status_bar.append(&app.log_panel);
    {
        // 收起按钮与设置页「显示日志区域」开关共用 toggle_log_area。
        // 先 clone 控件再挂闭包：闭包要 move 整个 AppRef，不能同时借 app.log_toggle。
        let toggle = app.log_toggle.clone();
        let app = app.clone();
        toggle.connect_clicked(move |_| app.toggle_log_area());
    }
    // 状态栏摘要 400ms 轮询（logsink 是 Mutex 快照，开销可忽略）；
    // 仅日志区域打开时才增量追加面板文本。
    {
        let app_log = app.clone();
        glib::timeout_add_local(Duration::from_millis(400), move || {
            app_log.log_status.set_text(&logsink::latest_status());
            if app_log.log_area_visible.get() {
                app_log.refresh_log_panel();
            }
            glib::ControlFlow::Continue
        });
    }

    // 内容区（上）+ 底部状态栏/日志面板（下）装入分隔面板：
    // 日志区域打开后，拖动中间的分隔条即可手工调整日志面板高度。
    // 内容区 = 左侧导航 + 页面栈（v0.3.7 向日葵式布局）。
    let content = Box::new(Orientation::Horizontal, 0);
    let sidebar = build_sidebar(&app);
    content.append(&sidebar);
    content.append(&stack);
    log_pane.set_end_child(Some(&status_bar));
    // v0.5.0 CSD 收口（用户反馈「最大化最小化关闭的按钮多了一份」——v0.4.9
    // 起 GdkToplevel 层 set_decorated(false) 在实机未生效，原生 □—× 与
    // 自绘 win-ctrl 并存）。改走 GtkWindow 层 set_decorated(false)：
    // v0.4.9 第一阶段实证该调用可清 Win32 样式位（原生按钮/边框消失），
    // 副作用是 set_titlebar 注册的自定义 titlebar 整体隐形——故 header
    // 已改为本 shell 的普通内容子件，不再注册为 titlebar（见上方注释）。
    let shell = Box::new(Orientation::Vertical, 0);
    shell.append(&header);
    shell.append(&log_pane);
    win.set_child(Some(&shell));
    win.set_decorated(false);
    // 启动告警治理：GtkPaned 在窗口映射前的 0×0 预测量级联里会以 for_size=0
    // 测量 start_child，凡是最小高度 >0 的盒都会触发 GTK 的
    // "Trying to measure GtkBox ... for height of 0, but it needs at least N"
    // 告警（v0.3.1 引入 Paned 起每次启动都有，仅 stderr 噪声、无功能影响；
    // 实锤：把 Paned 换成普通 Box 时告警数=0，见 2026-12-01 交接记录）。
    // 对策：start_child（内容区）延后到窗口 present 之后挂载——预量级联发生时
    // Paned 还没有这个子件，告警根因消失；挂载后 GTK 正常重新测量与分配。
    let pane_for_attach = log_pane.clone();
    let content_for_attach = content.clone();
    glib::timeout_add_local(Duration::from_millis(0), move || {
        pane_for_attach.set_start_child(Some(&content_for_attach));
        glib::ControlFlow::Break
    });
    {
        // 分隔条拖拽（position-notify）：仅日志区域打开时换算高度并持久化；
        // 隐藏态没有 sash 可见，不会触发。
        let app = app.clone();
        log_pane.connect_position_notify(move |_| {
            if app.on_log_sash_dragged() {
                schedule_persist_log_height(&app);
            }
        });
    }
    // 初始布局：仅当上次退出时日志区域处于展开态，才把分隔条 snap 到
    // 记住的高度；窗口未映射时高度为 0，重试至布局完成（最多 ~2s）。
    // 收起态无 sash 可 snap——状态栏只剩一行摘要 + 折叠按钮。
    if log_area_init {
        let app = app.clone();
        let mut tries = 0u32;
        glib::timeout_add_local(Duration::from_millis(50), move || {
            tries += 1;
            if app.snap_log_sash_to_log_height() || tries >= 40 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    // ---- 窗口动作（v0.4.0：☰ 菜单移除后仅保留 F11 快捷键落点；
    //      原菜单功能全部改由设置页按钮直接调用方法）----
    let actions = gio::SimpleActionGroup::new();
    // ---- 沉浸模式（v0.3.5：全屏 / 无边框窗口）----
    // F11 走 win.immersive-toggle（沉浸态↔常规态）；设置页另有定向按钮。
    let a_tg = app.clone();
    let act_tg = gio::SimpleAction::new("immersive-toggle", None);
    act_tg.connect_activate(move |_, _| {
        a_tg.set_immersive(f11_next_mode(a_tg.immersive.get()));
    });
    actions.add_action(&act_tg);
    win.insert_action_group("win", Some(&actions));
    // 本地键预算表（KEY_LOCAL_RESERVED，按键映射 D2）驱动 accel 注册：
    // 表内 Accel 项逐项注册快捷键，表外键一律不注册——单测
    // local_reserved_matches_accel_registration 校验两侧一致，
    // 新功能键位必须先登记进表，杜绝「本地抢键/远端丢键」散判回归。
    for rule in KEY_LOCAL_RESERVED
        .iter()
        .filter(|r| r.scope == LocalActionScope::Accel)
    {
        let mut accel = String::new();
        for m in rule.mods.press_sequence() {
            let name = match () {
                _ if m == hermitix_core::Mods::CTRL => "<ctrl>",
                _ if m == hermitix_core::Mods::ALT => "<alt>",
                _ if m == hermitix_core::Mods::SHIFT => "<shift>",
                _ => "<super>",
            };
            accel.push_str(name);
        }
        accel.push_str(&key_accel_label(rule.key));
        gtk_app.set_accels_for_action(&format!("win.{}", rule.action), &[&accel]);
        tracing::debug!(
            action = rule.action,
            key = rule.key,
            note = rule.note,
            "本地层（L0）快捷键已登记并注册"
        );
    }

    // ---- UI 消息泵（async-channel；glib 0.22 无 MainContext::channel）----
    let (tx, rx) = async_channel::unbounded::<UiMessage>();
    *app.tx.borrow_mut() = Some(tx);
    let app_msg = app.clone();
    let weak_pic = app.watch_picture.downgrade();
    glib::spawn_future_local(async move {
        // 帧合并（v0.3.2 内存治理）：UiMessage::Frame 携带数 MB BGRA，
        // 观看态 60fps 汇入远快于绘制——无界队列会积压成 GB 级（本机内存
        // 耗竭事故教训）。每批只保留最新一帧（预览/观看只关心最新画面），
        // 其余消息保持到达顺序即时处理。
        while let Ok(msg) = rx.recv().await {
            let mut pending = msg;
            let mut latest_frame = None;
            loop {
                match pending {
                    UiMessage::Frame(..) => latest_frame = Some(pending),
                    other => app_msg.handle_message(other, &weak_pic),
                }
                match rx.try_recv() {
                    Ok(next) => pending = next,
                    Err(_) => break,
                }
            }
            if let Some(frame) = latest_frame {
                app_msg.handle_message(frame, &weak_pic);
            }
            // 沉浸模式（v0.3.5）：离开观看页（回主机库/连接失败/主机侧）即退出沉浸，
            // 否则隐藏的 HeaderBar/底部会残留到别的页面；并同步系统手势改写的窗口态。
            if app_msg.page.get() != PAGE_WATCH && app_msg.immersive.get().is_immersive() {
                app_msg.set_immersive(ImmersiveMode::Windowed);
            }
            app_msg.sync_immersive_from_window();
        }
    });

    // ---- 自动更新周期检查线程（interval=0 仅手动；启动即查一次见 spawn_update_thread）----
    // U3：先归并 helper 事件拿上次更新结论；有结论就别再发 Idle 覆盖它（消息泵异步，
    // 后到的 Idle 会把结论冲掉）。
    updater::log_event("info", "app start");
    logsink::push_ui(
        LogLevel::Info,
        &format!("Hermitix Twin {} 已启动", env!("CARGO_PKG_VERSION")),
    );
    let startup_summary = updater::reconcile_history(env!("CARGO_PKG_VERSION"));
    if let Some(summary) = &startup_summary {
        updater::log_event("info", &format!("startup reconcile: {summary}"));
        app.update_status.set_text(summary);
    } else if let Some(tx) = app.tx.borrow().as_ref() {
        let _ = tx.send_blocking(UiMessage::Update(UpdatePhase::Idle));
    }
    updater::prune_backups(3);
    updater::prune_staging();
    app.spawn_update_thread();

    // ---- 系统托盘（配置开启时：关闭按钮 → 隐藏窗口 + 通知区域图标）----
    app.reconfigure_tray();

    // ---- 设备发现定时器（客户端页可见即生效；进程内 mdns-sd）----
    // v0.4.5 起无手动输入主机兜底：发现是选设备的唯一来源，故不受
    // auto_discover 配置开关约束（设置页开关已移除，恒开）。
    let app_disc = app.clone();
    glib::timeout_add_local(
        Duration::from_millis(consts::DISCOVERY_INTERVAL_MS),
        move || {
            if is_client_page(app_disc.page.get()) {
                refresh_devices(&app_disc);
            }
            glib::ControlFlow::Continue
        },
    );

    // ---- 配对码自动刷新（v0.4.0 起；v0.8.0 周期可配置）----
    // 1s ticker 轻量（只比较 Instant）；手动「刷新配对码」重置锚点，
    // 因此自动轮换恒在「最后一次手动/Auto 刷新」满一个配置周期后发生。
    // 在途会话不受影响：runtime 只对下一个客户端握手用新码。
    // 周期每 tick 现读配置（保存即生效，无需重启；try_borrow 防与设置页
    // 保存路径的 borrow_mut 相撞——取不到就沿用上一 tick 的值）。
    {
        let app_pin = app.clone();
        let mut last_secs = app_pin
            .config
            .try_borrow()
            .map(|c| c.pin_refresh_secs)
            .unwrap_or_else(|_| hermitix_core::PIN_REFRESH_DEFAULT_SECS);
        glib::timeout_add_local(Duration::from_secs(1), move || {
            if !app_pin.host_mode.get() {
                // 共享未开：清锚点（下次开启从新码起算），顺带停掉过期提示。
                app_pin.pin_refresh_anchor.set(None);
                app_pin.pin_rotation_hint.set_text("");
                return glib::ControlFlow::Continue;
            }
            let Some(anchor) = app_pin.pin_refresh_anchor.get() else {
                // 开启态但没有锚点（异常路径）：立即补一次锚点，不空转刷码。
                app_pin
                    .pin_refresh_anchor
                    .set(Some(std::time::Instant::now()));
                return glib::ControlFlow::Continue;
            };
            if let Ok(cfg) = app_pin.config.try_borrow() {
                last_secs = cfg.pin_refresh_secs;
            }
            // v0.10.1：倒计时文案与轮换判定同源同 tick（周期档位/剩余秒数
            // 用户随时可见——「码被偷换」的预期管理）。调试暂停开关下明示。
            #[cfg(debug_assertions)]
            let static_paused = std::env::var_os("HT_PIN_STATIC").is_some();
            #[cfg(not(debug_assertions))]
            let static_paused = false;
            if static_paused {
                app_pin
                    .pin_rotation_hint
                    .set_text(&tr!("status.pin_static_debug"));
            } else {
                app_pin
                    .pin_rotation_hint
                    .set_text(&pin_next_rotation_text(last_secs, anchor.elapsed()));
            }
            // 周期变更不追溯：锚点恒为「最后一次手动/自动刷新」，改档位只
            // 影响下一次到期判定（不会立刻换码，也不会少算已过时间）。
            if pin_refresh_due(anchor.elapsed(), last_secs) {
                // 调试模式（HT_PIN_STATIC，仅调试构建）：暂停自动轮换——双机
                // 等同 e2e 时序与 60s 轮换赛跑时，Read 到的码可能已在轮换后
                // 失效。显式开关下锚点恒定不推进（手动「刷新配对码」仍可用）。
                // 正式发布构建经 cfg(debug_assertions) 恒走轮换分支。
                #[cfg(debug_assertions)]
                if std::env::var_os("HT_PIN_STATIC").is_none() {
                    app_pin.refresh_host_pin();
                }
                #[cfg(not(debug_assertions))]
                app_pin.refresh_host_pin();
            }
            glib::ControlFlow::Continue
        });
    }

    // ---- 键鼠回传（观看页生效）----
    attach_input(&app, &win);

    // 默认首屏即客户端（主机库）：立即刷一次发现列表，不必等首个轮询周期
    // （Moonlight 打开即可见已发现的主机）。
    refresh_devices(&app);

    {
        let app = app.clone();
        win.connect_close_request(move |win| {
            let cfg = app.config.borrow();
            if cfg.minimize_on_close {
                if cfg.minimize_to_tray && app.tray_active() {
                    // 隐藏窗口 + 托盘驻留：串流线程/发现/更新全部继续运行。
                    // 注意与 win.minimize() 的区别：任务栏不留条目，入口只剩托盘图标。
                    win.set_visible(false);
                    logsink::push_ui(
                        LogLevel::Info,
                        "已最小化到通知区域（托盘）；左键单击图标或右键菜单可恢复窗口",
                    );
                } else {
                    // 未启用/启动失败：退化为任务栏最小化（原行为）。
                    win.minimize();
                }
                glib::Propagation::Stop
            } else {
                // 真正退出路径：同步落盘日志面板高度（去抖定时器等不到）。
                drop(cfg);
                write_log_panel_height(&app);
                write_window_size(&app); // R-169 ✓ 真退出路径也落盘窗口尺寸 ✓
                app.stop_session();
                app.shutdown_tray();
                glib::Propagation::Proceed
            }
        });
    }
    // 主题色板刷新（v0.4.8）：present 后首个 idle 再探一次窗口前景亮度——
    // 此刻样式级联已解析，探针拿到真实系统亮暗，按（主题 × 系统亮度）
    // 物化最终色板；日志 TextTag 前景同步更新（buffer 级对象不继承 CSS）。
    let app_theme = app.clone();
    let win_probe = win.clone();
    glib::idle_add_local(move || {
        theme::apply_theme(&win_probe, app_theme.config.borrow().theme);
        sync_log_tag_colors(&app_theme);
        glib::ControlFlow::Break
    });
    win.present();
    // v0.4.9 CSD 兜底：present 后 surface 必存在，再确保一次原生边框关闭
    // （realize 回调之外的延时/重复 present 路径均收敛到这里）。
    suppress_native_frame(&win);
    // v0.5.0 用户指示「远程协助本机默认打开」：窗口呈现后经开关 notify 链路
    // 启动主机（与用户手动打开完全同一入口——广告/配对码/识别码/状态行同步），
    // 幂等由 set_active 仅在状态变化时触发 notify 保证；之后每次启动均默认共享。
    {
        let app_host = app.clone();
        glib::idle_add_local(move || {
            app_host.ra_host_switch.set_active(true);
            glib::ControlFlow::Break
        });
    }
}
