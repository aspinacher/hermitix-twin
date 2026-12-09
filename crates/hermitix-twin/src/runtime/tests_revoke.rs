//! R-11：互信**撤销**语义（设计 §9「撤销后立即删除会话密钥」）的测试。
//!
//! 缺陷（重构前，两处）：
//!
//! 1. 设备页的「删除互信记录」按钮是**死按钮**：回调里 `let removed = false;`
//!    写死，从不调用 `TrustStore::untrust` → tooltip 承诺的「删除后下次连接需重新配对」
//!    从未兑现（用户永远看到「记录未找到」）。
//! 2. 即便记录真被删了，**在途会话继续跑**：被删的设备仍在收我的键鼠与画面；
//!    客户端还会按退避**自动重连/重配**（撤销被自动重连抵消 = 没撤销）。
//!
//! 本文件锁死：
//! - 正例：撤销记录 → 记录**保留**但置墓碑（下次连接按 New 重新配对）；撤销 → 在途会话
//!   **立即**断开且**不自动重连**；
//! - 反例：撤销不存在的记录 → 不报错、不假装成功；撤销**别的**指纹 → 当前会话不受影响。

use crate::runtime::*;
use crate::trust_actions::revoke_trust_entry;
use hermitix_crypto::IdentityKeypair;
use hermitix_session::TrustStore;
use std::time::Duration;

/// 隔离数据根（与 runtime/tests_iso.rs 共用同一把锁 + 同一份实现）。
use super::tests_iso::TestHome;

/// 撤销集合里的指纹集合（读取运行时内部状态用）。
fn revoked_fingerprints(rt: &Runtime) -> Vec<String> {
    let set = rt.revoked_peers.lock().unwrap_or_else(|e| e.into_inner());
    set.iter().cloned().collect()
}

/// 正例：撤销互信记录 → 记录**保留**并置墓碑（协议 §9）；快速通道随之失效。
#[test]
fn revoke_trust_entry_marks_tombstone_and_keeps_record() {
    let _home = TestHome::new();
    let key = IdentityKeypair::generate().expect("生成测试身份失败");
    let pubkey = key.public_bytes();
    let fp = TrustStore::fingerprint(&pubkey);

    // 先落一条 Mutual 记录。
    let mut store = TrustStore::load();
    store
        .mark_mutual(&pubkey, "待撤销设备")
        .expect("写入互信记录失败");
    assert!(
        store.entries().iter().any(|(f, _)| f == &fp),
        "前置：记录应存在"
    );

    // 走真实动作路径（含撤销登记）。
    let rt = Runtime::new();
    let revoked = revoke_trust_entry(Some(&rt), &fp);
    assert_eq!(
        revoked,
        crate::trust_actions::RevokeOutcome::Revoked,
        "撤销既有记录必须是 Revoked"
    );
    let after = TrustStore::load();
    let entry = after
        .entries()
        .into_iter()
        .find(|(f, _)| f == &fp)
        .expect("撤销后记录必须保留（墓碑）");
    assert!(entry.1.revoked, "记录必须被标记为已撤销（协议 §9 墓碑）");
    assert!(entry.1.revoked_at > 0, "墓碑必须记录撤销时间（审计字段）");
    assert!(
        !after.is_mutually_trusted(&pubkey),
        "墓碑记录不得再享有免 PIN 快速通道"
    );
    assert_eq!(
        revoked_fingerprints(&rt),
        vec![fp.clone()],
        "撤销必须同时登记运行时撤销（否则在途会话继续、自动重连抵消撤销）"
    );
}

/// 反例：撤销不存在的记录 → NotFound（不假装成功），且不登记撤销。
#[test]
fn revoke_trust_entry_reports_missing_record_without_revoking() {
    let _home = TestHome::new();
    let rt = Runtime::new();
    let revoked = revoke_trust_entry(Some(&rt), "不存在的指纹");
    assert_eq!(
        revoked,
        crate::trust_actions::RevokeOutcome::NotFound,
        "撤销不存在的记录必须是 NotFound"
    );
    assert!(
        revoked_fingerprints(&rt).is_empty(),
        "没撤销掉记录就不该登记撤销"
    );
}

