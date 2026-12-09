//! 设置页分节：驱动管理（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_driver(form: gtk4::Box, dual_card: gtk4::Box, dual_box: gtk4::Box) {
    // ---- v0.39.0 驱动管理（自动识别 / 一键安装重装 / 自动配置）----
    // 与 CLI `hermitix-twin vdd driver|install|reinstall|config` 同一实现
    // （vdd_control::run_driver_op），搬来设置页只是省得用户开命令行。
    // 纯 Win32（SetupAPI / DriverStore / IOCTL），不启动任何外部进程。
    let driver_status = Label::new(None);
    driver_status.set_xalign(0.0);
    driver_status.set_wrap(true);
    driver_status.set_css_classes(&["muted"]);
    let driver_ops = Box::new(Orientation::Horizontal, 8);
    let driver_result = Label::new(None);
    driver_result.set_xalign(0.0);
    driver_result.set_wrap(true);
    driver_result.set_css_classes(&["muted"]);

    #[cfg(windows)]
    {
        driver_status.set_text(&crate::vdd_control::probe_driver().summary());
    }
    #[cfg(not(windows))]
    {
        driver_status.set_text("驱动管理仅 Windows 可用");
    }
    // 三个操作共用一个执行体：干活在子线程（装驱动要数秒，含等拓扑切换），
    // 结果回主线程刷新——主线程若同步做，设置页会卡住数秒。
    {
        let ops: [(&str, &str); 3] = [
            ("一键安装", "install"),
            ("一键重装", "reinstall"),
            ("自动配置", "config"),
        ];
        for (label, op) in ops {
            let btn = Button::with_label(label);
            let result_ref = driver_result.clone();
            let status_ref = driver_status.clone();
            btn.connect_clicked(move |btn| {
                // 防重复点击：装驱动期间再点会并发改同一个驱动包。
                if !btn.is_sensitive() {
                    return;
                }
                btn.set_sensitive(false);
                result_ref.set_text(&format!("{label}：执行中…"));
                // 子线程干活（装驱动要数秒，含等拓扑切换），结果经
                // async_channel 送回主线程——项目统一模式
                // （glib 0.22 无 MainContext::channel；GTK 对象本身
                // 不是 Send，不能直接移进 std::thread）。
                // 回调拿到的 gtk4::Button 不能移进 future，先 clone 一份（GTK4 引用计数）。
                let btn_ref = btn.clone();
                let (tx, rx) = async_channel::unbounded::<(String, bool)>();
                std::thread::spawn(move || {
                    // v0.43.7：提权包装（未提权自动弹 UAC 并等结果），
                    // 设置页不再只说一句「需要管理员权限」。
                    let outcome = crate::vdd_control::run_driver_op_elevated(op);
                    let _ = tx.send_blocking(outcome);
                });
                // connect_clicked 的闭包是 Fn（可反复点击），不能把捕获的
                // GTK 对象直接 move 进 future——第二次点击时它们已经没了。
                // 先各 clone 一份再移入（GTK4 对象是引用计数，clone 很便宜）。
                let result_in = result_ref.clone();
                let status_in = status_ref.clone();
                glib::spawn_future_local(async move {
                    if let Ok((text, ok)) = rx.recv().await {
                        let mark = if ok { "完成" } else { "失败" };
                        result_in.set_text(&format!("{label}：{mark}——{text}"));
                        #[cfg(windows)]
                        {
                            status_in.set_text(&crate::vdd_control::probe_driver().summary());
                        }
                        btn_ref.set_sensitive(true);
                    }
                });
            });
            driver_ops.append(&btn);
        }
    }
    dual_box.append(&driver_status);
    dual_box.append(&driver_ops);
    dual_box.append(&driver_result);
    // 鼠标注入后端（v0.40.0）：虚拟鼠标 HID 在则显示「游戏兼容」，
    // 不在则明说走 SendInput 及后果——不让用户以为 FPS 鼠标正常。
    let mouse_hint = Label::new(None);
    mouse_hint.set_xalign(0.0);
    mouse_hint.set_wrap(true);
    mouse_hint.set_css_classes(&["muted"]);
    #[cfg(windows)]
    {
        let (text, cls) = if crate::vmouse_bridge::VmouseBridge::probe() {
            (
                format!(
                    "鼠标注入：{}",
                    crate::vmouse_bridge::MouseBackend::VirtualHid.label()
                ),
                "ok",
            )
        } else {
            (
                format!(
                    "鼠标注入：{}——可在上方「驱动管理」装虚拟鼠标驱动后获得游戏兼容",
                    crate::vmouse_bridge::MouseBackend::SendInput.label()
                ),
                "muted",
            )
        };
        mouse_hint.set_text(&text);
        mouse_hint.set_css_classes(&[cls]);
    }
    #[cfg(not(windows))]
    mouse_hint.set_text("鼠标注入后端仅 Windows 可用");
    dual_box.append(&mouse_hint);
    // 虚拟鼠标驱动管理（v0.41.0）：与 CLI `vmouse install` 同一实现，
    // 全部 Rust + Win32 SetupAPI，不启任何外部脚本/安装器。
    let vm_ops = Box::new(Orientation::Horizontal, 8);
    let vm_result = Label::new(None);
    vm_result.set_xalign(0.0);
    vm_result.set_wrap(true);
    vm_result.set_css_classes(&["muted"]);
    {
        let ops: [(&str, &str); 2] = [("装虚拟鼠标驱动", "install"), ("卸载", "uninstall")];
        for (label, op) in ops {
            let btn = Button::with_label(label);
            let result_ref = vm_result.clone();
            let status_ref = mouse_hint.clone();
            btn.connect_clicked(move |btn| {
                if !btn.is_sensitive() {
                    return;
                }
                btn.set_sensitive(false);
                result_ref.set_text(&format!("{label}：执行中…"));
                // 装驱动要数秒（含等设备枚举），放子线程避免卡住设置页。
                let (tx, rx) = async_channel::unbounded::<(String, bool)>();
                std::thread::spawn(move || {
                    // run_elevated_op：未提权时自己弹 UAC 拉起提权子进程并等结果，
                    // 用户全程只面对界面 + 一次 UAC 确认。
                    let outcome = crate::vmouse_bridge::run_elevated_op(op);
                    let _ = tx.send_blocking(outcome);
                });
                let btn_ref = btn.clone();
                let result_in = result_ref.clone();
                let status_in = status_ref.clone();
                glib::spawn_future_local(async move {
                    if let Ok((text, ok)) = rx.recv().await {
                        let mark = if ok { "完成" } else { "失败" };
                        result_in.set_text(&format!("{label}：{mark}——{text}"));
                        // 装/卸完刷新状态行（设备在不在变了）。
                        #[cfg(windows)]
                        {
                            let (t, cls) = if crate::vmouse_bridge::VmouseBridge::probe() {
                                (
                                    format!(
                                        "鼠标注入：{}",
                                        crate::vmouse_bridge::MouseBackend::VirtualHid.label()
                                    ),
                                    "ok",
                                )
                            } else {
                                (
                                    "鼠标注入：SendInput（常规应用可用，raw input 游戏可能不收）"
                                        .to_string(),
                                    "muted",
                                )
                            };
                            status_in.set_text(&t);
                            status_in.set_css_classes(&[cls]);
                        }
                        btn_ref.set_sensitive(true);
                    }
                });
            });
            vm_ops.append(&btn);
        }
    }
    dual_box.append(&vm_ops);
    dual_box.append(&vm_result);
    form.append(&dual_card);
}
