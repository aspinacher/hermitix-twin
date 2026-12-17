//! 设置页子页签（界面重构 R203：单列长滚动 → 四个子页，一页一事）。
//!
//! 页签用自绘按钮组（不用 StackSwitcher）：标签走 i18n 登记可热切换，
//! 选中高亮由 stack 当前 visible child 单一事实源驱动（点击与语言切换共用重绘）。
//! 治理 wave G4（割裂源⑤）：页签栏并入页头行（sec_header 重 parent 进 head），
//! 旧独立页签带（带下边距的带样式）退役；按钮组胶囊形态与高亮机制零改动。

use super::*;
use gtk4::prelude::*;

/// 构建设置子页 stack + 页签栏（G4：bar 由 sec_header 并入页头行）。`pages`：
/// (stack 名, i18n 词条键, 滚动容器)。返回 (页签栏容器, stack)；stack 初始可见
/// 第一个子页。
pub(crate) fn build_settings_tabs(
    app: &AppRef,
    pages: &[(&'static str, &'static str, gtk4::ScrolledWindow)],
) -> (gtk4::Box, Stack) {
    let stack = Stack::new();
    stack.set_transition_type(StackTransitionType::Crossfade);
    stack.set_vexpand(true);
    let bar = Box::new(Orientation::Horizontal, 8);
    let mut buttons: Vec<(gtk4::Button, &'static str)> = Vec::new();
    for page in pages {
        let (name, title_key, scroll) = page;
        stack.add_named(scroll, Some(*name));
        let btn = Button::new();
        let key = *title_key;
        app.tr_text({
            let btn = btn.clone();
            move || btn.set_label(&tr!(key))
        });
        bar.append(&btn);
        buttons.push((btn, *name));
    }
    // 选中高亮：读 stack 当前 visible child 为单一事实源（点击与语言切换共用）。
    let highlight: std::rc::Rc<dyn Fn()> = {
        let stack = stack.clone();
        let buttons = buttons.clone();
        std::rc::Rc::new(move || {
            let cur = stack.visible_child_name();
            for (btn, name) in buttons.iter() {
                let mut classes: Vec<&str> = vec!["seg-btn"];
                if cur.as_deref() == Some(*name) {
                    classes.push("seg-btn-on");
                }
                btn.set_css_classes(&classes);
            }
        })
    };
    for (btn, name) in buttons {
        let st = stack.clone();
        let hl = highlight.clone();
        btn.connect_clicked(move |_| {
            st.set_visible_child_name(name);
            hl();
        });
    }
    // 程序化切子页不走点击路径（HT_UI_SHOT=setsec 调试钩子即此类）：
    // 挂 stack 的 visible-child notify 进同一重绘，页签高亮与 stack 恒同步。
    {
        let hl = highlight.clone();
        stack.connect_visible_child_notify(move |_| hl());
    }
    if let Some(first) = pages.first() {
        stack.set_visible_child_name(first.0);
    }
    // 语言切换重绘：标签重设后高亮态同步刷新（登记即执行一次）。
    app.tr_text({
        let hl = highlight.clone();
        move || hl()
    });
    (bar, stack)
}