/// 正例 + 反例：撤销只影响**被撤销的那台设备**（不误伤其他互信设备）。
#[test]
fn revoking_one_peer_does_not_touch_others() {
    let _home = TestHome::new();
    let rt = Runtime::new();
    let key_a = IdentityKeypair::generate().expect("生成测试身份失败");
    let key_b = IdentityKeypair::generate().expect("生成测试身份失败");
    let fp_a = TrustStore::fingerprint(&key_a.public_bytes());
    let fp_b = TrustStore::fingerprint(&key_b.public_bytes());

    rt.revoke_peer(&fp_a);
    assert_eq!(revoked_fingerprints(&rt), vec![fp_a.clone()], "只应撤销 A");
    assert!(
        !revoked_fingerprints(&rt).contains(&fp_b),
        "B 未被撤销，不得被牵连"
    );

    // 监视器口径：A 被撤销 → 报告撤销；B → 不报告。
    let watch_a = RevocationWatch::new(rt.revoked_peers.clone(), &key_a.public_bytes());
    let watch_b = RevocationWatch::new(rt.revoked_peers.clone(), &key_b.public_bytes());
    assert!(watch_a.is_revoked(), "A 的监视器应报告已撤销");
    assert!(!watch_b.is_revoked(), "B 的监视器不应报告撤销");
}

/// 端到端（R-11 的核心证据）：撤销对端 → **在途会话立即断开**且**不自动重连**。
///
/// 修复前：会话继续跑（客户端继续收帧），且按退避自动重连——撤销形同虚设。
#[cfg(windows)]
#[test]
fn revoked_peer_session_is_dropped_and_not_reconnected() {
    use super::tests_b::{next_ui_frame, next_ui_pin, use_free_test_port, wait_for_mutual_entries};
    use async_channel::TryRecvError;

    let _home = TestHome::new();
    let (_port_guard, test_port) = use_free_test_port();

    let mk_device = |name: &str| DeviceInfo {
        id: name.into(),
        name: name.into(),
        addr: "127.0.0.1".into(),
        port: test_port,
        caps: String::new(),
        last_seen: 0,
    };
    let settings = VideoSettings {
        capture_backend: CaptureBackend::Cpu,
        gpu_adapter: 0,
        fps: 20,
        quality: 70,
        ..VideoSettings::default()
    };

    // 主机（独立身份）。
    let (host_tx, host_rx) = async_channel::unbounded();
    let mut host = Runtime::new();
    host.start_host(
        host_tx,
        mk_device("r11-host"),
        settings.clone(),
        "135790",
        false,
    )
    .unwrap();
    let _ = next_ui_pin(
        &host_rx,
        "主机 Pin（等待端口就绪）",
        Duration::from_secs(15),
        &mut Vec::new(),
    );
    let host_identity = super::tests_b::read_identity_bytes();
    let host_pub = IdentityKeypair::from_bytes(host_identity).public_bytes();
    let host_fp = TrustStore::fingerprint(&host_pub);

    // 客户端（独立身份 → 与主机不同公钥）。
    super::tests_b::write_identity_bytes(
        &IdentityKeypair::generate()
            .expect("生成客户端身份失败")
            .secret_bytes(),
    );
    let (client_tx, client_rx) = async_channel::unbounded();
    let mut client = Runtime::new();
    client
        .start_client(
            client_tx,
            "127.0.0.1",
            0,
            "r11-host",
            "135790",
            false,
            "r11-client",
            8,
        )
        .unwrap();

    // 会话建立（拿到首帧）。
    let _ = next_ui_frame(
        &client_rx,
        "撤销前首帧",
        Duration::from_secs(45),
        None,
        &mut Vec::new(),
    );
    wait_for_mutual_entries(2, Duration::from_secs(10));

    // 撤销主机（= 用户在设备页删掉它的互信记录）。
    client.revoke_peer(&host_fp);

    // 断言 1：在途会话**立即**断开 —— 客户端收到「互信已撤销/重新配对」类失败，
    // 而不是继续收帧。
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut saw_revoked_failure = false;
    let mut saw_reconnect = false;
    while std::time::Instant::now() < deadline {
        match client_rx.try_recv() {
            Ok(UiMessage::Failed(_, msg)) => {
                eprintln!("R-11：撤销后客户端上报失败：{msg}");
                saw_revoked_failure = true;
                break;
            }
            Ok(UiMessage::Phase(Phase::Reconnecting { .. })) => {
                saw_reconnect = true;
                break;
            }
            Ok(_) => {}
            Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => panic!("客户端通道异常：{e}"),
        }
    }
    assert!(
        saw_revoked_failure,
        "撤销后应立刻上报失败（会话被拆），而不是继续静默或自动重连"
    );
    assert!(
        !saw_reconnect,
        "撤销后不得自动重连（撤销被自动重连抵消 = 没撤销）"
    );

    client.stop();
    host.stop();
}
