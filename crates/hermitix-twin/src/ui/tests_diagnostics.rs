//! 锁死：诊断必须报出互信条数、每条记录的等级/墓碑/**授权位**，以及已连接客户端
//! 与只读观看者占用——用户排查「为什么我的键鼠没反应」时最需要这一段。

use super::*;
use crate::runtime::HostClientInfo;
use hermitix_session::{TrustLevel, TrustedDevice};

fn device(name: &str, permissions: u8, revoked: bool) -> TrustedDevice {
    TrustedDevice {
        fingerprint: "fp".into(),
        name: name.into(),
        first_seen: 0,
        last_verified: 0,
        level: TrustLevel::Mutual,
        user: None,
        permissions,
        revoked,
        revoked_at: 0,
        expires_at: 0,
    }
}

#[test]
fn trust_overview_reports_entries_and_clients() {
    let entries = vec![
        ("fp-a".to_string(), device("客厅台式机", 0x03, false)),
        ("fp-b".to_string(), device("访客机", 0x01, true)),
    ];
    let clients = vec![HostClientInfo {
        fingerprint: "fp-a".into(),
        name: "客厅台式机".into(),
        addr: "192.168.1.9:48010".into(),
    }];
    let lines = trust_overview_lines(&entries, &clients);
    assert!(
        lines[0].contains("互信记录 2 条"),
        "首行报互信条数：{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("客厅台式机") && l.contains("权限：观看、键鼠输入")),
        "必须报出每条的授权位：{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("访客机") && l.contains("已撤销")),
        "必须标出撤销墓碑：{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("已连接客户端 1 个")),
        "必须报出已连接客户端数：{lines:?}"
    );
}

#[test]
fn trust_overview_always_reports_counts() {
    let lines = trust_overview_lines(&[], &[]);
    assert!(
        lines[0].contains("互信记录 0 条"),
        "空库也要报条数：{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("已连接客户端 0 个")),
        "空连接也要报数：{lines:?}"
    );
}

// ---- v0.17.2 F1 诊断弹窗缺陷波（cua 实机实测缺陷 → 单元 + 结构锁死）----

#[test]
fn udp_port_verdict_self_excludes_own_host_service() {
    // F1-③ 三态裁决：绑定成功=可绑定（与主机态无关）；绑定失败 × 主机活跃
    // =自身占用（INFO「主机服务运行中」）；绑定失败 × 主机不活跃=他进程
    // 占用（WARN「被占用」）——修复旧版把自身 48010 占用误报为冲突。
    assert_eq!(udp_port_verdict(true, true), UdpPortVerdict::Bindable);
    assert_eq!(udp_port_verdict(true, false), UdpPortVerdict::Bindable);
    assert_eq!(udp_port_verdict(false, true), UdpPortVerdict::SelfHost);
    assert_eq!(udp_port_verdict(false, false), UdpPortVerdict::OtherBusy);
}

#[test]
fn diagnostics_dialog_wires_esc_focusout_title_udp_selfexclude() {
    let src = include_str!("diagnostics.rs");
    // ① Esc 处理器：窗口级键控制器 + Escape → 统一关闭入口。
    assert!(
        src.contains("EventControllerKey::new()") && src.contains("Key::Escape"),
        "诊断弹窗缺 Esc 处理器 ✓"
    );
    // 统一关闭入口（按钮/Esc/失焦三路共用）+ destroy 防重入。
    assert!(
        src.contains("fn close_diagnostics_window") && src.contains("connect_destroy"),
        "缺统一关闭入口或 destroy 防重入 ✓"
    );
    // ② 失焦即关（is-active 通知，同 input.rs 窗口失焦机制）。
    assert!(
        src.contains("connect_is_active_notify") && src.contains("is_active()"),
        "诊断弹窗缺失焦关闭 ✓"
    );
    // ③ UDP 自检自身排除接线：裁决函数 + 主机活跃态判据 + INFO 词条。
    assert!(
        src.contains("udp_port_verdict") && src.contains("self_host_listening_on_default"),
        "UDP 自检自身排除逻辑缺失 ✓"
    );
    assert!(
        src.contains("\"diag.host_running\""),
        "主机服务运行中 INFO 词条缺失 ✓"
    );
    // ⑤ 高度自适应：固定高退役 + 滚动自然高度传播。
    assert!(
        !src.contains("default_height(640)") && src.contains("set_propagate_natural_height(true)"),
        "弹窗高度自适应未接线 ✓"
    );
    // ⑥ 标题去重：窗口标题栏保留「诊断」，卡片内文标题退役。
    assert!(
        src.contains(".title(tr!(\"sec.diag\"))"),
        "窗口标题栏必须保留诊断标题 ✓"
    );
    assert!(
        !src.contains("section_card(app, \"sec.diag\")"),
        "内文重复分区标题必须退役 ✓"
    );
}

#[test]
fn diag_locale_glyph_fix_and_info_key_dual_table() {
    // F1-④：警告行不再用 U+26A0（stat-mono 字体 Cascadia Mono/Consolas 缺
    // 字形 → 渲染空心方框），换纯文本标记；F1-③ 新 INFO 键双表在位
    // （i18n 双表对称测试同口径）。
    let zh = include_str!("../../locales/zh-CN.json");
    let en = include_str!("../../locales/en.json");
    let busy_zh = zh
        .lines()
        .find(|l| l.contains("\"diag.port_busy\""))
        .expect("zh-CN 缺 diag.port_busy");
    let busy_en = en
        .lines()
        .find(|l| l.contains("\"diag.port_busy\""))
        .expect("en 缺 diag.port_busy");
    assert!(
        !busy_zh.contains('\u{26A0}') && busy_zh.contains("[!]"),
        "zh 警告行仍含 U+26A0 ⚠（缺字形空心方框源）"
    );
    assert!(
        !busy_en.contains('\u{26A0}') && busy_en.contains("[!]"),
        "en 警告行仍含 U+26A0 ⚠（缺字形空心方框源）"
    );
    assert!(
        zh.contains("\"diag.host_running\"") && en.contains("\"diag.host_running\""),
        "diag.host_running 须双表同时加 ✓"
    );
}
