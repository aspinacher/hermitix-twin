//! apps_panel（P10 §3.4 图标轨第 3 项 · 二期②d · P10-A 应用目录对齐 Moonlight）：
//! 应用页——应用目录管理 UI。
//!
//! 一期为占位空态卡；②d 按规范 §5 二期升级为管理页；P10-A 对齐 Moonlight
//! 应用目录模型（Name + Command + Working Directory + Image Path）：
//! - **列表**：[`AppCatalog::list`] 渲染，一行一项（§3.4）：封面缩略（有图）/
//!   首字母占位砖（accent-dim 底 + 大首字，§3.1 AppTile 口径）+ 名称 + 启动命令
//!   小字（+ 工作目录行）+ 窗口标题提示 + 封面缺失警告（[`artwork_missing`]，
//!   只警告不拦截）；
//! - **添加/编辑**：名称（≤[`APP_NAME_MAX`] 前置提示）+ 启动命令（完整命令，可带
//!   参数/URI；exe 浏览按钮仅辅助填入路径）+ 可选工作目录（文件夹对话框）+ 可选
//!   窗口标题提示 + 可选封面图（对话框选图）→ [`AppCatalog::add`] /
//!   [`AppCatalog::update`]。手动添加语义（无自动扫描检测——与 Moonlight 一致）；
//!   目录条目一律普通条目可编辑（「桌面」为采集保留 id，不在目录特殊化）。
//!   校验错（InvalidArgument）落状态行提示，不崩；
//! - **删除**：每行删除按钮 → [`AppCatalog::remove`](id)。
//!
//! 线程口径（v1，任务②d 明示）：AppCatalog 是「读→改→原子写」快速文件 IO，
//! 直接在 UI 线程调用（与设置页 config.save 同口径；目录条目量级小，可接受）。
//! 异步化留待后续期，v1 不做。
//!
//! 遗留（P10-A 记录）：网格磁贴的封面图片渲染未随本任务落地（列表缩略在位）；
//! 启动语义（点击启动进程 = Moonlight B 范围）不在本页，start_app 仍为附加
//! 已运行窗（②c 口径）。
//!
//! 样式：Moonlight 规范 §3.4（分组卡片 = section-card、一行一项、深色）+ §1 色板。
//! 占位砖/缩略圆角 CSS 由本文件 `ensure_apps_tile_css` 安装（显示级、一次性）；
//! 色值取自 [`theme::current_palette`]（accent-dim = `brand_200`）——与 theme.rs
//! CSS 变量体系同源，本任务不改 theme.rs 本体（范围纪律）。
use super::*;

use gtk4::{ContentFit, FileChooserAction, FileChooserNative, FileFilter};
use hermitix_core::{artwork_missing, AppCatalog, AppEntry, APP_NAME_MAX};

/// 缩略图/占位砖边长（px）：§3.1 AppTile 封面缩略。
const APP_TILE_PX: i32 = 44;

/// 编辑态（P10-A）：`Some(id)` = 正在编辑该条目，`None` = 添加模式。表单与
/// 行内编辑按钮共享同一状态源（Rc 共享 + RefCell  interior mutability）。
type EditingState = std::rc::Rc<std::cell::RefCell<Option<String>>>;

/// 行内编辑回调类型（行构建器只负责触发，表单填充/编辑态切换在页面构建处）。
type OnEdit = std::rc::Rc<dyn Fn(&AppEntry)>;

