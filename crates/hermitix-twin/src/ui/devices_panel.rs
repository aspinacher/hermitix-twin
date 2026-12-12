//! 设备页与设备列表层（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 包含：设备页构建、设备/互信列表重建、发现列表与下拉候选签名、发现状态文案。
//! 公开路径经母文件 `pub(crate) use` re-export 不变（调用方无需改路径）。

use super::*;
/// 设备页（v0.4.0 重构）：主区 = 已完成认证互信的设备列表
/// （TOFU 信任库 + 登录授权记录）；次级区 = 局域网在线主机（mDNS 发现）。
/// **v0.7.1：互信（Mutual）设备点行即免配对码直连**（设备管理报障修复：记录
/// 列表的设备不能远程及登录）——在线 + 本机信任库认该主机为 Mutual 时走协议
/// 层快速通道（不使用 PIN，主机权威判定按长期公钥查库）；未在线/未互信保持
/// 只选中 + 就地反馈、不跳转「远程协助」页（v0.5.4 用户报障的行为保留）。
/// 矮窗口（或内容变高）时整页可滚动，避免互信列表/在线主机区溢出窗口外——
/// 与远程协助页同构（外层 ScrolledWindow，内层列表各自有界）。
pub(crate) fn build_devices_page(app: &AppRef) -> gtk4::Widget {
    let page = Box::new(Orientation::Vertical, 16);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_margin_top(20);
    page.set_margin_bottom(20);

    let head = Box::new(Orientation::Horizontal, 10);
    let title_col = Box::new(Orientation::Vertical, 2);
    let title = Label::new(None);
    app.tr_text({
        let t = title.clone();
        move || t.set_text(&tr!("dev.title"))
    });
    title.set_css_classes(&["page-title"]);
    title.set_xalign(0.0);
    title_col.append(&title);
    let hint = Label::new(None);
    app.tr_text({
        let h = hint.clone();
        move || h.set_text(&tr!("dev.subtitle"))
    });
    hint.set_css_classes(&["page-subtitle"]);
    hint.set_xalign(0.0);
    title_col.append(&hint);
    head.append(&title_col);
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

    // ---- 主区：互信设备（TOFU 信任库 + 授权记录）（v0.4.4：Frame → section_card）----
    let (trusted_card, _trusted_head, trusted_box) = section_card(app, "sec.trusted");
    let trusted_scroll = ScrolledWindow::new();
    trusted_scroll.set_child(Some(&app.trusted_list));
    trusted_scroll.set_min_content_height(200);
    trusted_scroll.set_vexpand(true);
    trusted_box.append(&trusted_scroll);
    page.append(&trusted_card);
    trusted_card.set_vexpand(true);

    // ---- 次级区：局域网在线主机（mDNS 发现）（v0.4.4：Frame → section_card）----
    let (dev_card, _dev_head, dev_box) = section_card(app, "sec.online");
    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&app.device_list));
    scroll.set_min_content_height(180);
    scroll.set_vexpand(true);
    dev_box.append(&scroll);
    page.append(&dev_card);

    {
        let app = app.clone();
        refresh_btn.connect_clicked(move |_| refresh_devices(&app));
    }
    // ---- 阶段 1 连接一体化（2026-12-13 ✓ R-146 方案 A ✓）----
    // 选中主机后**同页**输配对码并连接 ✓ 不再跨页去「远程协助」（旧文案明说
    // 「前往…页」✗ 用户往返两页 ✗）✓。表单在两个列表的处理闭包**之前**创建 ✓
    // （闭包要 move 克隆 ✓）✓；未选中主机时输入与按钮**不可用** ✓（与 ra 页
    // connect_btn 同策略 ✓ 防对空选择误触 ✓ ✓）✓。
    let dev_pin_row = Box::new(Orientation::Horizontal, 8);
    let dev_pin_cap = Label::new(None);
    {
        let l = dev_pin_cap.clone();
        app.tr_text(move || l.set_text(&tr!("lbl.pin")));
    }
    dev_pin_cap.set_valign(Align::Center);
    dev_pin_cap.set_css_classes(&["muted"]);
    dev_pin_row.append(&dev_pin_cap);
    // R-151 ✓：提升为 App 字段 ✓（三处清选中点要能禁用 ✓ 局部变量做不到 ✗）✓
    app.dev_pin_entry.set_max_length(6);
    app.dev_pin_entry.set_width_chars(10);
    app.dev_pin_entry.set_css_classes(&["pin-code"]);
    app.dev_pin_entry.set_placeholder_text(Some("——————"));
    app.set_connect_form_enabled(false); // 构建期初始禁用（三件同步 ✓ R-159 ✓）
    dev_pin_row.append(&app.dev_pin_entry);
    app.dev_connect_btn.set_css_classes(&["suggested-action"]);
    dev_pin_row.append(&app.dev_connect_btn);

    // 互信设备行点击：只选中主机 + 就地反馈，不跳转（v0.5.4 用户报障）——
    // 在线设备（发现列表按名匹配到地址）选中并点亮远程协助页连接按钮；
    // 未在线仅提示等对方开共享（无手动 IP 输入）。
    {
        let app = app.clone();
        let list = app.trusted_list.clone();
        list.connect_row_activated(move |_, row| {
            let idx = row.index() as usize;
            let snapshots = app.trusted_snapshots.borrow();
            let Some(entry) = snapshots.get(idx) else {
                return;
            };
            match app.devices.borrow().iter().find(|d| d.name == entry.name) {
                Some(d) => {
                    *app.selected_host.borrow_mut() = Some(d.clone());
                    app.set_connect_form_enabled(true);
                    app.ra_device_combo.set_tooltip_text(Some(&trf!(
                        "tip.host_selected",
                        &[("name", &d.name.to_string()), ("addr", &d.addr.to_string())]
                    )));
                    // v0.7.1 设备管理报障修复：在线 + 互信（Mutual）设备点行即
                    // 免配对码直连——协议层快速通道不使用 PIN；未在线/未互信
                    // 保持选中 + 指引（PIN 每个会话新生成，安全模型不变）。
                    if TrustStore::load().has_mutual_named(&d.name) {
                        app.set_dev_notice(&trf!(
                            "notice.mutual_dev",
                            &[("name", &d.name.to_string()), ("addr", &d.addr.to_string())]
                        ));
                        app.connect_to_host(&d.addr, d.port, &d.name, "");
                    } else {
                        app.set_dev_notice(&trf!(
                            "notice.trusted_picked",
                            &[("name", &d.name.to_string()), ("addr", &d.addr.to_string())]
                        ));
                    }
                }
                None => {
                    *app.selected_host.borrow_mut() = None;
                    app.set_connect_form_enabled(false);
                    app.ra_device_combo.set_tooltip_text(Some(&trf!(
                        "notice.trusted_offline",
                        &[("name", &entry.name.to_string())]
                    )));
                    app.set_dev_notice(&trf!(
                        "notice.trusted_offline",
                        &[("name", &entry.name.to_string())]
                    ));
                }
            }
        });
    }
    // 在线主机列表选中 → 选中该主机并就地反馈，不跳页（v0.5.4）——
    // 配对码在本页下方输入（阶段 1 连接一体化 ✓ 不再跨页 ✓）✓。
    {
        let app = app.clone();
        let list = app.device_list.clone();
        list.connect_row_selected(move |_, row| {
            if app.dev_syncing.get() {
                // 程序恢复选中（refresh_devices 按 id 复位）：数据已同步，无副作用。
                return;
            }
            if let Some(row) = row {
                // 行与 app.devices 同序（refresh_devices 按 devices 顺序 append，
                // 刷新同步完成才处理点击），index 关联在该时点安全。
                let idx = row.index() as usize;
                let dev = app.devices.borrow().get(idx).cloned();
                if let Some(d) = dev {
                    let addr = d.addr.clone();
                    let name = d.name.clone();
                    *app.selected_host.borrow_mut() = Some(d);
                    app.set_connect_form_enabled(true);
                    app.ra_device_combo.set_tooltip_text(Some(&trf!(
                        "tip.host_selected",
                        &[("name", &name.to_string()), ("addr", &addr.to_string())]
                    )));
                    // v0.7.1：互信设备在远程协助页留空配对码即可直连（快速通道）。
                    let fast_hint = if TrustStore::load().has_mutual_named(&name) {
                        &tr!("notice.fast_hint")
                    } else {
                        ""
                    };
                    app.set_dev_notice(&trf!(
                        "notice.online_picked",
                        &[
                            ("name", &name.to_string()),
                            ("addr", &addr.to_string()),
                            ("fast", fast_hint)
                        ]
                    ));
                }
            }
        });
    }
    // 设备页选中反馈行（v0.5.4）：吸底展示，两个列表的点击/选中共用。
    app.dev_select_hint.set_xalign(0.0);
    app.dev_select_hint.set_wrap(true);
    app.dev_select_hint.set_max_width_chars(72);
    app.dev_select_hint.set_css_classes(&["muted"]);
    app.set_dev_notice(&tr!("notice.dev_hint_init"));
    page.append(&app.dev_select_hint);
    page.append(&dev_pin_row);
    // 就地连接 ✓（2026-12-13 阶段 1 ✓）：走 app_runtime 的统一入口 ✓
    // 错误显示在 dev_select_hint ✓（本页可见 ✓ 不依赖 ra 页的 client_error ✓）✓。
    {
        let app = app.clone();
        let dev_pin = app.dev_pin_entry.clone();
        let dev_connect = app.dev_connect_btn.clone();
        dev_connect.connect_clicked(move |_| {
            let pin = dev_pin.text().trim().to_string();
            if let Err(msg) = app.start_client_with_pin(&pin) {
                app.set_dev_error(&msg); // R-160 ✓ 错误红字 ✓
            }
        });
    }
    {
        let app = app.clone();
        let dev_pin = app.dev_pin_entry.clone();
        dev_pin.clone().connect_activate(move |_| {
            let pin = dev_pin.text().trim().to_string();
            if let Err(msg) = app.start_client_with_pin(&pin) {
                app.set_dev_error(&msg); // R-160 ✓ 错误红字 ✓
            }
        });
    }
    let scroll = ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.into()
}

