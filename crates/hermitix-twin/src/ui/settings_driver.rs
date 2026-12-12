//! 设置页分节：驱动管理（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

/// 两个驱动各自的**展示口径**（用户实测要求：分开显示，不共用位置 ✓）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum DriverPane {
    /// 虚拟显示器驱动 ZakoVDD：锁屏画面 / HDR / 多屏来源。
    Display,
    /// 虚拟鼠标驱动：游戏内 HID raw input，FPS 鼠标不被过滤。
    Mouse,
}

impl DriverPane {
    fn title(self) -> &'static str {
        match self {
            DriverPane::Display => "驱动 1 / 2：虚拟显示器驱动（锁屏捕获）",
            DriverPane::Mouse => "驱动 2 / 2：虚拟鼠标驱动（游戏内 HID 输入）",
        }
    }
    fn scope_note(self) -> &'static str {
        match self {
            DriverPane::Display => "负责采集锁屏/登录界面画面，是“连上了却没画面”与否的前提。",
            DriverPane::Mouse => "负责把键鼠送进游戏（raw input 可见），不影响画面。",
        }
    }
}

/// 一句**状态码化**结论（人给 UI 直接显示；不掺流程细节）。
///
/// 三态来自 `StartupCheck::install_verdict()` ✓：
/// - 成功 = 两个驱动都到位 ✓（只装一个**不算成功** ✓）✓；
/// - 部分完成 = 缺的那个要**点名** ✓（含糊的“已安装”会被误解 ✓）✓；
/// - 失败 = 两个都没到位 ✓。
///
/// 返回（文案 ✓, 样式类 ✓）。`pub(crate)` 是为了让**两处 UI 入口共用** ✓
///（设置页分栏 ✓ 与远程协助页横幅 ✓）—— 不共用就会漂移 ✓
///（一处说“安装成功”另一处说“未完成”✗）。
pub(crate) fn verdict_line(v: crate::vdd_control::InstallVerdict) -> (String, &'static str) {
    match v {
        crate::vdd_control::InstallVerdict::Succeeded => (
            "安装成功：两个驱动均已就绪（虚拟显示器已建屏、虚拟鼠标已可用）".into(),
            "ok",
        ),
        crate::vdd_control::InstallVerdict::PartlyDone(missing) => (
            trf!("driver.partial", &[("missing", &missing.to_string())]),
            "warn",
        ),
        crate::vdd_control::InstallVerdict::Failed => (
            "安装未完成：两个驱动都还没到位（可先看各自的权限与包状态）".into(),
            "bad",
        ),
    }
}
/// 单个驱动面板（状态 + 按钮 + 结果）都放进**独立可命名容器**，
/// 两个驱动各一个 → 不共用同一行/同一位置（用户实测要求）。
/// 驱动操作结果的**三态判定** ✓（2026-12-12 增设 ✓ 纯函数 ✓ 便于单测 ✓）✓。
///
/// 口径 ✓：detail 以「部分完成」开头 ⇒ 中间态 ✓（不等同 ok ✓ —— 部分完成时 ok=false ✓）；
/// 否则二值 ✓（完成 / 失败 ✓）✓。
pub(crate) fn result_mark(text: &str, ok: bool) -> &'static str {
    if text.starts_with("部分完成") {
        "部分完成"
    } else if ok {
        "完成"
    } else {
        "失败"
    }
}

