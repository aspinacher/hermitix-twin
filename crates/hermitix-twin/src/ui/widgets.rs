//! 通用控件与纯函数 helper（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 页头/分区卡/导航行/日志高度/CSS/图标主题等跨页共用件集中在此。
use super::*;

pub(crate) fn display_mode_by_label(label: &str) -> Option<DisplayMode> {
    DisplayMode::ALL.into_iter().find(|m| m.label() == label)
}

/// DisplayMode → 当前语言标签（UI 侧单点映射，与 trust_level_label/perm_bits_text
/// 同口径族）：hermitix-core 是纯协议库不进词条表，label()/hint() 恒中文
///（en 环境漏中文）；zh 映射与 label() 逐字节一致。不改 core。
/// 注意：下拉 active_id 仍以 label() 原文作身份（display_mode_by_label 往返 +
/// set_active_id 回写）——只有展示文本与状态行占位走本映射，身份语义不变。
pub(crate) fn display_mode_label(mode: DisplayMode) -> String {
    match mode {
        DisplayMode::Duplicate => tr!("disp.mode.duplicate"),
        DisplayMode::SecondOnly => tr!("disp.mode.second_only"),
        DisplayMode::Extend => tr!("disp.mode.extend"),
        DisplayMode::PrimaryOnly => tr!("disp.mode.primary_only"),
    }
}

/// DisplayMode → 当前语言一句话用途说明（下拉条目展示文本，与 display_mode_label 同族）。
pub(crate) fn display_mode_hint(mode: DisplayMode) -> String {
    match mode {
        DisplayMode::Duplicate => tr!("disp.mode_hint.duplicate"),
        DisplayMode::SecondOnly => tr!("disp.mode_hint.second_only"),
        DisplayMode::Extend => tr!("disp.mode_hint.extend"),
        DisplayMode::PrimaryOnly => tr!("disp.mode_hint.primary_only"),
    }
}

pub(crate) fn display_status_text(report: &DisplayReport) -> String {
    let prefix = if report.applied {
        trf!(
            "display.switched",
            &[("mode", &display_mode_label(report.mode))]
        )
    } else {
        trf!(
            "display.not_switched",
            &[("mode", &display_mode_label(report.mode))]
        )
    };
    // 尾段（对方台数）同样词条化——用户可见状态行；zh 与原字面量逐字节一致。
    let tail = trf!(
        "display.count_tail",
        &[("n", &report.displays.len().to_string())]
    );
    format!("{prefix}{}{tail}", report.detail)
}

/// 日志区域切换按钮文案（R2 P1 起经词条表：语言切换后新状态文案随语言；
pub(crate) fn log_toggle_label(visible: bool) -> String {
    if visible {
        tr!("btn.log_hide")
    } else {
        tr!("btn.log_show")
    }
}

pub(crate) fn clamp_log_height(px: i32) -> u32 {
    px.clamp(LOG_HEIGHT_MIN, LOG_HEIGHT_MAX) as u32
}

/// 系统 □—×），现为**保险路径**（主路径 = GtkWindow::set_decorated(false)，
/// 见 build() 的 shell 组装处）。
///
/// 架构变迁（用户实机反馈「按钮多了一份」驱动）：
///   实机未生效（原生 □—× 与自绘按钮并存）；
///   Win32 样式位，但它同时把 set_titlebar 注册的自定义 titlebar 整体置为
///   不可见（源码 gtkwindow.c update_csd_visibility：
///   （set_titlebar 已移除）+ 本函数从 GdkToplevel 层双保险。
///
/// 幂等：窗口未 realize（surface 不存在）时静默跳过，由 realize 回调补上。
pub(crate) fn suppress_native_frame(win: &ApplicationWindow) {
    if let Some(surface) = NativeExt::surface(win) {
        if let Some(toplevel) = surface.downcast_ref::<gtk4::gdk::Toplevel>() {
            toplevel.set_decorated(false);
        }
    }
}

