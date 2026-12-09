//! 端口退避 → mDNS 重新广播的端到端验证（R6：互信设备免重配对）。
//!
//! ## 验证的情景
//!
//! 1. 主机宣告端口 X，但 X 被占用 → `portpick::bind_udp_port` 退避到 Y。
//! 2. 若 mDNS 仍宣告 X，客户端会连到无人监听的端口，已互信设备被迫重新配对。
//! 3. 因此必须调用 `Advertiser::update_port(Y)`，把新端口广播出去。
//!
//! 这些测试把该契约钉死。

use std::net::{IpAddr, Ipv4Addr, UdpSocket};

use hermitix_core::{DeviceInfo, PortMode};
use hermitix_discovery::Advertiser;
use hermitix_transport::portpick::bind_udp_port;

fn device(port: u16) -> DeviceInfo {
    DeviceInfo {
        id: "fallback-test".into(),
        name: "fallback-host".into(),
        addr: "127.0.0.1".into(),
        port,
        caps: "role=host".into(),
        last_seen: 0,
    }
}

#[test]
fn port_fallback_keeps_bound_socket_usable() {
    // 占用一个端口，让自动模式必须退避。
    // 注意：blocker 与 bind 必须用**同一地址**。Windows 上 127.0.0.1 与
    // 0.0.0.0 是不同的绑定目标，混用不会产生冲突（那样本断言会假失败）。
    let local = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
    let blocker = UdpSocket::bind((local, 0)).unwrap();
    let taken = blocker.local_addr().unwrap().port();

    let bound = bind_udp_port(local, taken, PortMode::Auto).unwrap();
    assert!(bound.fell_back, "首选被占必须退避");
    assert_ne!(bound.actual_port, taken);

    // socket 必须真的可用（这是 TOCTOU 修复的核心断言）。
    let addr = bound.socket.local_addr().unwrap();
    assert_eq!(addr.port(), bound.actual_port);
    assert_ne!(addr.port(), taken, "绝不能与被占用端口相同");
}

#[test]
fn advertiser_reports_actual_port_after_update() {
    // 退避发生后，广播器报告的端口必须变成实际端口。
    let mut adv = Advertiser::start(device(48010)).expect("启动广播");
    assert_eq!(adv.device().port, 48010, "初始宣告端口");

    // 模拟 runtime 里的重广播路径
    adv.update_port(48123).expect("更新端口");
    assert_eq!(
        adv.device().port,
        48123,
        "退避后必须广播新端口，否则客户端连死端口"
    );
}

#[test]
fn same_port_update_is_noop() {
    let mut adv = Advertiser::start(device(48010)).expect("启动广播");
    adv.update_port(48010).expect("同端口更新应成功");
    assert_eq!(adv.device().port, 48010);
}
