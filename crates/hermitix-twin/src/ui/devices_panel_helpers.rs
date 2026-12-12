//! 设备页辅助层（按规则 22 从 devices_panel.rs 拆出：母件超 800 行 ✓）。
//!
//! 包含：互信列表签名 / 互信列表重建（TOFU 行 + 授权行 + 空态 ✓）。
//! 公开路径经母文件 `pub(crate) use` re-export 不变。

use super::*;
use hermitix_session::PermissionBits;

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
        let empty = Label::new(Some(&tr!("empty.trusted")));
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
        row_box.set_margin_top(8);
        row_box.set_margin_bottom(8);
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
            tr!("dev.perm_expired")
        } else {
            let hours = (entry.expires_at - now_unix_secs()) / 3600 + 1;
            trf!("dev.perm_expiry", &[("h", &hours.to_string())])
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
                                app.header_status.set_text(&trf!(
                                    "notice.perm_updated",
                                    &[
                                        ("dev", &dev_name.to_string()),
                                        ("bit", &bit_label.to_string()),
                                        (
                                            "state",
                                            &if enabled {
                                                tr!("word.allowed")
                                            } else {
                                                tr!("word.closed")
                                            }
                                            .to_string()
                                        )
                                    ]
                                ));
                                logsink::push_ui(
                                    LogLevel::Info,
                                    &format!(
                                        "授权变更：{dev_name} · {bit_label} → {}",
                                        if enabled {
                                            tr!("word.allowed")
                                        } else {
                                            tr!("word.closed")
                                        }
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
                                app.header_status.set_text(&trf!(
                                    "notice.perm_not_found",
                                    &[("dev", &dev_name.to_string())]
                                ));
                            }
                            Err(e) => {
                                // 落盘失败 → 如实报错 + 保留旧值 ✓（不得静默失败 ✓）。
                                btn.set_active(!enabled);
                                app.header_status.set_text(&trf!(
                                    "err.perm_change_failed",
                                    &[("e", &e.to_string())]
                                ));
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
        let del_label = if entry.revoked {
            tr!("word.unrevoke")
        } else {
            tr!("word.revoke")
        };
        let del = Button::with_label(del_label.as_str());
        del.set_css_classes(&["flat", "destructive-action"]);
        del.set_valign(Align::Center);
        let del_tip = if entry.revoked {
            tr!("tip.unrevoke")
        } else {
            trusted_delete_tooltip(is_connected).to_string()
        };
        del.set_tooltip_text(Some(&del_tip));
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
                let confirm_label = if entry_revoked {
                    tr!("word.confirm_unrevoke")
                } else {
                    tr!("word.confirm_revoke")
                };
                if btn.label().as_deref() != Some(confirm_label.as_str()) {
                    btn.set_label(&confirm_label);
                    let btn_reset = btn.clone();
                    // R-164 ✓：世代号防连点时旧计时器提前还原确认态 ✗
                    let serial = app.feedback_serial.get().wrapping_add(1);
                    app.feedback_serial.set(serial);
                    let app_ser = app.clone();
                    glib::timeout_add_local(Duration::from_secs(3), move || {
                        if app_ser.feedback_serial.get() != serial {
                            return glib::ControlFlow::Break;
                        }
                        btn_reset.set_label(&if entry_revoked {
                            tr!("word.unrevoke")
                        } else {
                            tr!("word.revoke")
                        });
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
                        app.header_status
                            .set_text(&trf!("notice.unrevoked", &[("dev", &dev_name.to_string())]));
                        logsink::push_ui(LogLevel::Info, &format!("已解除撤销：{dev_name}"));
                    } else {
                        app.header_status.set_text(&trf!(
                            "notice.unrevoke_not_found",
                            &[("dev", &dev_name.to_string())]
                        ));
                    }
                    refresh_devices(&app);
                    return;
                }
                let revoked =
                    crate::trust_actions::revoke_trust_entry(app.runtime.borrow().as_ref(), &fp);
                let hit_selected = app
                    .selected_host
                    .borrow()
                    .as_ref()
                    .is_some_and(|d| d.name == dev_name);
                if hit_selected {
                    *app.selected_host.borrow_mut() = None;
                    // R-159 ✓：撤销命中当前选中 → 三件同禁走唯一入口 ✓（此前漏 ✗ 守卫当场抓红 ✓）
                    app.set_connect_form_enabled(false);
                    // R-165 ✓：同步更新反馈行 ✗
                    app.set_dev_notice(&tr!("notice.dev_revoked_selected"));
                }
                // 缓存与签名失效，强制整表重排（授权记录路径无 mtime 变化可依）。
                *app.trust_cache.borrow_mut() = None;
                *app.trusted_sig.borrow_mut() = String::new();

                match revoked {
                    crate::trust_actions::RevokeOutcome::Revoked => {
                        app.header_status
                            .set_text(&trf!("notice.revoked", &[("dev", &dev_name.to_string())]));
                        logsink::push_ui(LogLevel::Info, &format!("互信设备已撤销：{dev_name}"));
                    }
                    crate::trust_actions::RevokeOutcome::AlreadyRevoked => {
                        app.header_status.set_text(&trf!(
                            "notice.already_revoked",
                            &[("dev", &dev_name.to_string())]
                        ));
                    }
                    crate::trust_actions::RevokeOutcome::NotFound => {
                        app.header_status.set_text(&trf!(
                            "notice.revoke_not_found",
                            &[("dev", &dev_name.to_string())]
                        ));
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
/// 当前 Unix 秒（授权到期提示用；本机时钟回拨时按 0 处理）。
fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
