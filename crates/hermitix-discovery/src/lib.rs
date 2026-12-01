//! 局域网设备自动发现（用户核心需求）。
//! Host 注册 `_hermitix-host._tcp.local.` 服务并广播；Client 浏览并自动列出可连接设备。
//! 对齐设计裁决：服务类型 `_hermitix-host._tcp.local`，TXT 携带 id/ver/role/caps。

use flume::Receiver;
use hermitix_core::{DeviceInfo, HermitixError, Result, SERVICE_TYPE};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 广播器（Host 侧）：注册服务并持续宣告自己。
pub struct Advertiser {
    daemon: ServiceDaemon,
    device: DeviceInfo,
}

impl Advertiser {
    /// 创建并注册本_host 服务。
    pub fn start(device: DeviceInfo) -> Result<Self> {
        let daemon = ServiceDaemon::new()
            .map_err(|e| HermitixError::Discovery(format!("mDNS 服务（进程内）启动失败: {e}")))?;
        let mut props: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        props.insert("id".into(), device.id.clone());
        props.insert("ver".into(), "1".into());
        props.insert("role".into(), "host".into());
        props.insert("caps".into(), device.caps.clone());

        let ip = device.addr.clone();
        let instance = ServiceInfo::new(
            SERVICE_TYPE,
            &device.name,
            &format!("{}.local.", device.name),
            ip,
            device.port,
            props,
        )
        .map_err(|e| HermitixError::Discovery(format!("构造服务信息失败: {e}")))?;
        daemon
            .register(instance)
            .map_err(|e| HermitixError::Discovery(format!("注册服务失败: {e}")))?;
        tracing::info!(name = %device.name, port = device.port, "Host 服务已广播");
        Ok(Self { daemon, device })
    }

    /// 本机设备信息。
    pub fn device(&self) -> &DeviceInfo {
        &self.device
    }
}

impl Drop for Advertiser {
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}

/// 发现器（Client 侧）：浏览局域网内所有 Host。
pub struct Discoverer {
    daemon: ServiceDaemon,
    rx: Receiver<ServiceEvent>,
    devices: HashMap<String, DeviceInfo>,
}

impl Discoverer {
    /// 启动浏览。
    pub fn start() -> Result<Self> {
        let daemon = ServiceDaemon::new()
            .map_err(|e| HermitixError::Discovery(format!("mDNS 服务（进程内）启动失败: {e}")))?;
        let rx = daemon
            .browse(SERVICE_TYPE)
            .map_err(|e| HermitixError::Discovery(format!("浏览服务失败: {e}")))?;
        Ok(Self {
            daemon,
            rx,
            devices: HashMap::new(),
        })
    }

    /// 轮询处理发现事件，返回当前设备列表快照。
    pub fn poll(&mut self) -> Result<Vec<DeviceInfo>> {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                ServiceEvent::ServiceResolved(info) => {
                    let addr = info
                        .addresses
                        .iter()
                        .find(|ip| ip.is_ipv4())
                        .map(|ip| ip.to_ip_addr().to_string())
                        .unwrap_or_default();
                    if addr.is_empty() {
                        continue;
                    }
                    let id = info
                        .get_property_val_str("id")
                        .unwrap_or(&info.fullname)
                        .to_string();
                    let caps = info
                        .get_property_val_str("caps")
                        .unwrap_or("role=host")
                        .to_string();
                    let now = now_ms();
                    let entry = self
                        .devices
                        .entry(info.fullname.clone())
                        .or_insert_with(|| DeviceInfo {
                            id: id.clone(),
                            name: mdns_sd::instance_name_unescaped(&info.fullname),
                            addr: addr.clone(),
                            port: info.port,
                            caps,
                            last_seen: now,
                        });
                    entry.addr = addr;
                    entry.port = info.port;
                    entry.last_seen = now;
                    tracing::debug!(id = %id, addr = %entry.addr, "发现设备");
                }
                ServiceEvent::ServiceRemoved(fullname, _) => {
                    self.devices.remove(&fullname);
                    tracing::debug!(fullname = %fullname, "移除设备");
                }
                _ => {}
            }
        }
        self.reap_stale();
        let mut list: Vec<DeviceInfo> = self.devices.values().cloned().collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(list)
    }

    /// 摘除超时设备。
    fn reap_stale(&mut self) {
        self.reap_stale_at(now_ms());
    }

    fn reap_stale_at(&mut self, now: u64) {
        let timeout = hermitix_core::consts::DEVICE_TIMEOUT_MS;
        self.devices
            .retain(|_, d| now.saturating_sub(d.last_seen) < timeout);
    }
}

impl Drop for Discoverer {
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 获取本机局域网 IPv4（通过 UDP 连外部地址探测，不实际发包）。
pub fn local_ip() -> Option<std::net::Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(v) => Some(v),
        std::net::IpAddr::V6(_) => None,
    }
}

