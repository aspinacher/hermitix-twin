//! 设备页与设备列表层（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 界面重构 R203：设备页收敛为**互信设备管理**（授权位调整/撤销/恢复）——
//! 在线主机列表与第二套连接表单已移除（连接入口全应用唯一，在连接页）。
//! 本文件还承载：发现列表与下拉候选重建、发现状态文案（连接页共用）。
//! 公开路径经母文件 `pub(crate) use` re-export 不变（调用方无需改路径）。

use super::*;

/// 设备页：互信设备管理（TOFU 信任库 + 凭证授权记录；行内授权位与撤销按钮
/// 由 rebuild_trusted_list 构建）。矮窗口时整页可滚动，列表区各自有界。
pub(crate) fn build_devices_page(app: &AppRef) -> gtk4::Widget {
    let page = Box::new(Orientation::Vertical, 16);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(20);

    let head = Box::new(Orientation::Horizontal, 10);
    head.append(&page_header(app, "dev.title", "dev.subtitle"));
    let spacer = Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    head.append(&spacer);
    let refresh_btn = Button::new();
    app.tr_text({
        let b = refresh_btn.clone();
        move || b.set_label(&tr!("btn.refresh"))
    });
    refresh_btn.set_css_classes(&["flat"]);
    refresh_btn.set_valign(Align::Center);
    head.append(&refresh_btn);
    page.append(&head);
    {
        let app = app.clone();
        refresh_btn.connect_clicked(move |_| refresh_devices(&app));
    }

    let (card, _head, content) = section_card(app, "sec.trusted");
    let trusted_scroll = ScrolledWindow::new();
    trusted_scroll.set_child(Some(&app.trusted_list));
    trusted_scroll.set_min_content_height(200);
    trusted_scroll.set_vexpand(true);
    content.append(&trusted_scroll);
    page.append(&card);
    card.set_vexpand(true);

    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.into()
}

/// 在线主机（addr 键）+ 互信未在线设备（trusted:name 键）+ 静态主机
/// （static:addr:port 键，F-DIS-003）的有序拼接。
/// 刷新（每 3s）只在签名变化时重建下拉内容——避免弹窗开展中被抽换。
pub(crate) fn device_combo_signature(
    devices: &[DeviceInfo],
    trusted: &[TrustedEntry],
    statics: &[hermitix_core::config::StaticHost],
) -> String {
    let mut online: Vec<String> = devices.iter().map(|d| d.addr.clone()).collect();
    online.sort();
    online.dedup();
    let names: std::collections::BTreeSet<String> =
        trusted.iter().map(|t| t.name.clone()).collect();
    let offline: Vec<String> = names
        .into_iter()
        .filter(|n| !devices.iter().any(|d| &d.name == n))
        .collect();
    let statics: Vec<String> = statics
        .iter()
        .map(|h| static_combo_id(&h.addr, h.port))
        .collect();
    format!(
        "{}|{}|{}",
        online.join(","),
        offline.join(","),
        statics.join(","),
    )
}

/// 发现失败 > 发现中（前两轮轮询内仍空，mDNS browse 需要时间）>
/// 无可用主机 > 已发现 N 台（1 台单数文案）。failed 携带失败原因。
pub(crate) fn ra_discovery_status(polls: u32, count: usize, failed: Option<&str>) -> String {
    if let Some(e) = failed {
        return trf!("discovery.failed", &[("e", e)]);
    }
    if polls < 2 {
        return tr!("discovery.searching");
    }
    match count {
        0 => tr!("discovery.none"),
        1 => tr!("discovery.one"),
        n => trf!("discovery.many", &[("n", &n.to_string())]),
    }
}