/// 16 进制色 → RGBA（解析失败退黑色，不该发生——常量表由推导脚本产出）。
pub(crate) fn rgba_of(hex: &str) -> gtk4::gdk::RGBA {
    gtk4::gdk::RGBA::parse(hex).unwrap_or_else(|_| gtk4::gdk::RGBA::new(0.0, 0.0, 0.0, 1.0))
}

/// 构建主窗口与全部页面。`config` 由 main() 在单实例检查前加载并传入。
/// 警告三角」：用户实机双击 exe 启动时 GTK 找不到 icon theme——GTK4
/// Windows 便携运行时不读系统 GTK 包的 share/icons，bundle 内缺少该目录）。
/// 在 build() 最早期（任何 from_icon_name 之前）把 exe 同级 share/icons
/// 追加进默认 icon theme 搜索路径；目录不存在（开发期 cargo run）时静默
/// 跳过，仍走系统主题。
pub(crate) fn register_local_icon_theme() {
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };
    let icons = dir.join("share").join("icons");
    if icons.is_dir() {
        let theme = gtk4::IconTheme::for_display(&display);
        let path = icons.display().to_string();
        theme.add_search_path(&path);
        tracing::info!("图标主题搜索路径已注册: {path}");
    }
}

/// 执行一次检查（线程入口）：Checking → 结果 → 回写时间戳；
/// auto_download / auto_apply 任一开启时接下载（auto_apply 隐含自动下载——
/// 「一旦发现新版本，自动下载并安装更新」）。busy 占用的释放统一放在本函数
/// 出口（含自动下载路径），调用方进入前已 swap 占用。
pub(crate) fn check_once(
    tx: &async_channel::Sender<UiMessage>,
    busy: &AtomicBool,
    last_check: &AtomicU64,
    auto_download: bool,
    auto_apply: bool,
) {
    let _ = tx.send_blocking(UiMessage::Update(UpdatePhase::Checking));
    let current = env!("CARGO_PKG_VERSION").to_string();
    let phase = updater::check_update(&current);
    let _ = tx.send_blocking(UiMessage::Update(phase.clone()));
    // 检查结束（无论成败）都记录时间戳：失败也写，避免每次启动反复重试。
    let now = updater::unix_now();
    last_check.store(now, Ordering::SeqCst);
    let _ = tx.send_blocking(UiMessage::UpdateCheckStamp(now));
    if matches!(phase, UpdatePhase::NewAvailable { .. }) && (auto_download || auto_apply) {
        updater::log_event(
            "info",
            &format!(
                "auto download after check (auto_download={auto_download}, auto_apply={auto_apply})"
            ),
        );
        download_once(tx, busy);
    }
    busy.store(false, Ordering::SeqCst);
}

/// 下载 + 校验 + 暂存（线程入口）：进度/失败经 UiMessage 回主线程；
/// 出口统一释放 busy（本函数不自行占用，进入前调用方已占用）。
/// 每次失败写更新日志；彻底失败保留当前稳定版本不变（替换未开始）。
pub(crate) fn download_once(tx: &async_channel::Sender<UiMessage>, busy: &AtomicBool) {
    let send = |phase: &UpdatePhase| {
        let _ = tx.send_blocking(UiMessage::Update(phase.clone()));
    };
    // 下载需要资产直链：重新拉清单（检查结果只带版本号，不带 URL）。
    let asset = match updater::Manifest::fetch(updater::MANIFEST_URL).and_then(|m| {
        m.win64_asset().cloned().ok_or_else(|| {
            // 失败理由经 UpdatePhase::Failed → upd.failed 上屏（设置页更新区）。
            hermitix_core::HermitixError::Protocol(tr!("upd.no_win_asset"))
        })
    }) {
        Ok(a) => a,
        Err(e) => {
            updater::log_event("error", &format!("fetch asset before download failed: {e}"));
            send(&UpdatePhase::Failed {
                reason: e.to_string(),
            });
            busy.store(false, Ordering::SeqCst);
            return;
        }
    };
    match updater::download_with_retry(&asset, &mut |p| send(&p)) {
        Ok(_staging) => {
            // Staged 文案已由 on_phase 发出；是否自动应用由主线程 Staged 分支
            // 按 config.auto_apply 决定（会话中推迟）。
        }
        Err(e) => {
            updater::log_event("error", &format!("download exhausted retries: {e}"));
            send(&UpdatePhase::Failed {
                reason: e.to_string(),
            })
        }
    }
    busy.store(false, Ordering::SeqCst);
}

