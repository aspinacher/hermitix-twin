//! 设备页与设备列表层（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 包含：设备页构建、设备/互信列表重建、发现列表与下拉候选签名、发现状态文案。
//! 公开路径经母文件 `pub(crate) use` re-export 不变（调用方无需改路径）。

use hermitix_session::PermissionBits;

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
    page.set_margin_bottom(18);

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
                    app.connect_btn.set_sensitive(true);
                    app.ra_device_combo
                        .set_tooltip_text(Some(&format!("已选主机：{}（{}）", d.name, d.addr)));
                    // v0.7.1 设备管理报障修复：在线 + 互信（Mutual）设备点行即
                    // 免配对码直连——协议层快速通道不使用 PIN；未在线/未互信
                    // 保持选中 + 指引（PIN 每个会话新生成，安全模型不变）。
                    if TrustStore::load().has_mutual_named(&d.name) {
                        app.dev_select_hint.set_text(&format!(
                            "互信设备「{}」（{}）免配对码直连中…",
                            d.name, d.addr
                        ));
                        app.connect_to_host(&d.addr, d.port, &d.name, "");
                    } else {
                        app.dev_select_hint.set_text(&format!(
                            "已选主机「{}」（{}）——前往「远程协助」页输入配对码即可连接。",
                            d.name, d.addr
                        ));
                    }
                }
                None => {
                    *app.selected_host.borrow_mut() = None;
                    app.connect_btn.set_sensitive(false);
                    app.ra_device_combo.set_tooltip_text(Some(&format!(
                        "「{}」当前离线——等对方开启共享后将自动出现在列表。",
                        entry.name
                    )));
                    app.dev_select_hint.set_text(&format!(
                        "「{}」当前离线——等对方开启共享后将自动出现在列表。",
                        entry.name
                    ));
                }
            }
        });
    }
    // 在线主机列表选中 → 选中该主机并就地反馈，不跳页（v0.5.4）——
    // 配对码仍需在「远程协助」页手工输入（安全检查），用户自行前往。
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
                    app.connect_btn.set_sensitive(true);
                    app.ra_device_combo
                        .set_tooltip_text(Some(&format!("已选主机：{name}（{addr}）")));
                    // v0.7.1：互信设备在远程协助页留空配对码即可直连（快速通道）。
                    let fast_hint = if TrustStore::load().has_mutual_named(&name) {
                        "（互信设备：配对码可留空直连）"
                    } else {
                        ""
                    };
                    app.dev_select_hint.set_text(&format!(
                        "已选主机「{name}」（{addr}）——前往「远程协助」页输入配对码即可连接{fast_hint}。"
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
    app.dev_select_hint
        .set_text("点击记录即选中主机（不离开本页）；选定后前往「远程协助」页输入配对码连接。");
    page.append(&app.dev_select_hint);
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
        return format!("主机发现失败：{e}——正在自动重试；如持续失败，请检查网络与防火墙设置。");
    }
    if polls < 2 {
        return "正在发现局域网内的主机…".to_string();
    }
    match count {
        0 => "暂未发现主机——请确认对方已在「远程协助本机」开启共享，且与本机处于同一网络；主机出现后将自动加入列表。"
            .to_string(),
        1 => "已发现 1 台主机——选中后输入配对码即可连接。".to_string(),
        n => format!("已发现 {n} 台主机——请选择一台并输入配对码。"),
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
                &format!("🔒 {}（互信未在线）", t.name),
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
        *app.selected_host.borrow_mut() = None;
        app.connect_btn.set_sensitive(false);
    }
    app.ra_device_combo.set_active_id(keep.as_deref());
    app.dev_syncing.set(false);
}

