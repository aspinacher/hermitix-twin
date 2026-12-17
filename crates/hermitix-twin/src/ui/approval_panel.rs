//! approval_panel（B1 阶段2b）：主机审批列表卡片 + 配对码卡 PIN 可选化 UI。
//!
//! 数据源 = Runtime 持有的 session 层 ApprovalManager（阶段2a with_approval_hold 注入）：
//! - 审批卡：pending_count>0 整卡可见 + 头部计数角标 + 逐条 [批准/拒绝]——批准 = 先互信
//!   落账再唤醒挂起握手（该设备会话即走信任路径）；拒绝 = 写拒绝记忆（该设备不再弹）。
//!   approve Err（已超时移除等）→ 卡内错误反馈行，条目保留可重试。
//! - 配对码卡两态（PIN 可选化）：空 PIN = 审批列表模式（提示行替代配对码大字，刷新/
//!   复制/轮换提示隐藏）；非空 = PIN 流程原样。「审批模式」复选框 = 模式切换唯一入口
//!   （勾选 = set_host_pin("") 清码；取消 = 复用刷新配对码入口生成新码）。
//!   勾选态持久化（阶段2b 遗留②修复）：config.approval_mode_ui——切换写盘（失败告警
//!   不阻断）；启动构建期在接回调**前**预勾恢复（零副作用），start_host 读勾选态直接
//!   空码 = 启动自动清码。语义：用户显式勾选 = 审批模式意图 = 跨重启保持。
//!
//! 刷新挂钩：app_build 既有 1s tick（与 refresh_pin_lock_banner 同车，不新造定时器）。
//! 控件引用经 thread_local 登记——app_build.rs 行预算满（800/800）不能加 App 槽位，
//! 登记位置与本文件内聚；GTK 主线程单线程访问，RefCell 足够。

use super::*;
use std::time::SystemTime;

/// 审批卡片控件组（克隆登记；整卡随 pending_count 显隐）。
#[derive(Clone)]
struct ApprovalWidgets {
    card: Box,
    /// 头部计数角标（「N 台设备待批准」）。
    badge: Label,
    /// 待批准行容器（签名变更时整组重建）。
    list_box: Box,
    /// 批准/拒绝结果 + approve Err 反馈行（空则隐藏）。
    status: Label,
    /// 行重建签名（语言 + 各条指纹/尝试数/最近时间）：不变不重建（防每秒杀按钮态）。
    sig: String,
}

thread_local! {
    static WIDGETS: RefCell<Option<ApprovalWidgets>> = const { RefCell::new(None) };
    /// 配对码卡「审批模式」复选框（start_host/refresh_host_pin 读取决定空码/随机码）。
    static APPROVAL_MODE_CHK: RefCell<Option<CheckButton>> = const { RefCell::new(None) };
    /// 配对码卡审批模式提示行（PIN 空时显示，替代配对码大字）。
    static APPROVAL_HINT: RefCell<Option<Label>> = const { RefCell::new(None) };
}

/// 「审批模式」当前勾选（配对码卡复选框）：start_host 据此决定空/随机配对码，
/// refresh_host_pin 据此跳过轮换。页面未构建 = 未勾选（主机未启动，与默认 PIN 流程一致）。
pub(crate) fn approval_mode_checked() -> bool {
    APPROVAL_MODE_CHK
        .try_with(|c| c.borrow().as_ref().is_some_and(|chk| chk.is_active()))
        .unwrap_or(false)
}

/// last_seen → 「刚刚 / N 秒前 / N 分钟前」（卡片紧凑展示；时钟回拨兜底「刚刚」）。
fn ago_text(last_seen: SystemTime) -> String {
    match SystemTime::now().duration_since(last_seen) {
        Err(_) => tr!("approval.ago.now"),
        Ok(d) if d.as_secs() < 5 => tr!("approval.ago.now"),
        Ok(d) if d.as_secs() < 60 => {
            trf!("approval.ago.secs", &[("n", &d.as_secs().to_string())])
        }
        Ok(d) => trf!(
            "approval.ago.mins",
            &[("n", &(d.as_secs() / 60).to_string())]
        ),
    }
}