/// 复制文本到系统剪贴板（gdk Display 级 clipboard；无显示环境时静默失败）。
pub(crate) fn copy_to_clipboard(text: &str) {
    if let Some(display) = gtk4::gdk::Display::default() {
        display.clipboard().set_text(text);
    }
}

/// 侧边栏导航行：图标 + 文案。
/// 顶部贯穿排放（远程协助/设备/设置共用同一层级语言）。
/// 页头：标题 + 副标题。文案经 i18n 登记（R2 P1：语言切换即时重设）。
pub(crate) fn page_header(
    app: &AppRef,
    title_key: &'static str,
    subtitle_key: &'static str,
) -> Box {
    let col = Box::new(Orientation::Vertical, 2);
    let t = Label::new(None);
    t.set_css_classes(&["page-title"]);
    t.set_xalign(0.0);
    app.tr_text({
        let t = t.clone();
        move || t.set_text(&tr!(title_key))
    });
    col.append(&t);
    let s = Label::new(None);
    s.set_css_classes(&["page-subtitle"]);
    s.set_xalign(0.0);
    s.set_wrap(true);
    s.set_max_width_chars(76);
    app.tr_text({
        let s = s.clone();
        move || s.set_text(&tr!(subtitle_key))
    });
    col.append(&s);
    col
}

/// `Frame::new(Some(title))` 分区样式。返回 `(card, head, content)`：
/// head 已含分区标题（左）且右侧留白可挂 trailing 控件（开关/按钮），
/// content 接分区内容；卡片间距由外层页面 Box spacing 统一控制。
/// 标题文案经 i18n 登记（R2 P1：语言切换即时重设）。
pub(crate) fn section_card(app: &AppRef, title_key: &'static str) -> (Box, Box, Box) {
    let card = Box::new(Orientation::Vertical, 10);
    card.set_css_classes(&["section-card"]);
    let head = Box::new(Orientation::Horizontal, 8);
    let t = Label::new(None);
    t.set_css_classes(&["section-title"]);
    t.set_xalign(0.0);
    t.set_hexpand(true);
    app.tr_text({
        let t = t.clone();
        move || t.set_text(&tr!(title_key))
    });
    head.append(&t);
    card.append(&head);
    let content = Box::new(Orientation::Vertical, 10);
    card.append(&content);
    (card, head, content)
}

/// P10 图标轨导航行（§3.4）：纯图标 + tooltip（词条化，语言切换即时重设）。
/// widget_name = "nav:rail.<页>"：角色显隐与选中同步都按名定位（行序不承载页索引）。
pub(crate) fn rail_row(
    app: &AppRef,
    icon: &str,
    label_key: &'static str,
    widget_name: &str,
) -> ListBoxRow {
    let row = ListBoxRow::new();
    let row_box = Box::new(Orientation::Horizontal, 0);
    row_box.set_halign(Align::Center);
    let img = Image::from_icon_name(icon);
    img.set_pixel_size(20);
    img.set_css_classes(&["nav-icon"]);
    row_box.append(&img);
    row.set_child(Some(&row_box));
    row.set_widget_name(widget_name);
    // tooltip = 页名（无障碍 + 图标语义的唯一文字出口）。
    {
        let row = row.clone();
        app.tr_text(move || {
            row.set_tooltip_text(Some(&tr!(label_key)));
        });
    }
    row
}
/// 图标轨整轨锚点（治理 wave G1 壳收束按名定位轨：App 不持轨弱引用，避免
/// 给 app_build 加字段；定位路径 = log_pane.start_child = content（[轨, 页栈]））。
pub(crate) const RAIL_WIDGET_NAME: &str = "nav:rail.root";

