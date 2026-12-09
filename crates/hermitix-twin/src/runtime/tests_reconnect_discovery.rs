//! R-8：客户端重连必须**重新发现**（主机 IP/端口变化后自动找回）。
//!
//! 缺陷（设计 `方案文档-互信配对与端口加密变化兼容-2026-12-06.md` §10.1 阶段 3
//! 自标「未验证」的那条）：客户端重连只重试**会话开始时缓存的地址**
//! （`hs_target` 一次构建、终身不变）——主机换 IP/端口后，自动重连永远连不上
//! 旧地址，场景 1/2/7「端口或 IP 变化后客户端还能找回」**不成立**（只有用户
//! 手动在设备列表重选才行）。
//!
//! 修法：UI 每次 mDNS 轮询后把最新设备列表发布进 Runtime 的发现缓存；
//! 客户端每次握手前按主机名解析目标地址——有更新就用更新的，没有就沿用旧地址。
//!
//! 本文件锁死：
//! - 正例：发现结果给出新地址 → 用新地址；发现结果整表替换（旧主机消失）；
//! - 反例：发现结果里**没有**该主机（主机下线）→ 沿用旧地址继续退避重试；
//! - 反例：发现结果里是**别的**主机 → 不得串台（张冠李戴）；
//! - 反例：端到端——主机换端口后客户端自动重连到新地址（修复前会一直连旧地址）。

use crate::runtime::*;

use hermitix_core::DeviceInfo;
use std::collections::HashMap;
use std::time::Duration;

/// 构造发现缓存条目（主机名 → 地址/端口）。
fn cache_with(entries: &[(&str, &str, u16)]) -> HashMap<String, (String, u16)> {
    entries
        .iter()
        .map(|(name, addr, port)| (name.to_string(), (addr.to_string(), *port)))
        .collect()
}

/// 正例：发现结果里有该主机的最新地址 → 用新地址（IP/端口变化后自动找回）。
#[test]
fn resolve_client_target_prefers_discovered_address() {
    let map = cache_with(&[("主机A", "192.168.1.77", 48011)]);
    assert_eq!(
        resolve_client_target("主机A", "192.168.1.9:48010", &map),
        "192.168.1.77:48011",
        "主机换 IP/端口后必须按发现结果连新地址"
    );
}

/// 反例：发现结果里**没有**该主机（它下线了）→ 沿用旧地址继续退避重试，
/// 不得因为缺数据而放弃或乱连。
#[test]
fn resolve_client_target_falls_back_when_host_not_discovered() {
    let map = cache_with(&[("主机B", "192.168.1.88", 48010)]);
    assert_eq!(
        resolve_client_target("主机A", "192.168.1.9:48010", &map),
        "192.168.1.9:48010",
        "目标主机不在发现列表里时应沿用当前地址"
    );
}

/// 反例：发现结果里是**别的**主机 → 不得串台（不得把 B 的地址用到 A 上）。
#[test]
fn resolve_client_target_ignores_other_hosts() {
    let map = cache_with(&[("主机B", "192.168.1.88", 48010)]);
    assert_eq!(
        resolve_client_target("主机A", "192.168.1.9:48010", &map),
        "192.168.1.9:48010",
        "别的设备的地址不得被当成本机目标"
    );
}

/// 反例：地址为空串 → 视为无发现结果（不得连到空地址）。
#[test]
fn resolve_client_target_ignores_empty_address() {
    let map = cache_with(&[("主机A", "", 48010)]);
    assert_eq!(
        resolve_client_target("主机A", "192.168.1.9:48010", &map),
        "192.168.1.9:48010",
        "空地址不得成为连接目标"
    );
}

/// 正例：发现端口为 0（未知）→ 回落**协议默认端口**（与握手端口口径一致）。
///
/// **不能硬编码 48010**：`session_peer_port(0)` → `bind_port()` 会优先读
/// 进程级测试钩子 `HT_TEST_PORT`——并行全量跑时别的用例会把它改成随机端口，
/// 硬编码常量的断言会间歇失败（本轮踩过：left=55688 / right=48010）。
/// 这里断言的是**口径**（回落默认，而不是 0），具体端口随进程环境而变。
#[test]
fn resolve_client_target_uses_default_port_for_zero_discovered_port() {
    let map = cache_with(&[("主机A", "192.168.1.77", 0)]);
    let target = resolve_client_target("主机A", "192.168.1.9:48010", &map);
    let expected = format!("192.168.1.77:{}", session_peer_port(0));
    assert_eq!(target, expected, "发现端口未知时应回落协议默认端口");
    assert!(
        !target.ends_with(":0"),
        "发现端口未知时不得落到 0 端口（那是无效目标）"
    );
}

/// 正例：发布新列表会**整表替换**——下线主机从缓存里消失（重连回落到旧地址）。
#[test]
fn publish_discovered_hosts_replaces_the_whole_table() {
    let rt = Runtime::new();
    let mk = |name: &str, port: u16| DeviceInfo {
        id: name.into(),
        name: name.into(),
        addr: "127.0.0.1".into(),
        port,
        caps: String::new(),
        last_seen: 0,
    };
    rt.publish_discovered_hosts(&[mk("主机A", 48010), mk("主机B", 48010)]);
    assert_ne!(
        client_target_from_cache(&rt.discovered_hosts, "主机A", "旧:1"),
        "旧:1",
        "已发布的主机应能解析到新地址"
    );
    // 第二轮：主机A 下线（列表里只剩 B）→ A 的条目必须消失。
    rt.publish_discovered_hosts(&[mk("主机B", 48010)]);
    assert_eq!(
        client_target_from_cache(&rt.discovered_hosts, "主机A", "旧:1"),
        "旧:1",
        "下线主机不得留在缓存里（重连应回落到当前地址继续退避）"
    );
}