/// 审批列表卡（分享本机页）：头部计数角标 + 说明行 + 待批准行容器 + 反馈行。
/// 整卡默认隐藏；既有 1s tick 的 refresh_approvals 按 pending_count>0 显示。
pub(crate) fn build_approval_card(app: &AppRef) -> Box {
    let (card, head, content) = section_card(app, "approval.title");
    card.set_widget_name("approval_card");
    let badge = Label::new(None);
    badge.set_css_classes(&["muted"]);
    head.append(&badge);
    let hint = Label::new(None);
    app.tr_text({
        let h = hint.clone();
        move || h.set_text(&tr!("approval.hint"))
    });
    hint.set_css_classes(&["steps-hint"]);
    hint.set_wrap(true);
    hint.set_xalign(0.0);
    content.append(&hint);
    let list_box = Box::new(Orientation::Vertical, 6);
    content.append(&list_box);
    let status = Label::new(None);
    status.set_wrap(true);
    status.set_xalign(0.0);
    status.set_visible(false);
    content.append(&status);
    card.set_visible(false);
    WIDGETS.with(|w| {
        *w.borrow_mut() = Some(ApprovalWidgets {
            card: card.clone(),
            badge: badge.clone(),
            list_box: list_box.clone(),
            status: status.clone(),
            sig: String::new(),
        });
    });
    card
}

/// 配对码卡「审批模式」复选框 + 空码提示行（host_panel 在配对码卡内调用）：
/// 复选框登记供 approval_mode_checked 读取；提示行 PIN 空时显示（sync_pin_card_mode）。
pub(crate) fn build_approval_mode_row(app: &AppRef) -> (CheckButton, Label) {
    let chk = CheckButton::new();
    app.tr_text({
        let c = chk.clone();
        move || c.set_label(Some(&tr!("host.approval_mode_chk")))
    });
    chk.set_widget_name("approval_mode_chk");
    {
        let c = chk.clone();
        app.tr_text(move || c.set_tooltip_text(Some(&tr!("host.approval_mode_hint"))));
    }
    // 启动恢复（阶段2b 遗留②修复）：用户此前显式勾选过审批模式 → 接回调**前**预勾。
    // set_active 仅在状态变化时发 toggled，预置不触发回调 = 零副作用；start_host
    // 读取勾选态直接空配对码（审批列表模式）= 启动自动清码。
    if app.config.borrow().approval_mode_ui {
        chk.set_active(true);
    }
    chk.connect_toggled({
        let app_c = app.clone();
        move |chk| {
            let on = chk.is_active();
            // 勾选态持久化（审批模式意图单一事实源；启动恢复读 config 本字段）。
            // 置于 runtime 早退之前：共享未开启时切换同样落盘（启动恢复依赖它）。
            // 保存失败只告警不阻断——会话内模式变更已生效，仅丢失重启恢复
            // （与 connect_panel 视图偏好持久化同口径）。
            if let Ok(mut cfg) = app_c.config.try_borrow_mut() {
                cfg.approval_mode_ui = on;
                if cfg.save().is_err() {
                    logsink::push_ui(LogLevel::Warn, &tr!("log.approval_mode_save_failed"));
                }
            }
            // 先绑定 Ref 再取引用：let-else 里直接 borrow() 的临时值会在语句尾释放。
            let rt_guard = app_c.runtime.borrow();
            let Some(rt) = rt_guard.as_ref() else {
                // 主机未启动：只记住勾选态（start_host 读取决定配对码）。
                return;
            };
            if on {
                // 审批模式：清空调对码（在途会话不受影响，下一个客户端握手起生效）。
                if let Err(e) = rt.set_host_pin("") {
                    app_c
                        .ra_host_status
                        .set_text(&trf!("status.pin_refresh_failed", &[("e", &e.to_string())]));
                    chk.set_active(false); // 失败回退：勾选态与实际保持一致。
                    return;
                }
                app_c
                    .ra_host_status
                    .set_text(&tr!("status.approval_mode_on"));
            } else {
                // 恢复 PIN 模式：复用既有「刷新配对码」入口（生成+写入+界面三处同步）。
                app_c.refresh_host_pin();
            }
            sync_pin_card_mode(&app_c);
        }
    });
    let hint = Label::new(None);
    app.tr_text({
        let h = hint.clone();
        move || h.set_text(&tr!("host.approval_mode_hint"))
    });
    hint.set_css_classes(&["steps-hint"]);
    hint.set_wrap(true);
    hint.set_justify(gtk4::Justification::Center);
    hint.set_visible(false);
    APPROVAL_MODE_CHK.with(|c| *c.borrow_mut() = Some(chk.clone()));
    APPROVAL_HINT.with(|h| *h.borrow_mut() = Some(hint.clone()));
    (chk, hint)
}

