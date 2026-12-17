//! apps_panel（P10 §3.4 图标轨第 3 项）：应用页——二期占位。
//!
//! 二期（规范 §5）：主机侧自管应用目录（名称 + exe 路径 + 封面配置）+ 协议
//! list_apps/CaptureApp + 磁贴网格（AppTile）。一期只保留入口与空态说明，
//! 功能零删减口径下先占位、不造数据。
use super::*;

pub(crate) fn build_apps_page(app: &AppRef) -> gtk4::Widget {
    let page = Box::new(Orientation::Vertical, 16);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(20);
    page.append(&page_header(app, "apps.title", "apps.subtitle"));

    let (card, _head, content) = section_card(app, "apps.title");
    let empty = Label::new(None);
    app.tr_text({
        let e = empty.clone();
        move || e.set_text(&tr!("apps.empty"))
    });
    empty.set_css_classes(&["muted"]);
    empty.set_xalign(0.0);
    empty.set_wrap(true);
    content.append(&empty);
    page.append(&card);

    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.into()
}
