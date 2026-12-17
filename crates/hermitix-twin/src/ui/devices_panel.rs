//! 发现列表与设备候选层（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! P10 Moonlight 风格化：原设备页（互信设备管理）并入设置页安全页签，独立
//! 设备页下线；连接入口全应用唯一（首页磁贴网格，connect_panel.rs）。
//! 本文件承载：发现轮询刷新、候选签名（磁贴重建防抖共用）、发现状态文案。
//! 公开路径经母文件 `pub(crate) use` re-export 不变（调用方无需改路径）。

use super::*;

/// 在线主机（addr 键）+ 互信未在线设备（trusted:name 键）+ 静态主机
/// （static:addr:port 键，F-DIS-003）的有序拼接。
/// 刷新（每 3s）只在签名变化时重建磁贴内容——避免重建期闪烁与选中丢失。
/// 名字保留 combo 前缀是历史兼容（tests_a 与台账引用此名）；语义 = 候选集签名。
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

/// 刷新设备发现（进程内 mdns-sd 轮询；3s 定时 + 手动刷新触发）。
/// 结果喂三处：互信列表在线标注（设置页）、首页磁贴候选、发现状态行。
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
    // 发现状态行（发现中/无可用主机/已发现 N 台）——首页页头右侧常驻。
    // 变更守卫：3s 轮询恒走本函数，文本未变时不 set_text——避免每轮无意义
    // 重新排队重量排（GtkBox 0×0 预测量告警的来源之一）。
    let disc_text = ra_discovery_status(polls, devices.len(), None);
    // G4 空状态去重（割裂源⑦）：「暂未发现主机」文案与底部空提示重复（右上
    // 截断版 vs 底部完整版，同文）；保留底部完整版（conn_empty_hint），右上
    // 状态行空态留白（仅发现中/已发现/失败三态显示）。
    let disc_text = if disc_text == tr!("discovery.none") {
        String::new()
    } else {
        disc_text
    };
    if app.ra_disc_status.text().as_str() != disc_text.as_str() {
        app.ra_disc_status.set_text(&disc_text);
    }
    rebuild_trusted_list(app, &devices);
    rebuild_host_tiles(
        app,
        &devices,
        &app.trusted_snapshots.borrow(),
        &app.config.borrow().static_hosts,
    );
}
