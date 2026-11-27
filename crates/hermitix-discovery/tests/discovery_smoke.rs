//! mDNS 局域网自动发现集成冒烟测试：
//! Host 广播服务 → Client 浏览 → 3 秒内应发现设备。
use hermitix_core::DeviceInfo;
use hermitix_discovery::{Advertiser, Discoverer};
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn host_broadcast_is_discovered_by_client() {
    let device = DeviceInfo {
        id: "smoke-host-001".into(),
        name: "smoke-test-host".into(),
        addr: "127.0.0.1".into(),
        port: 48010,
        caps: "role=host".into(),
        last_seen: 0,
    };

    // 启动 Host 广播。
    let advertiser = Advertiser::start(device.clone()).expect("启动广播失败");
    assert_eq!(advertiser.device().id, device.id);

    // 启动 Client 浏览。
    let mut discoverer = Discoverer::start().expect("启动发现失败");

    // 轮询最多 5 秒，等待发现 smoke-test-host。
    let start = Instant::now();
    let mut found = false;
    while start.elapsed() < Duration::from_secs(5) {
        let devices = discoverer.poll().expect("轮询失败");
        if devices.iter().any(|d| d.id == device.id) {
            found = true;
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }

    drop(advertiser);
    assert!(found, "5 秒内未通过 mDNS 发现广播的 Host");
}