/// 过滤「本机自发现」条目：Host 开启共享后 mDNS 会把本机的广播也解析进
/// 对端列表（用户反馈：开机共享后「局域网内 1 台主机」列表里是自己）。
/// 判据 = 条目 id 与本机当前广播 id 相同（Advertiser 注册的 DeviceInfo.id，
/// 对端（含本机）解析时经 TXT "id" 原样带回，与地址枚举无关、可测）。
/// `self_id` 为 None（未开启广播）时原样返回。
pub fn filter_self(devices: Vec<DeviceInfo>, self_id: Option<&str>) -> Vec<DeviceInfo> {
    let Some(self_id) = self_id else {
        return devices;
    };
    devices.into_iter().filter(|d| d.id != self_id).collect()
}

/// 等待指定时长（供演示轮询使用）。
pub fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermitix_core::consts::DEVICE_TIMEOUT_MS;

    fn discoverer_with_events() -> (Discoverer, flume::Sender<ServiceEvent>) {
        let mut discoverer = Discoverer::start().expect("启动测试发现器失败");
        let (tx, rx) = flume::unbounded();
        discoverer.rx = rx;
        (discoverer, tx)
    }

    fn resolved_event(instance_name: &str, addr: &str, port: u16) -> ServiceEvent {
        let mut properties = HashMap::new();
        properties.insert("id".to_string(), format!("{instance_name}-id"));
        properties.insert("caps".to_string(), "role=host".to_string());
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            instance_name,
            &format!("{instance_name}.local."),
            addr,
            port,
            properties,
        )
        .expect("构造测试服务失败");
        ServiceEvent::ServiceResolved(Box::new(info.as_resolved_service()))
    }

    #[test]
    fn service_removed_removes_fullname_immediately() {
        let (mut discoverer, tx) = discoverer_with_events();
        let event = resolved_event("removal-test", "192.0.2.10", 48010);
        let fullname = match &event {
            ServiceEvent::ServiceResolved(info) => info.fullname.clone(),
            _ => unreachable!(),
        };

        tx.send(event).expect("发送 resolved 事件失败");
        assert_eq!(discoverer.poll().expect("轮询失败").len(), 1);

        tx.send(ServiceEvent::ServiceRemoved(
            fullname,
            SERVICE_TYPE.to_string(),
        ))
        .expect("发送 removed 事件失败");
        assert!(discoverer.poll().expect("轮询失败").is_empty());
    }

    #[test]
    fn service_resolved_updates_existing_device() {
        let (mut discoverer, tx) = discoverer_with_events();
        tx.send(resolved_event("update-test", "192.0.2.10", 48010))
            .expect("发送首次 resolved 事件失败");
        let first = discoverer.poll().expect("首次轮询失败").remove(0);

        tx.send(resolved_event("update-test", "192.0.2.11", 48011))
            .expect("发送更新 resolved 事件失败");
        let devices = discoverer.poll().expect("更新轮询失败");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, first.id);
        assert_eq!(devices[0].addr, "192.0.2.11");
        assert_eq!(devices[0].port, 48011);
        assert!(devices[0].last_seen >= first.last_seen);
    }

    #[test]
    fn resolved_device_is_retained_before_timeout() {
        let (mut discoverer, tx) = discoverer_with_events();
        tx.send(resolved_event("fresh-test", "192.0.2.10", 48010))
            .expect("发送 resolved 事件失败");
        let last_seen = discoverer.poll().expect("轮询失败")[0].last_seen;

        discoverer.reap_stale_at(last_seen + DEVICE_TIMEOUT_MS - 1);
        assert_eq!(discoverer.devices.len(), 1);
    }

    #[test]
    fn resolved_device_is_removed_at_timeout() {
        let (mut discoverer, tx) = discoverer_with_events();
        tx.send(resolved_event("stale-test", "192.0.2.10", 48010))
            .expect("发送 resolved 事件失败");
        let last_seen = discoverer.poll().expect("轮询失败")[0].last_seen;

        discoverer.reap_stale_at(last_seen + DEVICE_TIMEOUT_MS);
        assert!(discoverer.devices.is_empty());
    }

    #[test]
    fn device_timeout_defaults_to_thirty_seconds() {
        assert_eq!(DEVICE_TIMEOUT_MS, 30_000);
    }

    #[test]
    fn filter_self_drops_only_own_broadcast() {
        let devices = vec![
            DeviceInfo {
                id: "host-1234".into(),
                name: "本机".into(),
                addr: "192.168.1.5".into(),
                port: 48010,
                caps: "role=host".into(),
                last_seen: 0,
            },
            DeviceInfo {
                id: "host-5678".into(),
                name: "对端主机".into(),
                addr: "192.168.1.9".into(),
                port: 48010,
                caps: "role=host".into(),
                last_seen: 0,
            },
        ];
        let filtered = filter_self(devices, Some("host-1234"));
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "对端主机");
        // 未开启广播：不过滤（None 直通）。
        let devices = vec![DeviceInfo {
            id: "host-1234".into(),
            name: "本机".into(),
            addr: "192.168.1.5".into(),
            port: 48010,
            caps: "role=host".into(),
            last_seen: 0,
        }];
        assert_eq!(filter_self(devices, None).len(), 1);
    }
}
