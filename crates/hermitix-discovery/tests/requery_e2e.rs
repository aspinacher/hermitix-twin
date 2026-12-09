//! requery 修复的跨进程端到端验证（v0.5.3）。
//!
//! 根因（用户报障「断开连接后看不到设备、登录不能用」）：mdns-sd 监听流
//! 只在「实例出现/PTR-SRV-TXT 记录变化」时推 `ServiceResolved`——对端
//! 主机记录恒定不变，首次解析后监听流静默；而本机 `DEVICE_TIMEOUT_MS`
//! 30s 摘除超时远短于 mDNS 刷新周期 → 活主机 30 秒后被判死 → 列表空白、
//! 无可选连接目标。
//!
//! 修复：requery = `stop_browse`（连带清空服务类型缓存）+ 再 `browse`
//! （全新网络查询：查询不再携带已知应答 → 活对端必然重新应答 →
//! `last_seen` 刷新；离线对端无应答、缓存已被清空无法续命）。
//!
//! 对端必须是**独立进程**（examples/peer_advertiser.rs）：同进程双 daemon
//! 在 Windows 上互不相通（SO_REUSEADDR 语义，实证），而应用真实运行
//! 链路（两台机器两个进程）本就是跨进程的。

use hermitix_discovery::Discoverer;
use std::process::{Child, Command};
use std::time::Duration;

/// 对端子进程守卫：测试结束时确保杀掉（无 goodbye 的硬杀也是 test_offline
/// 需要的语义：模拟猝死下线）。
struct PeerGuard(Child);
impl Drop for PeerGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_peer(name: &str, secs: u64) -> PeerGuard {
    let child = Command::new(env!("CARGO_BIN_EXE_peer_advertiser"))
        .arg(name)
        .arg(secs.to_string())
        .spawn()
        .expect("拉起对端广播进程失败");
    PeerGuard(child)
}

fn wait_until(mut pred: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if pred() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// 取指定实例名的 last_seen（在线）——跨进程测试里列表还含局域网其他
/// 主机，必须按名过滤。
fn seen_of(discoverer: &mut Discoverer, name: &str) -> Option<u64> {
    discoverer
        .poll()
        .expect("轮询失败")
        .into_iter()
        .find(|d| d.name == name)
        .map(|d| d.last_seen)
}

/// 活对端：requery 后必须重新应答，last_seen 被刷新（列表常亮的直接保证）。
#[test]
fn requery_refreshes_last_seen_of_live_peer() {
    let _peer = spawn_peer("requery-live", 120);
    let mut discoverer = Discoverer::start().expect("启动测试发现器失败");
    assert!(
        wait_until(|| seen_of(&mut discoverer, "requery-live").is_some()),
        "应解析到跨进程广播中的对端"
    );
    let seen_at = seen_of(&mut discoverer, "requery-live").expect("有条目");
    std::thread::sleep(Duration::from_millis(50));

    discoverer.requery();

    assert!(
        wait_until(|| seen_of(&mut discoverer, "requery-live")
            .map(|t| t > seen_at)
            .unwrap_or(false)),
        "重发查询后在线对端的 last_seen 应被刷新"
    );
}

/// 猝死对端（硬杀、无 goodbye）：requery 不能从缓存里把它复活——
/// stop_browse 清缓存是修复不可拆分的半边。
#[test]
fn requery_does_not_resurrect_offline_peer_from_cache() {
    let mut peer = spawn_peer("requery-gone", 120);
    let mut discoverer = Discoverer::start().expect("启动测试发现器失败");
    assert!(
        wait_until(|| seen_of(&mut discoverer, "requery-gone").is_some()),
        "应解析到跨进程广播中的对端"
    );
    let seen_at = seen_of(&mut discoverer, "requery-gone").expect("有条目");

    // 猝死：TerminateProcess，对端 daemon 的 goodbye 来不及发。
    peer.0.kill().expect("杀掉对端进程失败");
    let _ = peer.0.wait(); // 立即回收，避免僵尸进程

    std::thread::sleep(Duration::from_millis(300));
    discoverer.requery();
    std::thread::sleep(Duration::from_millis(1000));
    let _ = discoverer.poll().expect("轮询失败");

    let refreshed = seen_of(&mut discoverer, "requery-gone")
        .map(|t| t > seen_at)
        .unwrap_or(false);
    assert!(!refreshed, "已离线对端不应被缓存重放获得新的 last_seen");
}