/// 配对码卡两态同步（PIN 模式 / 审批模式）：空 PIN = 审批列表模式。
/// 调用点：主机启动成功 / 「审批模式」复选框切换 / UiMessage::Pin 到达。
/// Runtime 未启动（主机未开）按复选框态预置（下次启动即生效的展示口径）。
// 参数取 &App（非 &AppRef）：App 方法内 self 即 &App 直传；Rc 侧经 deref 强转。
pub(crate) fn sync_pin_card_mode(app: &App) {
    let approval = match app.runtime.borrow().as_ref() {
        Some(rt) => rt.host_pin().is_empty(),
        None => approval_mode_checked(),
    };
    app.ra_host_pin.set_visible(!approval);
    app.ra_host_refresh_pin.set_visible(!approval);
    app.ra_host_copy_pin.set_visible(!approval);
    app.pin_rotation_hint.set_visible(!approval);
    if let Some(note) = app.host_pair_note.borrow().as_ref() {
        note.set_visible(!approval);
    }
    APPROVAL_HINT.with(|h| {
        if let Some(l) = h.borrow().as_ref() {
            l.set_visible(approval);
        }
    });
}

/// 审批卡刷新（既有 1s tick 同车 + 批准/拒绝动作后）：按 pending_count 显隐、
/// 头部角标计数、行签名变更时重建。Runtime 未启动（主机未开）整卡隐藏。
pub(crate) fn refresh_approvals(app: &AppRef) {
    let Some(widgets) = WIDGETS.try_with(|w| w.borrow().clone()).ok().flatten() else {
        return; // 页面未构建：静默。
    };
    let list: Vec<hermitix_session::PendingApproval> = app
        .runtime
        .borrow()
        .as_ref()
        .map(|rt| rt.approval_pending())
        .unwrap_or_default();
    if list.is_empty() {
        widgets.card.set_visible(false);
        return;
    }
    widgets.card.set_visible(true);
    let badge = trf!("approval.badge", &[("n", &list.len().to_string())]);
    if widgets.badge.text() != badge {
        widgets.badge.set_text(&badge);
    }
    let entries: Vec<String> = list
        .iter()
        .map(|p| format!("{}:{}:{:?}", p.fingerprint, p.attempts, p.last_seen))
        .collect();
    let sig = format!("{}|{}", crate::i18n::lang().code(), entries.join(","));
    if sig != widgets.sig {
        rebuild_rows(app, &widgets, &list);
        WIDGETS.with(|w| {
            if let Some(c) = w.borrow_mut().as_mut() {
                c.sig = sig;
            }
        });
    }
}