/// 取一个**测试专用端口**（非临时端口段，进程内递增不重复）。
///
/// 为什么不用 `bind(:0)`：那个端口来自 OS 临时端口池（Windows 49152+），
/// 随时可能被别的套接字发出去——本轮第一版就是这么写的，并行全量跑时
/// 间歇失败（项目既有教训：端口 TOCTOU）。固定段 + 进程内计数器 = 确定且不撞池。
#[cfg(windows)]
fn pick_test_port() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(45100);
    NEXT.fetch_add(1, Ordering::Relaxed) as u16
}

/// 端到端（R-8 的核心证据）：主机换端口后，客户端**自动**重连到新地址。
///
/// 修复前：客户端只会死磕旧端口 → 永远连不上 → 本用例超时失败。
#[cfg(windows)]
#[test]
fn runtime_client_reconnects_to_host_after_address_change() {
    use super::tests_b::{
        generate_identity_bytes, next_ui_frame, next_ui_pin, read_identity_bytes,
        use_free_test_port, wait_for_mutual_entries, wait_for_phase, write_identity_bytes,
    };
    use super::tests_iso::TestHome;

    let _home = TestHome::new();
    let (_port_guard, port_a) = use_free_test_port();
    // 主机换到**新端口**（旧端口随主机下线而彻底失效 → 老地址必然连不上，
    // 这正是「客户端只重试缓存地址」缺陷的现场症状：ICMP 10054 无限重试）。
    //
    // **端口怎么取**：不用「bind(:0) → 释放 → 主机再绑」——那个窗口里端口可能
    // 被别的并行测试抢走（项目既有教训：端口 TOCTOU），也不从临时端口段
    // （Windows 49152+）取——OS 随时可能把它当临时端口发出去。这里从
    // **非临时端口段**按进程内计数器递增取号，同进程内不重复、跨进程靠段位错开。
    let port_b = pick_test_port();
    let ip = "127.0.0.1";

    let mk_device = |name: &str, addr: &str, port: u16| DeviceInfo {
        id: name.into(),
        name: name.into(),
        addr: addr.into(),
        port,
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

    // 第一台主机（旧端口）。
    let (host_tx, host_rx) = async_channel::unbounded();
    let mut host = Runtime::new();
    host.start_host(
        host_tx,
        mk_device("r8-host", ip, port_a),
        settings.clone(),
        "135790",
        false,
    )
    .unwrap();
    let _ = next_ui_pin(
        &host_rx,
        "第一台主机 Pin（等待端口就绪）",
        Duration::from_secs(15),
        &mut Vec::new(),
    );
    let host_identity = read_identity_bytes();
    let client_identity = generate_identity_bytes();
    write_identity_bytes(&client_identity);

    // 客户端连上（host_port=0 → 协议默认端口 = 测试端口 port_a）。
    let (client_tx, client_rx) = async_channel::unbounded();
    let mut client = Runtime::new();
    client
        .start_client(
            client_tx,
            "127.0.0.1",
            0,
            "r8-host",
            "135790",
            false,
            "r8-client",
            8,
        )
        .unwrap();
    let _ = next_ui_frame(
        &client_rx,
        "第一段会话首帧",
        Duration::from_secs(45),
        None,
        &mut Vec::new(),
    );
    wait_for_mutual_entries(2, Duration::from_secs(10));

    // 主机下线（同身份在**新端口**重启 = 模拟主机换了 IP/端口）。
    host.stop();
    write_identity_bytes(&host_identity);
    let (host2_tx, host2_rx) = async_channel::unbounded();
    let mut host2 = Runtime::new();
    host2
        .start_host(
            host2_tx,
            mk_device("r8-host", ip, port_b),
            settings,
            "246802",
            false,
        )
        .unwrap();
    let _ = next_ui_pin(
        &host2_rx,
        "第二台主机 Pin（等待新端口就绪）",
        Duration::from_secs(15),
        &mut Vec::new(),
    );

    // R-8 关键动作：UI 把最新的发现结果发布给运行时（真实环境由 mDNS 轮询驱动）。
    // 主机换了端口 → 客户端应改连新端口。
    client.publish_discovered_hosts(&[mk_device("r8-host", ip, port_b)]);

    // 先等「重连阶段」：等待期间第一段会话积压的**旧帧**会被消费掉——
    // 否则下面取到的「首帧」可能只是断线前的尾巴，测试就成了假绿
    // （本轮第一次写这用例时正是这样：拆掉修复它仍然通过 → 用例没有牙齿）。
    let mut phases = Vec::new();
    let reconnecting = wait_for_phase(
        &client_rx,
        "自动重连阶段",
        Duration::from_secs(45),
        &mut phases,
        |p| matches!(p, Phase::Reconnecting { .. }),
    );
    assert!(reconnecting, "未观察到自动重连阶段，阶段序列：{phases:?}");

    // 客户端必须自动重连到**新端口**并恢复画面（修复前只会死磕旧端口）。
    let (_, _, rw, rh) = next_ui_frame(
        &client_rx,
        "换端口后的自动重连首帧",
        Duration::from_secs(60),
        None,
        &mut phases,
    );
    eprintln!("R-8：主机换端口后客户端自动重连成功，恢复 {rw}x{rh} 画面");

    client.stop();
    host2.stop();
}