/// 图标轨整轨显隐（G1 壳收束/还原共用入口）。Fail-open（R2）：锚点未找到
/// （构建期内容区未挂载/布局异常）时保持现状并记日志——宁可多显不可死锁。
pub(crate) fn set_rail_visible(app: &App, visible: bool) {
    let Some(content) = app.log_pane.start_child().and_then(|w| w.downcast::<gtk4::Box>().ok()) else {
        return; // 内容区未挂载（构建期 0ms 延时挂载前）：不动作。
    };
    // 子件遍历 = Widget::first_child/next_sibling（diagnostics.rs walk 同款）。
    let mut child = content.first_child();
    while let Some(w) = child {
        if w.widget_name() == RAIL_WIDGET_NAME {
            w.set_visible(visible);
            return;
        }
        child = w.next_sibling();
    }
    tracing::warn!("壳收束：图标轨锚点 {RAIL_WIDGET_NAME} 未找到，保持现状（R2 fail-open）");
}

/// P10 左侧图标轨（§3.4，替换旧文字侧栏）：分享 / 观看 / 应用 / 设置四项
/// + 底部「回到观看」chip（图标化）。
///
/// 行序不承载页索引——切页与选中同步都按 widget_name 定位（角色显隐可
/// 隐藏任意行）。会话进行中不锁页：会话后台继续，chip 一键回到观看页。
pub(crate) fn build_icon_rail(app: &AppRef) -> Box {
    let root = Box::new(Orientation::Vertical, 0);
    root.set_widget_name(RAIL_WIDGET_NAME); // G1 壳收束按名定位整轨。
    let nav = app.nav_list.clone();
    nav.set_css_classes(&["nav-rail"]);
    nav.set_selection_mode(SelectionMode::Single);
    // 图标全部取本环境已验证可渲染的符号图标集（无本地图标主题时的回落安全）。
    nav.append(&rail_row(
        app,
        "screen-shared-symbolic",
        "nav.host",
        "nav:rail.share",
    ));
    nav.append(&rail_row(
        app,
        "network-transmit-receive-symbolic",
        "nav.watch",
        "nav:rail.watch",
    ));
    nav.append(&rail_row(
        app,
        "computer-symbolic",
        "nav.apps",
        "nav:rail.apps",
    ));
    nav.append(&rail_row(
        app,
        "emblem-system-symbolic",
        "nav.settings",
        "nav:rail.settings",
    ));
    {
        let app = app.clone();
        // 用 row-activated 而非 row-selected：row-selected 只在选中**变化**时发
        // ——再点已选中的行选中不变 → 回调不触发 → 死点击。row-activated 每次
        // 用户点击都触发；程序化 select_row（sync_nav_selection）不触发
        // activated → 无递归，nav_syncing 守卫保留兜底。
        nav.connect_row_activated(move |_, row| {
            if app.nav_syncing.get() {
                return;
            }
            // 会话不锁页：照常切换，会话后台继续；chip 负责回到观看。
            let name = row.widget_name();
            if name.is_empty() {
                return;
            }
            let page = match name.as_str() {
                "nav:rail.share" => PAGE_HOST,
                "nav:rail.watch" => {
                    // 观看项 = 观看入口：有会话回观看页，无会话回首页磁贴网格。
                    if app.session_active.get() {
                        PAGE_WATCH
                    } else {
                        PAGE_HOME
                    }
                }
                "nav:rail.apps" => PAGE_APPS,
                _ => PAGE_SET,
            };
            if page == PAGE_WATCH {
                app.enter_watch_page();
            } else {
                app.switch_nav_page(page);
            }
        });
    }
    // 初始选中跟随默认首屏（首页磁贴）。
    app.sync_nav_selection();
    // 导航列表装进不传播自然高度的滚动窗口（Standard GTK4 idiom）：启动期
    // 0 尺寸测量级联不触发 GTK 预测量告警；矮窗口时导航自身滚动不挤变形。
    let nav_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .propagate_natural_height(false)
        .build();
    nav_scroll.set_child(Some(&nav));
    root.append(&nav_scroll);
    // ---- 「回到观看」chip（图标化）：会话进行中且不在观看页时显示 ----
    let chip = app.watch_return_btn.clone();
    chip.set_css_classes(&["session-chip", "flat"]);
    chip.set_margin_start(8);
    chip.set_margin_end(8);
    chip.set_margin_top(8);
    chip.set_margin_bottom(12);
    chip.set_halign(Align::Center);
    chip.set_visible(false);
    let chip_icon = Image::from_icon_name("network-transmit-receive-symbolic");
    chip_icon.set_pixel_size(18);
    chip.set_child(Some(&chip_icon));
    {
        let chip = chip.clone();
        app.tr_text(move || chip.set_tooltip_text(Some(&tr!("watch.return"))));
    }
    {
        let app = app.clone();
        chip.connect_clicked(move |_| app.enter_watch_page());
    }
    root.append(&chip);
    root
}