/// 刷新设备列表（进程内 mdns-sd 轮询）。
/// 整表刷新后按设备 id 定位新行位置：None = 未选中或选中目标已消失。
/// 不按 index 恢复——mDNS 顺序在刷新间可能变化，index 恢复会把选中
/// 跳成别的设备（或跳回首行默认项）。
pub(crate) fn restore_selection_position(
    devices: &[DeviceInfo],
    selected_id: Option<&str>,
) -> Option<usize> {
    let id = selected_id?;
    devices.iter().position(|d| d.id == id)
}

/// 设备页在线主机列表签名（纯函数）：id/名称/地址的有序拼接。
/// 不含 last_seen（mDNS 每轮都变）——3s 刷新签名未变即跳过整表重建。
pub(crate) fn device_list_signature(devices: &[DeviceInfo]) -> String {
    let mut keyed: Vec<String> = devices
        .iter()
        .map(|d| format!("{}|{}|{}", d.id, d.name, d.addr))
        .collect();
    keyed.sort();
    keyed.join(",")
}

/// 远程协助页「远程协助他人」下拉候选签名（纯函数，单测覆盖）：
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
        statics.join(",")
    )
}

/// 「远程协助他人」发现状态行文案（纯函数，单测覆盖四态）：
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

/// 重建「远程协助他人」下拉：在线主机（id=地址，🖥 名称 + 地址），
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
    for d in devices {
        app.ra_device_combo
            .append(Some(&d.addr), &format!("🖥 {}（{}）", d.name, d.addr));
    }
    for t in trusted {
        if !devices.iter().any(|d| d.name == t.name) {
            app.ra_device_combo.append(
                Some(&format!("{COMBO_TRUSTED_PREFIX}{}", t.name)),
                &trf!("combo.trusted_offline", &[("name", &t.name.to_string())]),
            );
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
    }
    // 恢复原选中（还在候选里）；无有效原选中时置空（连接按钮保持不可点，
    // 用户需要显式从发现列表选一台——流程零配置但不隐式自动连接）。
    let keep = prev_selected.filter(|id| {
        id.starts_with(COMBO_TRUSTED_PREFIX)
            || id.starts_with(COMBO_STATIC_PREFIX)
            || devices.iter().any(|d| &d.addr == id)
    });
    if keep.is_none() && had_prev {
        // 原选中的在线主机已消失：清陈旧选中并禁连接按钮（避免连到已下线地址）。
        // R-151 ✓：内嵌表单同禁 ✓（与 connect_btn 同步 ✓ 状态单一来源 ✓）✓
        *app.selected_host.borrow_mut() = None;
        app.set_connect_form_enabled(false);
        // R-165 ✓：清选中必须同步更新本页反馈行 ✗ 否则 hint 还显示「已选主机 X」✗
        app.set_dev_notice(&tr!("notice.host_offline"));
    }
    app.ra_device_combo.set_active_id(keep.as_deref());
    app.dev_syncing.set(false);
}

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
    // v0.5.3：mDNS 发现保活——mdns-sd 监听流在首次解析后静默（对端
    // 主机记录恒定不变，A 记录缓存刷新不通知监听器），活主机 30s 即被
    // 摘除判死（v0.5.2 实机：主机在线、网络有应答，但列表空白、无法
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
    // 本机自发现过滤：Host 开启共享后本机的 mDNS 广播会被自己解析出来，
    // 出现在「局域网内 N 台主机」里（用户反馈）。双判据剔除：当前广播 id
    // 匹配，或条目地址落在本机地址集合（v0.5.2：重启后旧 pid 残留条目按
    // id 匹配不到，地址判据恒定成立）；对端主机/同机双实例不受影响。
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
    // 远程协助页「远程协助他人」头部计数（与设备页同源）。
    // 变更守卫：3s 轮询恒走本函数，文本未变时不 set_text——
    // 避免每轮无意义重新排队重量排（GtkBox 0×0 预测量告警的来源之一）。
    let count_text = if devices.is_empty() {
        tr!("discovery.count_none")
    } else {
        trf!("discovery.count", &[("n", &devices.len().to_string())])
    };
    if app.ra_dev_count.text().as_str() != count_text.as_str() {
        app.ra_dev_count.set_text(&count_text);
    }
    // 发现状态行（发现中/无可用主机/已发现 N 台）——与计数互补的细粒度提示。
    let disc_text = ra_discovery_status(polls, devices.len(), None);
    if app.ra_disc_status.text().as_str() != disc_text.as_str() {
        app.ra_disc_status.set_text(&disc_text);
    }
    // v0.4.0：互信设备列表与协助下拉随发现刷新一并重建（各自带签名防抖）。
    rebuild_trusted_list(app, &devices);
    rebuild_ra_device_combo(
        app,
        &devices,
        &app.trusted_snapshots.borrow(),
        &app.config.borrow().static_hosts,
    );
    // 设备集签名未变（不含 last_seen：mDNS 每轮都会变）：整表跳过重建——
    // 3s 定时刷新只改计数文本，行与选中态原样保留（防闪烁、防焦点丢失、
    // 防用户点选瞬间被抽换）。选中态本就与上轮一致，无需按 id 重放。
    let devices_sig = device_list_signature(&devices);
    if *app.dev_list_sig.borrow() == devices_sig {
        return;
    }
    app.dev_list_sig.borrow_mut().clone_from(&devices_sig);
    // 记住当前选中的设备 id：整表重建后按 id 恢复选中，不再跳回首行默认项。
    let selected_id = app.selected_host.borrow().as_ref().map(|d| d.id.clone());
    // 清掉已消失的旧条目（mdns-sd 的 Remove 事件由 poll 内部处理）。
    while let Some(child) = app.device_list.first_child() {
        app.device_list.remove(&child);
    }
    if devices.is_empty() {
        let empty = Label::new(Some(&tr!("empty.devices")));
        empty.set_css_classes(&["muted"]);
        empty.set_margin_top(12);
        empty.set_margin_bottom(12);
        app.device_list.append(&empty);
        // 选中目标已消失：清掉引用，避免连接按钮连到已下线的设备。
        if selected_id.is_some() {
            *app.selected_host.borrow_mut() = None;
            // R-159 ✓：三件同禁走唯一入口（R-151 此处漏 connect_btn ✗）
            app.set_connect_form_enabled(false);
            // R-165 ✓：同步更新反馈行 ✗
            app.set_dev_notice(&tr!("notice.list_empty"));
        }
        return;
    }
    for dev in devices {
        let row = ListBoxRow::new();
        let row_box = Box::new(Orientation::Horizontal, 8);
        row_box.set_margin_start(8);
        row_box.set_margin_end(8);
        row_box.set_margin_top(8);
        row_box.set_margin_bottom(8);
        let name = Label::new(Some(&format!("🖥 {}", dev.name)));
        name.set_hexpand(true);
        name.set_xalign(0.0);
        let addr = Label::new(Some(&format!("{}:{}", dev.addr, dev.port)));
        addr.set_css_classes(&["muted"]);
        row_box.append(&name);
        row_box.append(&addr);
        row.set_child(Some(&row_box));
        app.device_list.append(&row);
    }
    // 按设备 id 恢复选中（mDNS 顺序可能变化，不能按旧 index 恢复）。
    if let Some(id) = selected_id {
        // 置位防跳页守卫：恢复选中触发的 row_selected 只应同步数据，
        // 不应把用户从设备页弹回远程协助页（定时刷新同此）。
        app.dev_syncing.set(true);
        match restore_selection_position(&app.devices.borrow(), Some(&id)) {
            Some(pos) => {
                if let Some(row) = app.device_list.row_at_index(pos as i32) {
                    app.device_list.select_row(Some(&row));
                }
                if let Some(d) = app.devices.borrow().get(pos).cloned() {
                    *app.selected_host.borrow_mut() = Some(d);
                }
            }
            None => {
                *app.selected_host.borrow_mut() = None;
                // R-159 ✓：三件同禁走唯一入口（R-151 此处漏 connect_btn ✗）
                app.set_connect_form_enabled(false);
                // R-165 ✓：同步更新反馈行 ✗
                app.set_dev_notice(&tr!("notice.host_gone"));
            }
        }
        app.dev_syncing.set(false);
    }
}
