//! 局域网设备自动发现（用户核心需求）。
//! Host 注册 `_hermitix-host._tcp.local.` 服务并广播；Client 浏览并自动列出可连接设备。
//! 对齐设计裁决：服务类型 `_hermitix-host._tcp.local`，TXT 携带 id/ver/role/caps。

use hermitix_core::{DeviceInfo, HermitixError, Result, SERVICE_TYPE};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use std::collections::HashMap;
use flume::Receiver;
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
        ).map_err(|e| HermitixError::Discovery(format!("构造服务信息失败: {e}")))?;
        daemon.register(instance)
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
        let rx = daemon.browse(SERVICE_TYPE)
            .map_err(|e| HermitixError::Discovery(format!("浏览服务失败: {e}")))?;
        Ok(Self { daemon, rx, devices: HashMap::new() })
    }

    /// 轮询处理发现事件，返回当前设备列表快照。
    pub fn poll(&mut self) -> Result<Vec<DeviceInfo>> {
        while let Ok(event) = self.rx.try_recv() {
            if let ServiceEvent::ServiceResolved(info) = event {
                let addr = info.addresses.iter()
                    .find(|ip| ip.is_ipv4())
                    .map(|ip| ip.to_ip_addr().to_string())
                    .unwrap_or_default();
                if addr.is_empty() {
                    continue;
                }
                let id = info.get_property_val_str("id")
                    .unwrap_or(&info.fullname).to_string();
                let caps = info.get_property_val_str("caps")
                    .unwrap_or("role=host").to_string();
                let now = now_ms();
                let entry = self.devices.entry(id.clone()).or_insert_with(|| DeviceInfo {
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
        }
        self.reap_stale();
        let mut list: Vec<DeviceInfo> = self.devices.values().cloned().collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(list)
    }

    /// 摘除超时设备。
    fn reap_stale(&mut self) {
        let now = now_ms();
        let timeout = hermitix_core::consts::DEVICE_TIMEOUT_MS;
        self.devices.retain(|_, d| now.saturating_sub(d.last_seen) < timeout);
    }
}

impl Drop for Discoverer {
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// 获取本机局域网 IPv4（通过 UDP 连外部地址探测，不实际发包）。
pub fn local_ip() -> Option<std::net::Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    match socket.local_addr().ok()?.ip() { std::net::IpAddr::V4(v) => Some(v), std::net::IpAddr::V6(_) => None }
}

/// 等待指定时长（供演示轮询使用）。
pub fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}