/// 重建连接页下拉：在线主机（id=地址，🖥 名称 + 地址），
/// 最后互信未在线设备（id=trusted:name，🔒 名称标注未在线）、
/// 静态主机（id=static:addr:port，📌 名称 + addr:port，F-DIS-003）。
/// dev_syncing 守卫屏蔽重建过程中的 changed 副作用；用户原选中按 id 恢复。
pub(crate) fn rebuild_ra_device_combo(
    app: &App,
    devices: &[DeviceInfo],
    trusted: &[TrustedEntry],
    statics: &[hermitix_core::config::StaticHost],
) {
    // 签名防抖：候选集未变则整个跳过（含 set_active_id 的 changed 副作用）。
    let signature = device_combo_signature(devices, trusted, statics);
    if *app.ra_combo_sig.borrow() == signature {
        return;
    }
    *app.ra_combo_sig.borrow_mut() = signature;
    let prev_selected = app.ra_device_combo.active_id().map(|s| s.to_string());
    let had_prev = prev_selected.is_some();
    app.dev_syncing.set(true);
    app.ra_device_combo.remove_all();
    let mut rows = 0usize;
    for d in devices {
        app.ra_device_combo
            .append(Some(&d.addr), &format!("🖥 {}（{}）", d.name, d.addr));
        rows += 1;
    }
    for t in trusted {
        if !devices.iter().any(|d| d.name == t.name) {
            app.ra_device_combo.append(
                Some(&format!("{COMBO_TRUSTED_PREFIX}{}", t.name)),
                &trf!("combo.trusted_offline", &[("name", &t.name.to_string())]),
            );
            rows += 1;
        }
    }
    for h in statics {
        // 与在线发现条目重合（同地址）时跳过：发现路径优先，避免同机双行。
        if devices.iter().any(|d| d.addr == h.addr) {
            continue;
        }
        app.ra_device_combo.append(
            Some(&static_combo_id(&h.addr, h.port)),
            &format!("📌 {}（{}:{}）", h.name, h.addr, h.port),
        );
        rows += 1;
    }
    // 空候选提示：一台都没有时显示（引导等对方开共享/去设置加静态主机）。
    app.conn_empty_hint.set_visible(rows == 0);
    // 恢复原选中（还在候选里）；无有效原选中时置空（连接按钮保持不可点，
    // 用户需要显式从发现列表选一台——流程零配置但不隐式自动连接）。
    // 存在性复查（R203 中-2）：以前只查 trusted:/static: 前缀不查存在——
    // 互信记录被撤销/设置页删除静态主机后，旧 id 已无对应行但前缀仍匹配，
    // 会把不存在的 id 交给 set_active_id，selected_host 却仍指向已删地址。
    let keep = prev_selected.filter(|id| {
        if let Some(name) = id.strip_prefix(COMBO_TRUSTED_PREFIX) {
            trusted.iter().any(|t| t.name == name)
        } else if id.starts_with(COMBO_STATIC_PREFIX) {
            statics
                .iter()
                .any(|h| static_combo_id(&h.addr, h.port) == *id)
        } else {
            devices.iter().any(|d| &d.addr == id)
        }
    });
    if keep.is_none() && had_prev {
        // 原选中的主机已消失（下线/被删）：清陈旧选中并禁连接按钮
        // （避免连到已下线地址）。
        *app.selected_host.borrow_mut() = None;
        app.set_connect_form_enabled(false);
        app.set_connect_notice(&tr!("notice.host_offline"));
    }
    app.ra_device_combo.set_active_id(keep.as_deref());
    // 回读校验（R203 中-2）：set_active_id 对不在候选里的 id 行为随版本而异
    // （忽略/置空），不能当「选中已生效」的依据；曾有选中而回读为空 =
    // 原选中确实消失——按「原选中已消失」处理，绝不留 selected_host
    // 指向已删地址（点连接必超时）。
    if had_prev && app.ra_device_combo.active_id().is_none() {
        *app.selected_host.borrow_mut() = None;
        app.set_connect_form_enabled(false);
        app.set_connect_notice(&tr!("notice.host_offline"));
    }
    app.dev_syncing.set(false);
}