fn driver_pane(
    pane: DriverPane,
    ops: Vec<(&'static str, &'static str)>,
    // 本分栏的状态探针 ✓（2026-12-12 补：旧实现**点完从不刷新分栏状态行** ✗
    // → 结果行说「完成」✓ 状态行还写着装之前的「未安装」✗ 自相矛盾 ✓）。
    probe: fn() -> String,
    // 顶部总状态标签 ✓（分栏操作完成后**真复检一次** ✓ 并刷新它 ✓）。
    verdict_for_panes: Label,
) -> (gtk4::Box, Label, Label) {
    let box_ = Box::new(Orientation::Vertical, 6);
    box_.set_margin_top(8);
    box_.set_margin_bottom(12);
    let title = Label::new(Some(pane.title()));
    title.set_xalign(0.0);
    title.set_css_classes(&["heading"]);
    box_.append(&title);
    let note = Label::new(Some(pane.scope_note()));
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.set_css_classes(&["muted"]);
    box_.append(&note);
    let status = Label::new(None);
    status.set_xalign(0.0);
    status.set_wrap(true);
    status.set_css_classes(&["muted"]);
    box_.append(&status);
    let row = Box::new(Orientation::Horizontal, 8);
    for (label, op) in ops {
        let btn = Button::with_label(label);
        row.append(&btn);
        let result_ref = Label::new(None);
        let status_ref = status.clone();
        // 顶部总状态标签：每次点击 clone 一份（GTK4 引用计数，clone 便宜 ✓）
        let verdict_ref = verdict_for_panes.clone();
        let kind: &str = op;
        btn.connect_clicked(move |btn| {
            if !btn.is_sensitive() {
                return;
            }
            btn.set_sensitive(false);
            result_ref.set_text(&trf!("driver.running", &[("label", label)]));
            // **探针一律在子线程算** ✓（2026-12-13 修 ✓）：旧实现在 GTK 主线程的
            // `glib::spawn_future_local` 里调 probe()/StartupCheck::probe() ✓ →
            // 一旦探针慢 ✓ **界面直接卡住** ✗（用户看到「点了没反应」✓ 比不刷新更糟 ✗ ✓）✓
            // → 载荷从 `(String, bool)` 扩为「操作结果 + 两个探针文本」✓ 一次回传 ✓
            //（线程内顺序算 ✓ 不并行 ✓ —— 探针很轻 ✓ 起多线程反而更慢 ✓ ✓）✓。
            let (tx, rx) = async_channel::unbounded::<(String, bool, String, String)>();
            std::thread::spawn(move || {
                let outcome = if let Some(sub) = kind.strip_prefix("vmouse:") {
                    crate::vmouse_bridge::run_elevated_op(sub)
                } else {
                    crate::vdd_control::run_driver_op_elevated(kind)
                };
                // 同一线程内算完两个探针 ✓（不占主线程 ✓ ✓）✓。
                let pane_status = if cfg!(windows) {
                    probe()
                } else {
                    String::new()
                };
                let verdict_text = if cfg!(windows) {
                    verdict_line(crate::vdd_control::StartupCheck::probe().install_verdict()).0
                } else {
                    String::new()
                };
                let _ = tx.send_blocking((outcome.0, outcome.1, pane_status, verdict_text));
            });
            let result_in = result_ref.clone();
            let btn_ref = btn.clone();
            let verdict_in = verdict_ref.clone();
            // 分栏自己的状态行：**点完必须真复检** ✓（2026-12-12 修 ✓）。
            // 旧实现把它 clone 出来就 `_` 掉 ✗ 注释还写着「由真复检统一刷新」✓ 是骗人的 ✗
            // → 用户看到：结果行「完成」✓ 状态行还是装前的「未安装」✗ → 完全没法判断 ✗。
            let status_in = status_ref.clone();
            glib::spawn_future_local(async move {
                if let Ok((text, ok, pane_status, verdict_text)) = rx.recv().await {
                    // **三态** ✓（2026-12-13 修 ✓）：部分完成不得压成「完成」✗。
                    // 口径：detail 以「部分完成」开头 ⇒ 中间态 ✓（run_driver_op 已按此前缀写 ✓）✓；
                    // 否则二值 ✓（完成 / 失败 ✓ —— 失败时 detail 里带「到哪一步成的」✓ ✓）。
                    let mark = result_mark(&text, ok);
                    result_in.set_text(&trf!(
                        "driver.result",
                        &[
                            ("label", label),
                            ("mark", mark),
                            ("text", &text.to_string())
                        ]
                    ));
                    // 探针文本来自**子线程** ✓（2026-12-13 修 ✓）→ 主线程只做 set_text ✓
                    // 不再现场算 ✓ → 探针再慢也不卡界面 ✓ ✓。
                    if cfg!(windows) && !pane_status.is_empty() {
                        status_in.set_text(&pane_status);
                    }
                    if cfg!(windows) && !verdict_text.is_empty() {
                        verdict_in.set_text(&verdict_text);
                    }
                }
                // **无论成功失败都要恢复按钮** ✓（2026-12-13 修 ✗）：旧写法把恢复点
                // 写在 if-let-Ok 块**里面** ✗ → channel 一断（提权子进程被 kill ✓）
                // → if 不进 ✓ → 按钮**永久灰掉** ✗ → 用户「点了没反应 ✓ 按钮还灰着」✓
                // → 只能重开页 ✗（R-133 同族 ✗ 异常路径不许静默卡死 ✓）✓。
                btn_ref.set_sensitive(true);
            });
        });
        row.append(&btn);
    }
    box_.append(&row);
    let result = Label::new(None);
    result.set_xalign(0.0);
    result.set_wrap(true);
    result.set_css_classes(&["muted"]);
    box_.append(&result);
    (box_, status, result)
}

