//! 通用控件与纯函数 helper（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 页头/分区卡/导航行/日志高度/CSS/图标主题等跨页共用件集中在此。
use super::*;

/// M4-E：下拉选中标签 → 显示模式（纯函数，单测覆盖四种模式往返）。
pub(crate) fn display_mode_by_label(label: &str) -> Option<DisplayMode> {
    DisplayMode::ALL.into_iter().find(|m| m.label() == label)
}

/// M4-E：显示模式回执 → 状态行文案（区分成功切换/拒绝/回退；纯函数，单测覆盖）。
pub(crate) fn display_status_text(report: &DisplayReport) -> String {
    let prefix = if report.applied {
        trf!("display.switched", &[("mode", &report.mode.label().to_string())])
    } else {
        trf!("display.not_switched", &[("mode", &report.mode.label().to_string())])
    };
    format!(
        "{prefix}{}（对方 {} 台显示器）",
        report.detail,
        report.displays.len()
    )
}

/// 日志区域切换按钮文案（R2 P1 起经词条表：语言切换后新状态文案随语言；
/// 纯函数保留——状态→键的映射仍可单测，两个键都进词条表）。
pub(crate) fn log_toggle_label(visible: bool) -> String {
    if visible {
        tr!("btn.log_hide")
    } else {
        tr!("btn.log_show")
    }
}

/// 日志面板高度钳制（像素）：界于 [LOG_HEIGHT_MIN, LOG_HEIGHT_MAX]（纯函数，单测覆盖）。
pub(crate) fn clamp_log_height(px: i32) -> u32 {
    px.clamp(LOG_HEIGHT_MIN, LOG_HEIGHT_MAX) as u32
}