/// 重建待批准行（仅签名变更时）：设备名 + 指纹前 8 位 + last_seen 距今 + 尝试次数
/// + [批准（accent 主按钮 §3.4）/ 拒绝（danger 幽灵）]。
fn rebuild_rows(
    app: &AppRef,
    widgets: &ApprovalWidgets,
    list: &[hermitix_session::PendingApproval],
) {
    while let Some(child) = widgets.list_box.first_child() {
        widgets.list_box.remove(&child);
    }
    // 新一轮清单：上一轮结果/错误反馈不驻留。
    widgets.status.set_text("");
    widgets.status.set_visible(false);
    for p in list {
        let row = Box::new(Orientation::Horizontal, 8);
        row.set_widget_name("approval_row");
        let text_col = Box::new(Orientation::Vertical, 2);
        let name = Label::new(Some(&p.name));
        name.set_xalign(0.0);
        let fp8: String = p.fingerprint.chars().take(8).collect();
        let detail = Label::new(Some(&trf!(
            "approval.row_detail",
            &[
                ("fp", &fp8),
                ("seen", &ago_text(p.last_seen)),
                ("n", &p.attempts.to_string()),
            ]
        )));
        detail.set_css_classes(&["muted"]);
        detail.set_wrap(true);
        detail.set_xalign(0.0);
        text_col.append(&name);
        text_col.append(&detail);
        row.append(&text_col);
        let spacer = Box::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        row.append(&spacer);
        let approve = Button::with_label(&tr!("approval.approve"));
        approve.set_css_classes(&["suggested-action"]);
        let reject = Button::with_label(&tr!("approval.reject"));
        reject.set_css_classes(&["flat", "btn-danger-quiet"]);
        let btn_col = Box::new(Orientation::Horizontal, 6);
        btn_col.set_valign(Align::Center);
        btn_col.append(&approve);
        btn_col.append(&reject);
        row.append(&btn_col);
        wire_row_actions(app, widgets, &approve, &reject, p);
        widgets.list_box.append(&row);
    }
}

/// 行内按钮接线：批准/拒绝 → Runtime 门面（进程内直调）→ 反馈行 + 即时刷新。
fn wire_row_actions(
    app: &AppRef,
    widgets: &ApprovalWidgets,
    approve: &Button,
    reject: &Button,
    entry: &hermitix_session::PendingApproval,
) {
    let fp = entry.fingerprint.clone();
    let name = entry.name.clone();
    {
        let app_a = app.clone();
        let status = widgets.status.clone();
        approve.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let res = app_a
                .runtime
                .borrow()
                .as_ref()
                .map(|rt| rt.approval_approve(&fp));
            match res {
                Some(Ok(_)) => {
                    // 批准成功：互信已落账、挂起握手已唤醒——反馈后刷新摘除该行。
                    status.set_css_classes(&["muted"]);
                    status.set_text(&trf!("approval.approved_ok", &[("name", &name)]));
                    status.set_visible(true);
                }
                Some(Err(e)) => {
                    // Err = 无待批准记录（已超时移除等）：如实错误反馈，可重试。
                    status.set_css_classes(&["error-text"]);
                    status.set_text(&e.to_string());
                    status.set_visible(true);
                    btn.set_sensitive(true);
                }
                None => status.set_visible(false),
            }
            refresh_approvals(&app_a);
        });
    }
    {
        let app_r = app.clone();
        let status = widgets.status.clone();
        // 两个闭包各自 move：指纹/名称分别克隆（拒绝闭包不能复用批准闭包已移走的值）。
        let fp = entry.fingerprint.clone();
        let name = entry.name.clone();
        reject.connect_clicked(move |_| {
            let removed = app_r
                .runtime
                .borrow()
                .as_ref()
                .and_then(|rt| rt.approval_reject(&fp));
            if removed.is_some() {
                status.set_css_classes(&["muted"]);
                status.set_text(&trf!("approval.rejected_ok", &[("name", &name)]));
                status.set_visible(true);
            }
            refresh_approvals(&app_r);
        });
    }
}