pub(crate) fn sec_driver(_form: gtk4::Box, dual_card: gtk4::Box, dual_box: gtk4::Box) {
    // 用户实测两条要求（2026-12-10）：
    //   ① 装完要有**成功提示**（原来只按"包注册成功"报"完成"，用户以为装好了）
    //   ② **两个驱动分开显示**，不共用同一行/同一位置（一个是显示器驱动、一个是鼠标驱动，
    //      管理入口、依赖前提、失败原因都不同，混在一起只能互相误导）
    // 总状态行（三态结论；两驱动各自状态仍看下面两个分栏）。
    let verdict = Label::new(None);
    verdict.set_xalign(0.0);
    verdict.set_wrap(true);

    let refresh_verdict = {
        let verdict = verdict.clone();
        #[cfg(windows)]
        move || {
            if cfg!(windows) {
                let (text, cls) =
                    verdict_line(crate::vdd_control::StartupCheck::probe().install_verdict());
                verdict.set_text(&text);
                verdict.set_css_classes(&[cls]);
            } else {
                verdict.set_text(&tr!("driver.windows_only"));
                verdict.set_css_classes(&["muted"]);
            }
        }
    };

    // ---- 驱动 1 / 2：虚拟显示器驱动（ZakoVDD）----
    // 按钮在子线程跑（装驱动数秒、含等拓扑切换），结果经 async_channel 回主线程；
    // 提权包装由 run_driver_op_elevated 负责（未提权自动弹 UAC 并等待结果）。
    // ---- 驱动 1 / 2：虚拟显示器驱动（ZakoVDD）----
    // 按钮在子线程跑（装驱动数秒、含等拓扑切换），结果经 async_channel 回主线程；
    // 提权包装由 run_driver_op_elevated 负责（未提权自动弹 UAC 并等待结果）。
    //
    // **两个驱动彻底分开** ✓（2026-12-12 按用户要求修 ✓）：显示器栏只放**显示器**操作 ✓
    // 鼠标栏只放**鼠标**操作 ✓ —— 旧实现把「一键安装并配置（显示器+鼠标）」当显示器栏
    // 的**主按钮** ✗ → 点一次装两个 ✓ 结果混成一句 ✓ 分不清是谁成的 ✗（用户原话：
    // 「我要求的两个驱动分开为什么不分开」✓）✓。混装改为**底部独立一行** ✓ 并明标 ✓。
    let (pane_display, status_display, result_display) = driver_pane(
        DriverPane::Display,
        vec![
            ("安装显示器驱动", "install"),
            ("仅重装显示器驱动", "reinstall"),
            ("仅重建虚拟屏", "config"),
        ],
        crate::vdd_control::probe_driver_summary,
        verdict.clone(),
    );
    let (pane_mouse, status_mouse, result_mouse) = driver_pane(
        DriverPane::Mouse,
        vec![
            ("安装虚拟鼠标驱动", "vmouse:install"),
            ("卸载", "vmouse:uninstall"),
        ],
        crate::vmouse_bridge::probe_summary,
        verdict.clone(),
    );

    // ---- 混装（方便向）✓：独立一行 + 明确标注「一次动两个驱动」✓ ----
    // 保留它是为了「全新机器一把装完」的场景 ✓；但它**不再是任何一栏的主按钮** ✓，
    // 也不再与显示器/鼠标的结果混述 ✓（自己的 result 行 ✓）✓。
    let (pane_all, _status_all, result_all) = driver_pane(
        DriverPane::Display,
        vec![("一次装两个（显示器 + 鼠标）", "install_all")],
        crate::vdd_control::probe_driver_summary,
        verdict.clone(),
    );

    // 运行中状态：两个分栏各自刷新自己的状态行（互不覆盖）。
    {
        let refresh = {
            move || {
                if cfg!(windows) {
                    status_display.set_text(&crate::vdd_control::probe_driver().summary());
                } else {
                    status_display.set_text(&tr!("driver.windows_only"));
                }
            }
        };
        // 初次状态（Auto-configure 由按钮触发；这里只做一次静态探测）。
        refresh();
    }
    {
        if cfg!(windows) {
            // 用**带原因**的探测 ✓（2026-12-11 独立复核项 E ✓）：旧实现只拿
            // 裸 bool ✓ → 失败时用户看到「未安装」✓ 但说不出为什么 ✓（设备节点
            // 不在 / 打开被拒 / 驱动没装 ✓ 一律同一句 ✗）→ 无从排障 ✗。
            // vdd 侧对称位置已用 `probe_driver().summary()` 带原因 ✓ → 对齐 ✓。
            let (online, why) = crate::vmouse_bridge::VmouseBridge::probe_reason();
            status_mouse.set_text(&if online {
                "虚拟鼠标驱动：已就绪（游戏内 HID raw input 可见）".to_string()
            } else {
                trf!("driver.mouse_note", &[("why", &why.to_string())])
            });
        } else {
            status_mouse.set_text(&tr!("driver.mouse_windows_only"));
        }
    }

    refresh_verdict();
    dual_box.append(&verdict);
    // 分界线：两个驱动各自一个**独立容器**，视觉上彻底分开（不共用同一行）。
    dual_box.append(&gtk4::Separator::new(Orientation::Horizontal));
    dual_box.append(&pane_display);
    dual_box.append(&gtk4::Separator::new(Orientation::Horizontal));
    dual_box.append(&pane_mouse);
    dual_box.append(&gtk4::Separator::new(Orientation::Horizontal));
    // 混装（方便向）✓ 独立一栏 ✓ 明标「一次动两个」✓
    // 只 append **一次** ✓（2026-12-13 修 ✗ 曾重复 append 过 ✗ UI 上出现两个混装栏 ✗）✓。
    dual_box.append(&pane_all);

    // 总状态随任一操作完成而刷新（成功/部分完成/失败三态提示）。
    {
        // **轮询的探针也挪子线程** ✓（2026-12-13 修 ✓）：`StartupCheck::probe()`
        // 比 `probe_driver()` 更重（多两个探测 ✓）→ 在主线程每 5 秒跑一次 ✓ 卡得更频繁 ✗
        // → 用 channel 回传 ✓ 主线程只 set_text ✓ ✓。
        // 回传**枚举**（可跨线程 ✓）不是 `&str` ✓ —— 样式类在主线程照旧判 ✓ 不丢红黄绿 ✓
        // **可停止** ✓（2026-12-13 修 ✗）：旧实现用 `glib::timeout_add_seconds_local` ✓
        // GTK 会在控件销毁时**自动取消** ✓ → 我第一版改成裸线程后**丢了这个保证** ✗
        // → 设置页关掉后线程还在每 5 秒探驱动 ✗ **泄漏到进程结束** ✓（不致命 ✓ 但是漏 ✗ ✓）✓。
        // 修法：AtomicBool 停止位 ✓ 分栏销毁时置位 ✓ 线程下一轮循环退出 ✓
        //（用 `while` + 检查位 ✓ 不用 channel 传停止信号 ✓ —— 少一条通道少一处腐 ✓ ✓）✓。
        let (ptx, prx) = async_channel::unbounded::<crate::vdd_control::InstallVerdict>();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_for_thread = stop.clone();
        std::thread::spawn(move || {
            use std::sync::atomic::Ordering;
            while !stop_for_thread.load(Ordering::Relaxed) {
                let v = if cfg!(windows) {
                    crate::vdd_control::StartupCheck::probe().install_verdict()
                } else {
                    crate::vdd_control::InstallVerdict::Failed
                };
                if ptx.send_blocking(v).is_err() {
                    break;
                }
                // 分段睡 ✓（每 500ms 醒一次看停止位 ✓ —— 停止响应从 5s 降到 0.5s ✓）✓。
                for _ in 0..10 {
                    if stop_for_thread.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            }
        });
        // 分栏销毁时置停止位 ✓（GTK4 的 connect_destroy ✓）✓。
        // 为什么不靠 channel 断 ✓：channel 只在**接收端** Drop 时断 ✓
        // 而接收端是 glib future ✓ 它和线程的生命周期不一定一致 ✗ → 显式停止位最可靠 ✓ ✓。
        let stop_for_destroy = stop.clone();
        dual_box.connect_destroy(move |_| {
            stop_for_destroy.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let verdict_for_poll = verdict.clone();
        glib::spawn_future_local(async move {
            while let Ok(v) = prx.recv().await {
                let (vtext, cls) = verdict_line(v);
                verdict_for_poll.set_text(&vtext);
                verdict_for_poll.set_css_classes(&[cls]);
            }
        });
    }
    let _ = (result_display, result_mouse, result_all);
    let _ = dual_card;
}