/// v0.4.9 CSD → v0.5.0 迁正：从 GdkToplevel 层关闭原生窗口边框（标题栏与
/// 系统 □—×），现为**保险路径**（主路径 = GtkWindow::set_decorated(false)，
/// 见 build() 的 shell 组装处）。
///
/// 架构变迁（用户实机反馈「按钮多了一份」驱动）：
/// - v0.4.9 假设「GdkToplevel 层单独 set_decorated(false) 可清 Win32 样式位」，
///   实机未生效（原生 □—× 与自绘按钮并存）；
/// - v0.4.9 第一阶段曾用 `GtkWindow::set_decorated(false)`，实证**可**清
///   Win32 样式位，但它同时把 set_titlebar 注册的自定义 titlebar 整体置为
///   不可见（源码 gtkwindow.c update_csd_visibility：
///   `visible = !priv->fullscreen && priv->decorated;`——v0.4.9 第一阶段
///   用户反馈「按钮没了、窗口不能移动」即此因）；
/// - v0.5.0 定案：`GtkWindow::set_decorated(false)` + header 改为内容区子件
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
/// 注册 bundle 自带的 Adwaita 图标主题（v0.4.9 修复「侧栏图标全部变成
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
/// v0.5.0：下载走 `download_with_retry`（4 次尝试 + 30/90/240s 退避），
/// 每次失败写更新日志；彻底失败保留当前稳定版本不变（替换未开始）。
pub(crate) fn download_once(tx: &async_channel::Sender<UiMessage>, busy: &AtomicBool) {
    let send = |phase: &UpdatePhase| {
        let _ = tx.send_blocking(UiMessage::Update(phase.clone()));
    };
    // 下载需要资产直链：重新拉清单（检查结果只带版本号，不带 URL）。
    let asset = match updater::Manifest::fetch(updater::MANIFEST_URL).and_then(|m| {
        m.win64_asset().cloned().ok_or_else(|| {
            hermitix_core::HermitixError::Protocol("更新清单中没有 Windows 制品".into())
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
/// 页头（v0.4.4 布局重设计统一）：页面大标题 + 副标题说明，供各内容页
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

/// 分区卡（v0.4.4 布局重设计统一）：表面色 + 描边 + 圆角容器，取代旧的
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

/// 侧边栏导航行：图标 + 文案。文案经 i18n 登记（R2 P1：语言切换即时重设）。
pub(crate) fn nav_row(app: &AppRef, icon: &str, label_key: &'static str) -> ListBoxRow {
    let row = ListBoxRow::new();
    let row_box = Box::new(Orientation::Horizontal, 8);
    row_box.set_margin_start(12);
    row_box.set_margin_end(12);
    row_box.set_margin_top(8);
    row_box.set_margin_bottom(8);
    let img = Image::from_icon_name(icon);
    img.set_pixel_size(16);
    img.set_css_classes(&["nav-icon"]);
    row_box.append(&img);
    let text = Label::new(None);
    text.set_xalign(0.0);
    app.tr_text({
        let text = text.clone();
        move || text.set_text(&tr!(label_key))
    });
    row_box.append(&text);
    row.set_child(Some(&row_box));
    row
}

/// 侧边栏（v0.4.4 布局重设计）：品牌头（图标 + 应用名 + 版本）+ 导航列表。
/// 行序即索引：0=远程协助 1=设备管理 2=系统设置（独立页面，不再是弹窗）。
/// v0.5.0：导航项统一四字中文（远程协助/设备管理/系统设置）。
pub(crate) fn build_sidebar(app: &AppRef) -> Box {
    let root = Box::new(Orientation::Vertical, 0);
    // v0.5.2：品牌头（图标+应用名+版本）整体移除——应用名标题按用户裁决
    // 「标题应该在标题栏」移入 HeaderBar（pack_start），侧栏不再重复展示。
    let nav = app.nav_list.clone();
    nav.set_css_classes(&["nav-sidebar"]);
    nav.set_selection_mode(SelectionMode::Single);
    // v0.5.0：导航项统一四字中文（用户反馈「菜单取名最好都是四字中文」）——
    // 远程协助/设备管理/系统设置，整齐不别扭。
    nav.append(&nav_row(
        app,
        "network-transmit-receive-symbolic",
        "nav.assist",
    ));
    nav.append(&nav_row(app, "computer-symbolic", "nav.devices"));
    nav.append(&nav_row(app, "emblem-system-symbolic", "nav.settings"));
    {
        let app = app.clone();
        nav.connect_row_selected(move |_, row| {
            if app.nav_syncing.get() {
                return;
            }
            let Some(row) = row else { return };
            let idx = row.index();
            if app.page.get() == PAGE_WATCH {
                // 观看中不切页：会话在后台继续，先用观看页「断开」结束会话。
                app.nav_syncing.set(true);
                app.sync_nav_selection();
                app.nav_syncing.set(false);
                app.header_status.set_text(
                    "观看中 — 会话进行时不能换页；请先回观看页点「断开」结束会话，再切换页面。",
                );
                return;
            }
            let page = match idx {
                0 => PAGE_RA,
                1 => PAGE_DEV,
                _ => PAGE_SET,
            };
            app.switch_nav_page(page);
        });
    }
    // 初始选中跟随默认首屏（远程协助）。
    app.sync_nav_selection();
    // 导航列表装进不传播自然高度的滚动窗口（Standard GTK4 idiom）：
    // ① 启动期 GtkPaned 对 start_child 以 0 尺寸测量时，Plain ListBox 会把
    //    导航列表的完整最小高度上报给外层水平容器，触发 GTK "Trying to
    //    measure GtkBox for height of 0, but it needs at least N" 启动告警
    //    （v0.4.2 前既有；propagate_natural_height(false)
    //    使本容器最小高度为 0，噪声消失）；
    // ② 顺带获得矮窗口韧性：空间不足时导航自身滚动，而不是把内容区挤变形。
    let nav_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .propagate_natural_height(false)
        .build();
    nav_scroll.set_child(Some(&nav));
    root.append(&nav_scroll);
    root
}

pub(crate) fn dump_host_pin(pin: &str) {
    if std::env::var_os("HT_DUMP_PIN").is_none() {
        return;
    }
    let path = hermitix_core::paths::app_data_dir().join("pin.txt");
    dump_host_pin_to(&path, pin);
}

pub(crate) fn dump_host_pin_to(path: &std::path::Path, pin: &str) {
    match std::fs::write(path, pin.trim()) {
        Ok(()) => tracing::info!("HT_DUMP_PIN：当前配对码已写入 {}", path.display()),
        Err(e) => tracing::warn!("HT_DUMP_PIN：写入 {} 失败：{e}", path.display()),
    }
}

pub(crate) fn loopback_entry_visible() -> bool {
    static SHOW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SHOW.get_or_init(|| std::env::var_os("HT_SHOW_LOOPBACK").is_some())
}

/// 拦截滚轮对设置项值的误改（v0.5.4 用户报障：「设置页，在翻滚的时候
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
/// 背景：GtkPicture 默认 content_fit = GTK_CONTENT_FIT_CONTAIN（gtkpicture.c
/// `gtk_picture_init` 实证）——画面等比缩放、在控件内居中留边，渲染矩形≠控件
/// 分配矩形。旧实现直接以解码帧尺寸为分母缩放控件坐标，窗口尺寸≠帧尺寸时
/// 产生系统性偏移（用户现场报障「鼠标漂移、操作困难」的直接根因）。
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