/// 按 widget_name 找导航行（角色显隐与选中同步共用入口）。
pub(crate) fn nav_row_by_name(app: &App, name: &str) -> Option<ListBoxRow> {
    let mut i = 0;
    while let Some(row) = app.nav_list.row_at_index(i) {
        if row.widget_name().as_str() == name {
            return Some(row);
        }
        i += 1;
    }
    None
}

/// 按 widget_name 显隐图标轨行（apply_role_visibility：仅客户端藏「分享」、
/// 仅服务端藏「观看」；应用/设置恒显）。
pub(crate) fn set_nav_row_visible(app: &App, name: &str, visible: bool) {
    if let Some(row) = nav_row_by_name(app, name) {
        row.set_visible(visible);
    }
}

#[cfg(debug_assertions)] // 调用点仅调试构建（app_session）：release 无此代码路径，避免 dead_code
pub(crate) fn dump_host_pin(pin: &str) {
    if std::env::var_os("HT_DUMP_PIN").is_none() {
        return;
    }
    let path = hermitix_core::paths::app_data_dir().join("pin.txt");
    dump_host_pin_to(&path, pin);
}

#[cfg(debug_assertions)] // 同上：测试构建（debug）可用，release 剔除
pub(crate) fn dump_host_pin_to(path: &std::path::Path, pin: &str) {
    match std::fs::write(path, pin.trim()) {
        Ok(()) => tracing::info!("HT_DUMP_PIN：当前配对码已写入 {}", path.display()),
        Err(e) => tracing::warn!("HT_DUMP_PIN：写入 {} 失败：{e}", path.display()),
    }
}

/// 「本机回环」条目只用于同机双实例测试（**仅调试构建**）：显式设置
/// HT_SHOW_LOOPBACK 环境变量时显示（v0.5.2 收紧：debug 构建默认不再显示——
/// 用户实机反馈正式列表里出现「本机回环（同机测试）」即本机条目，被当作
/// 本机过滤失效）。正式发布构建恒 false，release 二进制无此入口（e2e 脚本
/// 头明文契约；R203 低-5：此版本原先无 cfg 门，release 设 HT_SHOW_LOOPBACK
/// 仍会注入条目——现编译期剔除）。
#[cfg(debug_assertions)]
pub(crate) fn loopback_entry_visible() -> bool {
    static SHOW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SHOW.get_or_init(|| std::env::var_os("HT_SHOW_LOOPBACK").is_some())
}

/// 正式发布构建：回环条目入口整体剔除，恒 false（编译期内联，零开销）。
/// 与上条 debug 版同名同签名按 cfg 二选一——调用方（devices_panel.rs）无需条件编译。
#[cfg(not(debug_assertions))]
#[inline]
pub(crate) fn loopback_entry_visible() -> bool {
    false
}

