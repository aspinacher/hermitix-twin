//! 位于 `src/bin` 而非 examples：集成测试只能通过 `CARGO_BIN_EXE_<name>`
//! 解析 bin 目标（examples 不注入该变量）。
//!
//! 5353 socket；同一进程内的两个 daemon（广播方 + 发现方）在 Windows 上
//! 互收不到对方的组播流量（SO_REUSEADDR 语义，实证），因此 e2e 测试
//! 必须让「对端」以独立进程存在——与应用真实运行时完全同构
//!
//! 用法：`peer_advertiser <实例名> <存活秒数>`

use hermitix_core::DeviceInfo;
use hermitix_discovery::{local_ip, Advertiser};
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let name = args
        .get(1)
        .cloned()
        .expect("用法: peer_advertiser <实例名> <存活秒数>");
    let secs: u64 = args
        .get(2)
        .and_then(|s| s.parse().ok())
        .expect("用法: peer_advertiser <实例名> <存活秒数>");

    // 广播地址必须落在真实网卡上（与 start_host 同源）：mdns-sd 的应答/
    // 解析按接口地址过滤，未分配地址的广播不会被应答。
    let ip = local_ip()
        .expect("peer-advertiser: 未探测到局域网接口")
        .to_string();

    let peer = Advertiser::start(DeviceInfo {
        id: format!("host-{name}"),
        name: name.clone(),
        addr: ip.clone(),
        port: 48010,
        caps: "role=host".into(),
        last_seen: 0,
    })
    .expect("peer-advertiser: 对端广播启动失败");

    eprintln!("peer-advertiser: {name} 上线 {secs}s（{ip}:48010）");
    std::thread::sleep(Duration::from_secs(secs));
    drop(peer); // 下线（shutdown 内含 goodbye）
    eprintln!("peer-advertiser: {name} 下线");
}