/// 安装应用页磁贴 CSS（显示级一次性，APPLICATION 档与 theme.rs 相同）。
///
/// 只含本文件专用类：`.app-tile-fb` 首字母占位砖（accent-dim 底 + 大首字，
/// §3.1）与 `.app-art` 缩略图圆角。色值取 [`theme::current_palette`]——与 §1
/// 色板同源，不做第二份硬编码色板。
fn ensure_apps_tile_css() {
    static INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if INSTALLED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    let p = theme::current_palette();
    let css_text = ".app-tile-fb { background-color: FB_COLOR; color: FG_COLOR; border-radius: 10px; font-size: 20px; font-weight: 700; } .app-art { border-radius: 10px; }"
        .replace("FB_COLOR", p.brand_200)
        .replace("FG_COLOR", p.text_1);
    let css = CssProvider::new();
    css.load_from_data(&css_text);
    style_context_add_provider_for_display(
        &display,
        &css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// 状态行写入（添加/编辑/删除/列表读取结果）：成功 = success 色、失败 = error-text
/// 两档（§3.5 非模态提示；错误驻留到下一次操作，与设置页同口径）。
fn set_apps_status(status: &Label, text: &str, is_error: bool) {
    let classes: [&str; 1] = if is_error {
        ["error-text"]
    } else {
        ["online-text"]
    };
    status.set_css_classes(&classes);
    status.set_text(text);
}

/// 表单行左侧标签（定宽、一行一项口径）；文案经 i18n 登记（语言切换即时重设）。
fn field_label(app: &AppRef, key: &'static str) -> Label {
    let l = Label::new(None);
    l.set_width_request(118);
    l.set_xalign(0.0);
    l.set_valign(Align::Center);
    app.tr_text({
        let l = l.clone();
        move || l.set_text(&tr!(key))
    });
    l
}

/// 打开 GTK4 原生文件选择对话框选文件：按 patterns 过滤，选中后把绝对路径
/// 字符串交给 on_pick。取消/出错静默（用户可重选；状态行不占用——非错误语义）。
///
/// 用 FileChooserNative 而非 FileDialog：后者在 gtk4-rs 0.11 仅随 v4_10 feature
/// 导出，本工程 gtk4 features 为 v4_6+v4_8（根 Cargo.toml，不在本任务范围）；
/// FileChooserNative 在该 feature 组合下未标记废弃（废弃仅随 v4_10 门控）。
/// 将来工作区启用 v4_10 后可等价换回 FileDialog。
fn pick_file(
    app: &AppRef,
    title_key: &'static str,
    filter_name_key: &'static str,
    patterns: &[&str],
    on_pick: impl Fn(String) + 'static,
) {
    let dialog = FileChooserNative::new(
        Some(&tr!(title_key)),
        Some(&app.win),
        FileChooserAction::Open,
        None,
        None,
    );
    let filter = FileFilter::new();
    filter.set_name(Some(&tr!(filter_name_key)));
    for p in patterns {
        filter.add_pattern(p);
    }
    dialog.add_filter(&filter);
    dialog.run_async(move |d, response| {
        // Ok/Accept = 用户确认选择（响应值随 GTK 版本有差异，两者都认）；取消/关闭静默。
        if response == gtk4::ResponseType::Ok || response == gtk4::ResponseType::Accept {
            if let Some(path) = d.file().and_then(|f| f.path()) {
                on_pick(path.to_string_lossy().into_owned());
            }
        }
        d.destroy();
    });
}

/// 打开 GTK4 原生文件夹选择对话框（P10-A 工作目录）：选中后把绝对路径字符串
/// 交给 on_pick。取消/出错静默（[`pick_file`] 同口径，不挂文件过滤器）。
fn pick_folder(app: &AppRef, title_key: &'static str, on_pick: impl Fn(String) + 'static) {
    let dialog = FileChooserNative::new(
        Some(&tr!(title_key)),
        Some(&app.win),
        FileChooserAction::SelectFolder,
        None,
        None,
    );
    dialog.run_async(move |d, response| {
        if response == gtk4::ResponseType::Ok || response == gtk4::ResponseType::Accept {
            if let Some(path) = d.file().and_then(|f| f.path()) {
                on_pick(path.to_string_lossy().into_owned());
            }
        }
        d.destroy();
    });
}

/// 提交按钮文案随编辑态切换（P10-A）：编辑中 = 「保存」，否则 = 「添加应用」。
/// 构建期经 [`App::tr_text`] 登记（语言切换即时重设）；模式切换时手动重调。
fn refresh_submit_label(submit: &Button, editing: &EditingState) {
    // 词条先绑 let 再传引用：tr! 临时值不得在 if 表达式里借给 set_label（E0716）。
    let editing_now = editing.borrow().is_some();
    let label = if editing_now {
        tr!("apps.save")
    } else {
        tr!("apps.add_submit")
    };
    submit.set_label(&label);
}

/// 复位表单到添加模式（P10-A）：清空字段、退出编辑态、隐藏取消按钮、还原
/// 提交按钮文案。添加成功 / 保存成功 / 取消 / 编辑未命中（幂等）共用。
// 8 参：表单五控件 + 编辑态 + 两按钮直传（io.rs/rotation.rs 同范式；打包结构体
// 反而增加生命周期负担）。
#[allow(clippy::too_many_arguments)]
fn reset_apps_form(
    name: &Entry,
    cmd: &Entry,
    wd: &Entry,
    hint: &Entry,
    art: &Entry,
    editing: &EditingState,
    cancel: &Button,
    submit: &Button,
) {
    name.set_text("");
    cmd.set_text("");
    wd.set_text("");
    hint.set_text("");
    art.set_text("");
    *editing.borrow_mut() = None;
    cancel.set_visible(false);
    refresh_submit_label(submit, editing);
}

/// 列表一行（§3.4 一行一项）：缩略 + 名称/启动命令/工作目录/提示/缺封面告警
/// 多行信息 + 编辑/删除按钮（P10-A：目录条目一律普通条目，可编辑可删除）。
fn build_app_row(
    app: &AppRef,
    entry: &AppEntry,
    list: &Box,
    status: &Label,
    on_edit: &OnEdit,
) -> Box {
    let row = Box::new(Orientation::Horizontal, 10);
    row.set_valign(Align::Center);

    // ---- 缩略：封面图铺满或首字母占位砖（§3.1 AppTile 口径；缺图只警告）----
    if !artwork_missing(entry) {
        let pic = Picture::new();
        pic.set_filename(entry.artwork_path.as_deref());
        pic.set_content_fit(ContentFit::Cover);
        pic.set_size_request(APP_TILE_PX, APP_TILE_PX);
        pic.set_css_classes(&["app-art"]);
        row.append(&pic);
    } else {
        let first = entry.name.chars().next().unwrap_or('·').to_string();
        let tile = Box::new(Orientation::Vertical, 0);
        tile.set_size_request(APP_TILE_PX, APP_TILE_PX);
        tile.set_css_classes(&["app-tile-fb"]);
        let ch = Label::new(None);
        ch.set_text(&first);
        ch.set_halign(Align::Center);
        ch.set_valign(Align::Center);
        ch.set_hexpand(true);
        ch.set_vexpand(true);
        tile.append(&ch);
        row.append(&tile);
    }

    // ---- 信息列：名称 + 启动命令（+ 工作目录 + 窗口标题提示 + 封面缺失告警）----
    let col = Box::new(Orientation::Vertical, 2);
    col.set_hexpand(true);
    let name = Label::new(None);
    name.set_text(&entry.name);
    name.set_xalign(0.0);
    name.set_css_classes(&["tile-name"]);
    name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    col.append(&name);
    // P10-A：小字行显示启动命令（command 缺失回落 exe_path 镜像——加载迁移保证
    // command 恒有值，回落只防御手工损坏数据）。
    let cmd_text = entry
        .command
        .as_deref()
        .unwrap_or(&entry.exe_path)
        .to_string();
    let exe = Label::new(None);
    exe.set_text(&cmd_text);
    exe.set_xalign(0.0);
    exe.set_css_classes(&["muted"]);
    exe.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    exe.set_tooltip_text(Some(&cmd_text));
    col.append(&exe);
    if let Some(wd) = entry
        .working_dir
        .as_deref()
        .filter(|w| !w.trim().is_empty())
    {
        let w = Label::new(None);
        let wd = wd.to_string();
        app.tr_text({
            let w = w.clone();
            move || w.set_text(&trf!("apps.row_wd", &[("wd", &wd)]))
        });
        w.set_xalign(0.0);
        w.set_css_classes(&["muted"]);
        col.append(&w);
    }
    if let Some(hint) = entry
        .window_title_hint
        .as_deref()
        .filter(|h| !h.trim().is_empty())
    {
        let h = Label::new(None);
        let hint = hint.to_string();
        app.tr_text({
            let h = h.clone();
            move || h.set_text(&trf!("apps.row_hint", &[("h", &hint)]))
        });
        h.set_xalign(0.0);
        h.set_css_classes(&["muted"]);
        col.append(&h);
    }
    if artwork_missing(entry) {
        let w = Label::new(None);
        app.tr_text({
            let w = w.clone();
            move || w.set_text(&tr!("apps.artwork_missing"))
        });
        w.set_xalign(0.0);
        w.set_css_classes(&["warn-text"]);
        col.append(&w);
    }
    row.append(&col);

    // ---- 编辑按钮（P10-A）：行内 → 填充表单 + 进入编辑态（on_edit 回调）。----
    let edit = Button::new();
    {
        let b = edit.clone();
        app.tr_text(move || b.set_label(&tr!("apps.edit")));
    }
    edit.set_css_classes(&["flat"]);
    edit.set_valign(Align::Center);
    {
        let b = edit.clone();
        app.tr_text(move || b.set_tooltip_text(Some(&tr!("apps.edit_tip"))));
    }
    let entry_for_edit = entry.clone();
    let on_edit_click = OnEdit::clone(on_edit);
    edit.connect_clicked(move |_| on_edit_click(&entry_for_edit));
    row.append(&edit);

    // ---- 删除按钮（行内 → AppCatalog::remove；幂等删除未命中静默刷新）----
    let del = Button::new();
    {
        let b = del.clone();
        app.tr_text(move || b.set_label(&tr!("btn.del")));
    }
    del.set_css_classes(&["btn-danger-quiet"]);
    del.set_valign(Align::Center);
    {
        let b = del.clone();
        app.tr_text(move || b.set_tooltip_text(Some(&tr!("apps.del_tip"))));
    }
    let app_del = app.clone();
    let list_del = list.clone();
    let status_del = status.clone();
    let id = entry.id.clone();
    let name_for_msg = entry.name.clone();
    let on_edit_del = OnEdit::clone(on_edit);
    del.connect_clicked(move |_| {
        // v1：UI 线程快速文件 IO（模块头注释口径）。
        match AppCatalog::remove(&id) {
            Ok(true) => {
                set_apps_status(
                    &status_del,
                    &trf!("apps.removed", &[("name", &name_for_msg)]),
                    false,
                );
                rebuild_apps_list(&app_del, &list_del, &status_del, &on_edit_del);
            }
            Ok(false) => {
                // 幂等删除未命中（条目已不在，多实例竞态）：静默刷新列表。
                rebuild_apps_list(&app_del, &list_del, &status_del, &on_edit_del);
            }
            Err(e) => {
                set_apps_status(&status_del, &e.to_string(), true);
            }
        }
    });
    row.append(&del);
    row
}

/// 重建应用列表（构建时 + 添加/编辑/删除后调用）。list() 对缺失/损坏自落空目录，
/// 仅真实 IO 错误落错误状态行。
fn rebuild_apps_list(app: &AppRef, list: &Box, status: &Label, on_edit: &OnEdit) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    let entries = match AppCatalog::list() {
        Ok(v) => v,
        Err(e) => {
            set_apps_status(
                status,
                &trf!("apps.list_failed", &[("e", &e.to_string())]),
                true,
            );
            return;
        }
    };
    if entries.is_empty() {
        let empty = Label::new(None);
        app.tr_text({
            let l = empty.clone();
            move || l.set_text(&tr!("apps.empty"))
        });
        empty.set_xalign(0.0);
        empty.set_wrap(true);
        empty.set_css_classes(&["muted"]);
        list.append(&empty);
        return;
    }
    for entry in &entries {
        let row = build_app_row(app, entry, list, status, on_edit);
        list.append(&row);
    }
}

/// 应用页：目录列表卡 + 添加/编辑表单卡（§3.4 分组卡片；页面套 ScrolledWindow）。
pub(crate) fn build_apps_page(app: &AppRef) -> gtk4::Widget {
    ensure_apps_tile_css();
    let page = Box::new(Orientation::Vertical, 16);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(20);
    page.append(&page_header(app, "apps.title", "apps.subtitle"));

    // ---- 添加/编辑表单卡（一行一项；名称限长前置提示在标签文案）----
    let (add_card, _add_head, add_content) = section_card(app, "apps.add_title");
    let status = Label::new(None);
    status.set_widget_name("apps_status");
    status.set_xalign(0.0);
    status.set_wrap(true);

    // 编辑态（P10-A）：None = 添加模式；Some(id) = 编辑中。
    let editing: EditingState = std::rc::Rc::new(std::cell::RefCell::new(None));

    // 名称行。
    let name_entry = Entry::new();
    name_entry.set_widget_name("apps_name_entry");
    {
        let w = name_entry.clone();
        app.tr_text(move || w.set_placeholder_text(Some(&tr!("apps.ph.name"))));
    }
    let name_label = Label::new(None);
    name_label.set_width_request(118);
    name_label.set_xalign(0.0);
    name_label.set_valign(Align::Center);
    {
        let l = name_label.clone();
        app.tr_text(move || {
            l.set_text(&trf!(
                "apps.name_label",
                &[("max", &APP_NAME_MAX.to_string())]
            ))
        });
    }
    let name_row = Box::new(Orientation::Horizontal, 8);
    name_row.append(&name_label);
    name_row.append(&name_entry);
    add_content.append(&name_row);

    // 启动命令行（P10-A）：完整命令（可带参数/URI）；exe 浏览按钮仅辅助填入路径。
    let cmd_entry = Entry::new();
    cmd_entry.set_widget_name("apps_cmd_entry");
    cmd_entry.set_hexpand(true);
    {
        let w = cmd_entry.clone();
        app.tr_text(move || w.set_placeholder_text(Some(&tr!("apps.ph.cmd"))));
    }
    let cmd_browse = Button::new();
    {
        let b = cmd_browse.clone();
        app.tr_text(move || b.set_label(&tr!("apps.browse")));
    }
    {
        let app_b = app.clone();
        let entry = cmd_entry.clone();
        cmd_browse.connect_clicked(move |_| {
            // 闭包体内克隆：外层是 Fn（可多次点击），每次须把新克隆交给内层回调。
            let target = entry.clone();
            pick_file(
                &app_b,
                "apps.dlg.exe",
                "apps.filter.exe",
                &["*.exe"],
                move |path| target.set_text(&path),
            );
        });
    }
    let cmd_row = Box::new(Orientation::Horizontal, 8);
    cmd_row.append(&field_label(app, "apps.cmd_label"));
    cmd_row.append(&cmd_entry);
    cmd_row.append(&cmd_browse);
    add_content.append(&cmd_row);

    // 工作目录行（P10-A，可选）：文件夹对话框；空 = None（启动语义属 B 范围）。
    let wd_entry = Entry::new();
    wd_entry.set_widget_name("apps_wd_entry");
    wd_entry.set_hexpand(true);
    {
        let w = wd_entry.clone();
        app.tr_text(move || w.set_placeholder_text(Some(&tr!("apps.ph.wd"))));
    }
    let wd_browse = Button::new();
    {
        let b = wd_browse.clone();
        app.tr_text(move || b.set_label(&tr!("apps.browse")));
    }
    {
        let app_w = app.clone();
        let entry = wd_entry.clone();
        wd_browse.connect_clicked(move |_| {
            let target = entry.clone();
            pick_folder(&app_w, "apps.dlg.wd", move |path| target.set_text(&path));
        });
    }
    let wd_row = Box::new(Orientation::Horizontal, 8);
    wd_row.append(&field_label(app, "apps.wd_label"));
    wd_row.append(&wd_entry);
    wd_row.append(&wd_browse);
    add_content.append(&wd_row);

    // 窗口标题提示行（可选；串流端按窗口标题把已有窗口对应到本条目）。
    let hint_entry = Entry::new();
    hint_entry.set_widget_name("apps_hint_entry");
    hint_entry.set_hexpand(true);
    {
        let w = hint_entry.clone();
        app.tr_text(move || w.set_placeholder_text(Some(&tr!("apps.ph.hint"))));
    }
    let hint_row = Box::new(Orientation::Horizontal, 8);
    hint_row.append(&field_label(app, "apps.hint_label"));
    hint_row.append(&hint_entry);
    add_content.append(&hint_row);

    // 封面图行（可选；FileDialog 选图；缺图只警告不拦截——§3.1）。
    let art_entry = Entry::new();
    art_entry.set_widget_name("apps_artwork_entry");
    art_entry.set_hexpand(true);
    art_entry.set_editable(false); // 路径只由浏览按钮写入（防手输错路径）。
    {
        let w = art_entry.clone();
        app.tr_text(move || w.set_placeholder_text(Some(&tr!("apps.ph.artwork"))));
    }
    let art_browse = Button::new();
    {
        let b = art_browse.clone();
        app.tr_text(move || b.set_label(&tr!("apps.browse")));
    }
    {
        let app_a = app.clone();
        let entry = art_entry.clone();
        art_browse.connect_clicked(move |_| {
            // 闭包体内克隆：外层是 Fn（可多次点击），每次须把新克隆交给内层回调。
            let target = entry.clone();
            pick_file(
                &app_a,
                "apps.dlg.art",
                "apps.filter.image",
                &["*.png", "*.jpg", "*.jpeg", "*.webp", "*.bmp"],
                move |path| target.set_text(&path),
            );
        });
    }
    let art_clear = Button::new();
    {
        let b = art_clear.clone();
        app.tr_text(move || b.set_label(&tr!("apps.artwork_clear")));
    }
    art_clear.set_css_classes(&["flat"]);
    {
        let entry = art_entry.clone();
        art_clear.connect_clicked(move |_| entry.set_text(""));
    }
    let art_row = Box::new(Orientation::Horizontal, 8);
    art_row.append(&field_label(app, "apps.artwork_label"));
    art_row.append(&art_entry);
    art_row.append(&art_browse);
    art_row.append(&art_clear);
    add_content.append(&art_row);

    // 提交行：accent 主按钮（suggested-action；编辑态文案切「保存」）+ 取消按钮
    // （编辑态才显示）+ 状态行（§3.5 非模态；错误驻留）。
    let add_btn = Button::new();
    add_btn.set_widget_name("apps_add_btn");
    add_btn.set_css_classes(&["suggested-action"]);
    app.tr_text({
        let s = add_btn.clone();
        let e = std::rc::Rc::clone(&editing);
        move || refresh_submit_label(&s, &e)
    });
    let cancel_btn = Button::new();
    cancel_btn.set_widget_name("apps_cancel_btn");
    cancel_btn.set_css_classes(&["flat"]);
    {
        let b = cancel_btn.clone();
        app.tr_text(move || b.set_label(&tr!("btn.cancel"))); // 复用既有双表键 btn.cancel（不另立 apps.cancel）。
    }
    cancel_btn.set_visible(false);
    let submit_row = Box::new(Orientation::Horizontal, 8);
    submit_row.append(&add_btn);
    submit_row.append(&cancel_btn);
    add_content.append(&submit_row);
    add_content.append(&status);

    // ---- 目录列表卡（§3.4 分组卡；一行一项）----
    let (list_card, _list_head, list_content) = section_card(app, "apps.list_title");
    let apps_list = Box::new(Orientation::Vertical, 6);
    apps_list.set_widget_name("apps_list");
    list_content.append(&apps_list);

    // 行内编辑回调（P10-A）：填充表单 + 进入编辑态（提交按钮切「保存」、取消显形）。
    // 捕获纪律：本闭包在独立块内克隆一份句柄（glib 句柄引用计数，克隆廉价），
    // 不移动外层原件——提交/取消闭包还要各自再克隆。
    let on_edit: OnEdit = {
        let n = name_entry.clone();
        let c = cmd_entry.clone();
        let w = wd_entry.clone();
        let h = hint_entry.clone();
        let a = art_entry.clone();
        let ed = std::rc::Rc::clone(&editing);
        let cb = cancel_btn.clone();
        let sb = add_btn.clone();
        let st = status.clone();
        std::rc::Rc::new(move |entry: &AppEntry| {
            n.set_text(&entry.name);
            c.set_text(entry.command.as_deref().unwrap_or(&entry.exe_path));
            w.set_text(entry.working_dir.as_deref().unwrap_or(""));
            h.set_text(entry.window_title_hint.as_deref().unwrap_or(""));
            a.set_text(entry.artwork_path.as_deref().unwrap_or(""));
            *ed.borrow_mut() = Some(entry.id.clone());
            cb.set_visible(true);
            refresh_submit_label(&sb, &ed);
            let nm = entry.name.clone();
            set_apps_status(&st, &trf!("apps.editing", &[("name", &nm)]), false);
        })
    };

    // 提交动作：编辑态 → AppCatalog::update；添加态 → AppCatalog::add。
    // 校验 InvalidArgument → 状态行提示，不崩；成功/幂等未命中 → 复位表单刷新列表。
    {
        let app_add = app.clone();
        let list = apps_list.clone();
        let st = status.clone();
        let n = name_entry.clone();
        let c = cmd_entry.clone();
        let w = wd_entry.clone();
        let h = hint_entry.clone();
        let a = art_entry.clone();
        let ed = std::rc::Rc::clone(&editing);
        let cb = cancel_btn.clone();
        let sb = add_btn.clone();
        let oe = OnEdit::clone(&on_edit);
        add_btn.connect_clicked(move |_| {
            let name = n.text().trim().to_string();
            let cmd = c.text().trim().to_string();
            let wd = w.text().trim().to_string();
            let hint = h.text().trim().to_string();
            let art = a.text().trim().to_string();
            let wd_opt = (!wd.is_empty()).then_some(wd);
            let hint_opt = (!hint.is_empty()).then_some(hint);
            let art_opt = (!art.is_empty()).then_some(art);
            let editing_id = ed.borrow().clone();
            // v1：UI 线程快速文件 IO（模块头注释口径）。
            match editing_id {
                Some(id) => match AppCatalog::update(&id, &name, &cmd, wd_opt, hint_opt, art_opt) {
                    Ok(true) => {
                        reset_apps_form(&n, &c, &w, &h, &a, &ed, &cb, &sb);
                        set_apps_status(&st, &trf!("apps.updated", &[("name", &name)]), false);
                        rebuild_apps_list(&app_add, &list, &st, &oe);
                    }
                    Ok(false) => {
                        // 幂等未命中（条目已被删，多实例竞态）：复位回添加模式并刷新。
                        reset_apps_form(&n, &c, &w, &h, &a, &ed, &cb, &sb);
                        rebuild_apps_list(&app_add, &list, &st, &oe);
                    }
                    Err(err) => {
                        set_apps_status(&st, &err.to_string(), true);
                    }
                },
                None => match AppCatalog::add(&name, &cmd, wd_opt, hint_opt, art_opt) {
                    Ok(entry) => {
                        reset_apps_form(&n, &c, &w, &h, &a, &ed, &cb, &sb);
                        set_apps_status(&st, &trf!("apps.added", &[("name", &entry.name)]), false);
                        rebuild_apps_list(&app_add, &list, &st, &oe);
                    }
                    Err(err) => {
                        set_apps_status(&st, &err.to_string(), true);
                    }
                },
            }
        });
    }

    // 取消动作（P10-A）：复位表单回添加模式（列表未变，不重建）。
    {
        let n = name_entry.clone();
        let c = cmd_entry.clone();
        let w = wd_entry.clone();
        let h = hint_entry.clone();
        let a = art_entry.clone();
        let ed = std::rc::Rc::clone(&editing);
        let cb = cancel_btn.clone();
        let sb = add_btn.clone();
        cancel_btn.connect_clicked(move |_| {
            reset_apps_form(&n, &c, &w, &h, &a, &ed, &cb, &sb);
        });
    }

    page.append(&list_card);
    page.append(&add_card);

    rebuild_apps_list(app, &apps_list, &status, &on_edit);

    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.into()
}