/// 刷新设备发现（进程内 mdns-sd 轮询；3s 定时 + 页面进入/手动刷新触发）。
/// 结果喂三处：互信列表在线标注、连接页下拉候选、发现状态行。
pub(crate) fn refresh_devices(app: &App) {
    let polls = app.ra_polls.get().saturating_add(1);
    app.ra_polls.set(polls);
    if app.discoverer.borrow().is_none() {
        match Discoverer::start() {
            Ok(d) => *app.discoverer.borrow_mut() = Some(d),
            Err(e) => {
                // 发现失败态：状态行给出原因，3s 轮询自动重试（无需用户操作）。
                let fail_text = ra_discovery_status(polls, 0, Some(&e.to_string()));
                if app.ra_disc_status.text().as_str() != fail_text.as_str() {
                    app.ra_disc_status.set_text(&fail_text);
                }
                return;
            }
        }
    }
    // 主机记录恒定不变（A 记录缓存刷新不通知监听器），活主机 30s 即被
    // 重新连接）。每 REQUERY_EVERY_POLLS 个轮询周期重发浏览查询
    // （stop_browse 连带清缓存 + browse = 全新网络查询，见
    // Discoverer::requery docstring）。
    if polls.is_multiple_of(REQUERY_EVERY_POLLS) {
        app.discoverer
            .borrow_mut()
            .as_mut()
            .map(Discoverer::requery);
    }
    let mut devices = app
        .discoverer
        .borrow_mut()
        .as_mut()
        .and_then(|d| d.poll().ok())
        .unwrap_or_default();
    // 本机自发现过滤：Host 开启共享后本机的 mDNS 广播会被自己解析出来
    //（id 匹配不到，地址判据恒定成立）；对端主机/同机双实例不受影响。
    let self_id = app
        .advertiser
        .borrow()
        .as_ref()
        .map(|a| a.device().id.clone());
    let mut self_addrs = vec![std::net::Ipv4Addr::LOCALHOST];
    if let Some(ip) = local_ip() {
        self_addrs.push(ip);
    }
    let before = devices.len();
    devices = hermitix_discovery::filter_self(devices, self_id.as_deref(), &self_addrs);
    if devices.len() != before {
        logsink::push_ui(
            LogLevel::Debug,
            "发现列表已过滤本机自发现条目（mDNS 自解析 / 历史残留）",
        );
    }
    // 首行本机回环：仅测试开关可见（同机双实例测试主路径，不依赖 mDNS/防火墙）。
    if loopback_entry_visible() {
        devices.insert(
            0,
            DeviceInfo {
                id: "loopback-local".into(),
                name: "本机回环（同机测试）".into(),
                addr: "127.0.0.1".into(),
                port: consts::DEFAULT_PORT,
                caps: "role=host".into(),
                last_seen: 0,
            },
        );
    }
    *app.devices.borrow_mut() = devices.clone();
    // R-8：把最新发现结果发布给运行时——客户端重连据此解析目标地址，
    // 主机换 IP/端口后能自动找回（设计 `方案文档-互信配对与端口加密变化兼容` 场景 1/2/7）。
    // 整表替换：主机下线时其条目自然消失，重连回落到旧地址继续退避重试。
    if let Some(rt) = app.runtime.borrow().as_ref() {
        rt.publish_discovered_hosts(&devices);
    }
    // 发现状态行（发现中/无可用主机/已发现 N 台）——连接页页头右侧常驻。
    // 变更守卫：3s 轮询恒走本函数，文本未变时不 set_text——避免每轮无意义
    // 重新排队重量排（GtkBox 0×0 预测量告警的来源之一）。
    let disc_text = ra_discovery_status(polls, devices.len(), None);
    if app.ra_disc_status.text().as_str() != disc_text.as_str() {
        app.ra_disc_status.set_text(&disc_text);
    }
    rebuild_trusted_list(app, &devices);
    rebuild_ra_device_combo(
        app,
        &devices,
        &app.trusted_snapshots.borrow(),
        &app.config.borrow().static_hosts,
    );
}