/// 不要翻滚配置项的值」）：ComboBoxText/Scale 会捕获滚轮并改选中项/值
/// ——用户在设置页滚动页面时，指针恰好停在某个下拉框或滑杆上就把配置
/// 悄悄改了。给这类控件挂 capture 阶段竖直滚轮控制器：
/// ① consume 掉滚轮事件，控件默认 handler 收不到 → 配置值不动；
/// ② 同时把滚动量透传给外层 ScrolledWindow 的 vadjustment——页面照常
///    滚。只 consume 不驱动会让 combo 区域「滚不动」，与用户预期的
///    「翻滚的是页面不是值」相悖，两步缺一不可。
/// CheckButton/Entry/TextView 不响应滚轮改值，无需挂。
pub(crate) fn block_scroll_warp<W: IsA<gtk4::Widget>>(widget: &W, scroll: &ScrolledWindow) {
    let controller = EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    controller.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let vadj = scroll.vadjustment();
    controller.connect_scroll(move |_, _dx, dy| {
        // dy 为一次滚轮 tick 的竖直滚动量（鼠标轮 ±1/档，触摸板为像素）。
        // 步进取 adjustment 步进的实用下限（combo 行高量级），保证一档一滚。
        let step = vadj.step_increment().max(24.0);
        // clamp 到可用范围（ upper - page_size 为最大可滚值）。
        let max = (vadj.upper() - vadj.page_size()).max(vadj.lower());
        let next = (vadj.value() + dy * step).clamp(vadj.lower(), max);
        vadj.set_value(next);
        glib::Propagation::Stop
    });
    widget.add_controller(controller);
}

/// 把 watch_picture 控件坐标（像素）映射为画面归一化坐标 [0,1]×[0,1]。
///
/// `gtk_picture_init` 实证）——画面等比缩放、在控件内居中留边，渲染矩形≠控件
///
/// CONTAIN 语义：scale = min(cw/fw, ch/fh)，渲染矩形 rw×rh 在控件内居中；
/// 控件坐标先减居中偏移再除以渲染尺寸，越界 clamp 到 [0,1]（黑边区域落角点）。
/// 帧尚未到达（f≤0）或控件未分配（c≤0）时按控件自身尺寸退化，保证除零安全。
/// 铺满（复制模式）映射：控件坐标直接按控件尺寸归一化——GtkPicture
/// content_fit=FILL 时渲染矩形 = 控件矩形（无居中留边），与 CONTAIN 的
/// 居中偏移语义互斥。缺省安全兜底与 CONTAIN 版一致（除零保护）。
pub(crate) fn map_to_frame_fill(x: f64, y: f64, cw: f64, ch: f64) -> (f32, f32) {
    let nx = if cw > 0.0 { x / cw } else { 0.0 };
    let ny = if ch > 0.0 { y / ch } else { 0.0 };
    (nx.clamp(0.0, 1.0) as f32, ny.clamp(0.0, 1.0) as f32)
}

pub(crate) fn map_to_frame(x: f64, y: f64, cw: f64, ch: f64, fw: f64, fh: f64) -> (f32, f32) {
    if fw <= 0.0 || fh <= 0.0 || cw <= 0.0 || ch <= 0.0 {
        let nx = if cw > 0.0 { x / cw } else { 0.0 };
        let ny = if ch > 0.0 { y / ch } else { 0.0 };
        return (nx.clamp(0.0, 1.0) as f32, ny.clamp(0.0, 1.0) as f32);
    }
    let scale = (cw / fw).min(ch / fh);
    let (rw, rh) = (fw * scale, fh * scale);
    let (ox, oy) = ((cw - rw) / 2.0, (ch - rh) / 2.0);
    let nx = (x - ox) / rw;
    let ny = (y - oy) / rh;
    (nx.clamp(0.0, 1.0) as f32, ny.clamp(0.0, 1.0) as f32)
}
