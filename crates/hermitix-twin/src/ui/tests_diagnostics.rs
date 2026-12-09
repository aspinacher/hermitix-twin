//! 诊断弹窗的「互信与授权现状」用例（R-30）。
//!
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

/// 正例：互信条数、授权位、墓碑、已连接客户端与只读观看者占用都要出现。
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

/// 反例：空信任库也必须给出一行结论（不能返回空列表让诊断“少一段”）。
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
