//! status_pill（P10 §3.5）：非模态状态药丸。
//!
//! 底部居中深色 pill（elevated 底 + text）；信息档 3.5s 自隐，错误档驻留到
//! 下一次操作（切页/下一次提示）。替代部分系统弹窗场景（规范：不用系统级
//! 弹窗，OS 权限对话框除外）。
use super::*;

/// 构建状态药丸（挂在窗口级 Overlay 顶层；初始隐藏）。App 持有壳与标签。
pub(crate) fn build_status_pill(app: &AppRef) -> Box {
    let pill = app.status_pill.clone();
    pill.set_css_classes(&["status-pill"]);
    pill.set_halign(Align::Center);
    pill.set_valign(Align::End);
    pill.set_margin_bottom(24);
    pill.set_visible(false);
    let label = app.status_pill_label.clone();
    label.set_xalign(0.5);
    label.set_wrap(true);
    label.set_max_width_chars(60);
    pill.append(&label);
    pill
}

impl App {
    /// 显示状态药丸（§3.5）：info 档 3.5s 自隐；error 档驻留到下一次操作。
    /// 世代号防「旧计时器把新提示提前收掉」。
    pub(crate) fn show_status_pill(&self, text: &str, error: bool) {
        self.status_pill_label.set_text(text);
        let classes: Vec<&str> = if error {
            vec!["status-pill", "status-pill-error"]
        } else {
            vec!["status-pill"]
        };
        self.status_pill.set_css_classes(&classes);
        self.status_pill.set_visible(true);
        if error {
            return; // 错误驻留：下一次 show/切页才收（规范 §3.5）
        }
        let serial = self.pill_serial.get().wrapping_add(1);
        self.pill_serial.set(serial);
        let app = self.self_ref.borrow().clone();
        let Some(app) = app else { return };
        glib::timeout_add_local(Duration::from_millis(3500), move || {
            if app.pill_serial.get() != serial {
                return glib::ControlFlow::Break; // 又有新提示：交给最新一个
            }
            app.status_pill.set_visible(false);
            glib::ControlFlow::Break
        });
    }

    /// 收起药丸（切页/新操作时调用；错误驻留语义的「下一次操作」落点）。
    pub(crate) fn hide_status_pill(&self) {
        let serial = self.pill_serial.get().wrapping_add(1);
        self.pill_serial.set(serial);
        self.status_pill.set_visible(false);
    }
}