/// 当前 Unix 秒（授权到期提示用；本机时钟回拨时按 0 处理）。
fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 互信设备列表签名（v0.5.4 纯函数，单测覆盖）：**条数** + 每行
/// name|fingerprint|user|level|online。内容或在线态任一变化签名即变，
/// `rebuild_trusted_list` 据此跳过整表重建（3s 发现刷新防抖）。
///
/// **条数必须进签名**：空列表签名与删除路径清空的 `trusted_sig`("") 及
/// 初值撞车——v0.5.4 用户实证「剩余最后一条记录的时候删除不掉」：盘上
/// 互信记录删除已成功落盘，但新签名（条目为空时的 `"\n"`）与旧签名
/// （删除路径清空的 `""`）字符串相等 → rebuild 提前 return → 最后一条
/// 已删记录残留 UI（重启后才消失）。空态签名恒为 `"0\n"`，与任何非空态
/// 及空串互异。
pub(crate) fn trusted_list_signature(
    entries: &[TrustedEntry],
    online: &std::collections::BTreeSet<&str>,
) -> String {
    let rows = entries
        .iter()
        .map(|e| {
            format!(
                "{}|{}|{}|{}|{}",
                e.name,
                e.fingerprint,
                e.user.as_deref().unwrap_or(""),
                e.level.label(),
                online.contains(e.name.as_str())
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{}\n{}", entries.len(), rows)
}

/// 重建设备页互信设备列表（v0.4.0）：TOFU 信任库；在线态按当前发现
/// 列表名匹配标注。行数据镜像到 trusted_snapshots 供点击取用。
/// （v0.12.0：登录授权记录随凭证登录移除而删除。）
pub(crate) fn rebuild_trusted_list(app: &App, devices: &[DeviceInfo]) {
    // 信任库文件未变（mtime + 长度）时复用缓存：3s 发现刷新不应每轮重读磁盘。
    let file_stat = std::fs::metadata(TrustStore::path())
        .ok()
        .map(|m| (m.modified().ok(), m.len()));
    let mut entries: Vec<TrustedEntry> = {
        let cache = app.trust_cache.borrow().clone();
        let cache_hit = matches!(
            (&file_stat, &cache),
            (
                Some((Some(mtime), len)),
                Some((Some(cached_mtime), cached_len, cached))
            ) if mtime == cached_mtime && len == cached_len
        );
        if cache_hit {
            cache.map(|c| c.2).unwrap_or_default()
        } else {
            let fresh: Vec<TrustedEntry> = TrustStore::load()
                .entries()
                .into_iter()
                .map(|(fp, t)| TrustedEntry {
                    name: t.name,
                    fingerprint: fp,
                    user: None,
                    first_seen: t.first_seen,
                    level: t.level,
                    revoked: t.revoked,
                    permissions: t.permissions,
                    expires_at: t.expires_at,
                })
                .collect();
            // 只有取到文件元数据时才写缓存（None 时下轮继续尝试读盘）。
            if let Some((mtime, len)) = &file_stat {
                *app.trust_cache.borrow_mut() = Some((*mtime, *len, fresh.clone()));
            }
            fresh
        }
    };
    // 最近互信在前（desc）；时间戳相同（同毫秒批量写入）时按名称稳定 tiebreak，
    // 否则 3s 发现刷新会让互信列表在两行之间反复跳动（「凭证授权」指纹同串更需稳定）。
    entries.sort_by(|a, b| {
        b.first_seen
            .cmp(&a.first_seen)
            .then_with(|| a.name.cmp(&b.name))
    });
    // 签名（内容 + 在线态 + 已连接态）未变 → 跳过整表重建：3s 刷新不重排行，
    // 行内焦点/选中不丢，也不再闪一下（snapshots 与上轮一致，无需重写）。
    let online: std::collections::BTreeSet<&str> =
        devices.iter().map(|d| d.name.as_str()).collect();
    // R-14：已连接态按**指纹**判定（设备名可仿冒，不参与判定）。
    let connected = connected_fingerprints(&app.host_clients.borrow());
    let connected_sig = connected.iter().cloned().collect::<Vec<_>>().join(",");
    let signature = format!(
        "{}\n{}",
        trusted_list_signature(&entries, &online),
        connected_sig
    );
    if *app.trusted_sig.borrow() == signature {
        return;
    }
    *app.trusted_sig.borrow_mut() = signature;
    *app.trusted_snapshots.borrow_mut() = entries.clone();

    while let Some(child) = app.trusted_list.first_child() {
        app.trusted_list.remove(&child);
    }
    if entries.is_empty() {
        let empty = Label::new(Some(
            "暂无互信设备——首次成功连接主机后自动记录（TOFU 密钥互信）；\n在「远程协助他人」选择发现到的主机并输入配对码即可发起首次连接。",
        ));
        empty.set_css_classes(&["muted"]);
        empty.set_xalign(0.0);
        empty.set_margin_top(12);
        empty.set_margin_bottom(12);
        app.trusted_list.append(&empty);
        return;
    }
    for entry in entries {
        let row = ListBoxRow::new();
        // v0.4.3：Legacy 旧记录灰显——不参与免 PIN 判定，避免用户误以为可直连。
        let legacy = matches!(entry.level, TrustLevel::Legacy);
        if legacy {
            row.set_css_classes(&["legacy-row"]);
        }
        let row_box = Box::new(Orientation::Horizontal, 8);
        row_box.set_margin_start(8);
        row_box.set_margin_end(8);
        row_box.set_margin_top(6);
        row_box.set_margin_bottom(6);
        let text_col = Box::new(Orientation::Vertical, 2);
        text_col.set_hexpand(true);
        let name = Label::new(Some(&trusted_row_text(&entry)));
        name.set_xalign(0.0);
        name.set_selectable(true);
        text_col.append(&name);
        let online = devices.iter().any(|d| d.name == entry.name);
        // R-14：已连接按指纹判定——「正在看本机画面」的行要点明删除的后果。
        let is_connected = connected.contains(&entry.fingerprint);
        // R-28：授权位随行展示（用户要能看见自己授了什么）。
        let permissions_zh = PermissionBits::new(entry.permissions).describe_zh();
        // 授权到期提示（协议 §12）：到期后只剩 VIEW。
        let expiry_zh = if entry.expires_at == 0 {
            String::new()
        } else if entry.expires_at <= now_unix_secs() {
            " · 控制授权已过期".to_string()
        } else {
            let hours = (entry.expires_at - now_unix_secs()) / 3600 + 1;
            format!(" · 控制授权 {hours} 小时后到期")
        };
        let meta_text = trusted_row_meta_text(
            online,
            is_connected,
            legacy,
            entry.revoked,
            &permissions_zh,
            &expiry_zh,
        );
        let meta = Label::new(Some(&meta_text));
        meta.set_css_classes(&[if online { "online-text" } else { "muted" }]);
        meta.set_xalign(0.0);
        text_col.append(&meta);
        // R-52：授权位做成**可选能力开关**（默认全亮＝授权即可信 ✓；观看也可关 ✓）。
        // 墓碑行不给开关（撤销需显式解除 ✓ → 避免顺带复活 ✓）。
        if !entry.revoked {
            let switch_row = Box::new(Orientation::Horizontal, 6);
            for (bit, label_text, tip) in PERMISSION_SWITCHES {
                let toggle = gtk4::ToggleButton::with_label(label_text);
                toggle.set_active(capability_enabled(entry.permissions, bit));
                toggle.set_tooltip_text(Some(tip));
                toggle.set_css_classes(&["flat"]);
                {
                    let app = app
                        .self_ref
                        .borrow()
                        .as_ref()
                        .expect("App 自引用未初始化（build 时即应写入）")
                        .clone();
                    let fp = entry.fingerprint.clone();
                    let dev_name = entry.name.clone();
                    let current_bits = entry.permissions;
                    let entry_revoked = entry.revoked;
                    let bit_label = label_text.to_string();
                    toggle.connect_clicked(move |btn| {
                        let enabled = btn.is_active();
                        // UI 侧防线 ✓（墓碑行本就不给开关 ✓；这里再挡一次状态过期 ✓）。
                        if let Err(msg) = ensure_permission_editable(entry_revoked) {
                            btn.set_active(!enabled);
                            app.header_status.set_text(&msg);
                            return;
                        }
                        let next_bits = toggle_permission_bits(current_bits, bit, enabled);
                        match crate::trust_actions::set_trust_permissions(&fp, next_bits) {
                            Ok(true) => {
                                app.header_status.set_text(&format!(
                                    "已更新「{dev_name}」的授权：{bit_label} {}",
                                    if enabled { "已允许" } else { "已关闭" }
                                ));
                                logsink::push_ui(
                                    LogLevel::Info,
                                    &format!(
                                        "授权变更：{dev_name} · {bit_label} → {}",
                                        if enabled { "允许" } else { "关闭" }
                                    ),
                                );
                                // 缓存失效 → 强制整表重排（权限不在行模型里 ✓）。
                                *app.trust_cache.borrow_mut() = None;
                                *app.trusted_sig.borrow_mut() = String::new();
                                refresh_devices(&app);
                            }
                            Ok(false) => {
                                // 无改动 / 记录不存在 → 如实说明并把开关拨回原状 ✓。
                                btn.set_active(!enabled);
                                app.header_status
                                    .set_text(&format!("未找到该互信记录，授权未变更：{dev_name}"));
                            }
                            Err(e) => {
                                // 落盘失败 → 如实报错 + 保留旧值 ✓（不得静默失败 ✓）。
                                btn.set_active(!enabled);
                                app.header_status.set_text(&format!("修改授权失败：{e}"));
                            }
                        }
                    });
                }
                switch_row.append(&toggle);
            }
            text_col.append(&switch_row);
        }
        row_box.append(&text_col);
        // 删除（v0.4.2）：两步确认防误触——首次点击按钮变「确认删除」并 3s 后
        // 自动复位；确认后删信任库条目（TOFU）或授权记录（凭证登录），
        // 下次连接该设备需重新配对/重新授权。
        // R-26：墓碑行的按钮变成「解除撤销」——撤销的唯一恢复入口是主人显式解除。
        let del = Button::with_label(if entry.revoked {
            "解除撤销"
        } else {
            "撤销"
        });
        del.set_css_classes(&["flat", "destructive-action"]);
        del.set_valign(Align::Center);
        del.set_tooltip_text(Some(if entry.revoked {
            "解除撤销：允许该设备重新配对（撤销本身不会自动恢复）"
        } else {
            trusted_delete_tooltip(is_connected)
        }));
        {
            // 行内闭包需要 'static AppRef：从 App 自引用取克隆（rebuild_* 只拿到 &App）。
            let app = app
                .self_ref
                .borrow()
                .as_ref()
                .expect("App 自引用未初始化（build 时即应写入）")
                .clone();
            let fp = entry.fingerprint.clone();
            let dev_name = entry.name.clone();
            // 墓碑行走「解除撤销」，其余行走「撤销」（R-26）。
            let entry_revoked = entry.revoked;
            del.connect_clicked(move |btn| {
                let confirm_label = if entry_revoked { "确认解除" } else { "确认撤销" };
                if btn.label().as_deref() != Some(confirm_label) {
                    btn.set_label(confirm_label);
                    let btn_reset = btn.clone();
                    glib::timeout_add_local(Duration::from_secs(3), move || {
                        btn_reset.set_label(if entry_revoked { "解除撤销" } else { "撤销" });
                        glib::ControlFlow::Break
                    });
                    return;
                }
                // R-11/R-24：真的撤销（此前写死 false → 按钮是**死按钮**，tooltip 承诺
                // 「撤销后下次连接需重新配对」从未兑现）。撤销 = 置墓碑 + 登记运行时撤销 →
                // 在途会话立即断开且不自动重连（设计 §9 撤销语义）。
                if entry_revoked {
                    // 解除撤销：只清墓碑，不登记运行时撤销（没有会话需要断）。
                    let cleared = crate::trust_actions::unrevoke_trust_entry(&fp);
                    if cleared {
                        app.header_status.set_text(&format!(
                            "已解除对「{dev_name}」的撤销——它可以重新配对连接"
                        ));
                        logsink::push_ui(LogLevel::Info, &format!("已解除撤销：{dev_name}"));
                    } else {
                        app.header_status
                            .set_text(&format!("未找到可解除撤销的互信记录：{dev_name}"));
                    }
                    refresh_devices(&app);
                    return;
                }
                let revoked = crate::trust_actions::revoke_trust_entry(
                    app.runtime.borrow().as_ref(),
                    &fp,
                );
                let hit_selected = app
                    .selected_host
                    .borrow()
                    .as_ref()
                    .is_some_and(|d| d.name == dev_name);
                if hit_selected {
                    *app.selected_host.borrow_mut() = None;
                }
                // 缓存与签名失效，强制整表重排（授权记录路径无 mtime 变化可依）。
                *app.trust_cache.borrow_mut() = None;
                *app.trusted_sig.borrow_mut() = String::new();

                match revoked {
                    crate::trust_actions::RevokeOutcome::Revoked => {
                        app.header_status.set_text(&format!(
                            "已撤销互信设备「{dev_name}」——当前会话已断开，不会自动重连；下次连接需重新配对（重新配对后自动恢复互信）"
                        ));
                        logsink::push_ui(LogLevel::Info, &format!("互信设备已撤销：{dev_name}"));
                    }
                    crate::trust_actions::RevokeOutcome::AlreadyRevoked => {
                        app.header_status.set_text(&format!(
                            "互信设备「{dev_name}」已是撤销状态（记录保留，重新配对可恢复）"
                        ));
                    }
                    crate::trust_actions::RevokeOutcome::NotFound => {
                        app.header_status
                            .set_text(&format!("未找到可撤销的互信记录：{dev_name}"));
                    }
                }
                refresh_devices(&app);
            });
        }
        row_box.append(&del);
        row.set_child(Some(&row_box));
        app.trusted_list.append(&row);
    }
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
        "局域网内暂未发现主机".to_string()
    } else {
        format!("局域网内发现 {} 台主机", devices.len())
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
        let empty = Label::new(Some(
            "未发现主机——请确认对方已在「远程协助 → 共享本机屏幕」开启共享，\n且与本机处于同一网络；对方开启共享后将自动出现在本列表。",
        ));
        empty.set_css_classes(&["muted"]);
        empty.set_margin_top(12);
        empty.set_margin_bottom(12);
        app.device_list.append(&empty);
        // 选中目标已消失：清掉引用，避免连接按钮连到已下线的设备。
        if selected_id.is_some() {
            *app.selected_host.borrow_mut() = None;
        }
        return;
    }
    for dev in devices {
        let row = ListBoxRow::new();
        let row_box = Box::new(Orientation::Horizontal, 8);
        row_box.set_margin_start(8);
        row_box.set_margin_end(8);
        row_box.set_margin_top(6);
        row_box.set_margin_bottom(6);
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
            None => *app.selected_host.borrow_mut() = None,
        }
        app.dev_syncing.set(false);
    }
}
