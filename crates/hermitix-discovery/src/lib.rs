//! 局域网设备自动发现（用户核心需求）。
//! Host 注册 `_hermitix-host._tcp.local.` 服务并广播；Client 浏览并自动列出可连接设备。
//! 对齐设计裁决：服务类型 `_hermitix-host._tcp.local`，TXT 携带 id/ver/role/caps。

use flume::Receiver;
use hermitix_core::{DeviceInfo, HermitixError, Result, SERVICE_TYPE};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 构造 mDNS 服务信息（启动与端口更新共用，确保属性一致）。
fn build_service_info(device: &DeviceInfo) -> Result<ServiceInfo> {
    let mut props: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    props.insert("id".into(), device.id.clone());
    props.insert("ver".into(), "1".into());
    props.insert("role".into(), "host".into());
    props.insert("caps".into(), device.caps.clone());

    let ip = device.addr.clone();
    ServiceInfo::new(
        SERVICE_TYPE,
        &device.name,
        &format!("{}.local.", device.name),
        ip,
        device.port,
        props,
    )
    .map_err(|e| HermitixError::Discovery(format!("构造服务信息失败: {e}")))
}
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

        let instance = build_service_info(&device)?;
        daemon
            .register(instance)
            .map_err(|e| HermitixError::Discovery(format!("注册服务失败: {e}")))?;
        tracing::info!(name = %device.name, port = device.port, "Host 服务已广播");
        Ok(Self { daemon, device })
    }

    /// 端口退避后重新宣告（R6 免重配对的关键）。
    ///
    /// ## 为什么必须有这个方法
    ///
    /// `start()` 用宣告端口注册 mDNS，之后端口就固定在记录里。而监听端口
    /// 在自动模式下**可能退避**（`portpick::bind_udp_port` 返回的
    /// `actual_port != preferred`）——此时若广播仍宣告旧端口，客户端会连到
    /// 无人监听的端口，互信设备也要重新配对，R6 直接失效。
    ///
    /// `mdns_sd::ServiceDaemon::register` 按 fullname 覆盖，因此用同一服务名
    /// 重新注册即可把新端口告知全网。端口未变化时调用是 no-op。
    pub fn update_port(&mut self, port: u16) -> Result<()> {
        if self.device.port == port {
            return Ok(());
        }
        let new_port = port;
        let instance = build_service_info(&DeviceInfo {
            port: new_port,
            ..self.device.clone()
        })?;
        self.daemon
            .register(instance)
            .map_err(|e| HermitixError::Discovery(format!("重新宣告端口失败: {e}")))?;
        let old = self.device.port;
        self.device.port = new_port;
        tracing::warn!(
            name = %self.device.name,
            old_port = old,
            new_port = new_port,
            "监听端口已退避，已重新广播新端口"
        );
        Ok(())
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

    /// 重发浏览查询（v0.5.3 修复：断开重连时对端列表空白）。
    ///
    /// 背景（mdns-sd 0.22 标准语义，用户实机实证）：监听流只在
    /// 「实例出现/记录变化」时推 `ServiceResolved`——对端主机的
    /// PTR/SRV/TXT 记录恒定不变，首次解析后监听流即静默（A 记录的
    /// 80%-TTL 缓存刷新不通知监听器）。而本机 30s 摘除超时远短于
    /// PTR 记录 75min 的缓存寿命——活主机在首次解析 30 秒后被判死，
    /// 列表空白（v0.5.2 实机：主机在线、有应答，但列表暂空）。
    ///
    /// 做法（全部走 mdns-sd 公开 API，零自造报文）：`stop_browse` 会
    /// 连带清空该服务类型的本地缓存，再 `browse()` 即是一次**全新的
    /// 网络查询**（`query_cache_for_service` 无缓存可读）：
    /// - 活对端应答 → `ServiceResolved` → `last_seen` 刷新，列表常亮；
    /// - 已离线对端无应答 → 无事件 → 30s 超时窗口内被正常回收
    ///   （缓存不能替死对端续命，因为缓存已被 stop_browse 清掉）。
    pub fn requery(&mut self) {
        let _ = self.daemon.stop_browse(SERVICE_TYPE);
        // 旧通道已无订阅者消费：排空丢弃（SearchStopped 等残留事件）。
        while self.rx.try_recv().is_ok() {}
        match self.daemon.browse(SERVICE_TYPE) {
            Ok(rx) => self.rx = rx,
            Err(e) => {
                // 订阅失败：保留下次轮询再试（requery 幂等，失败安全）。
                tracing::debug!("重发浏览查询失败（下轮重试）: {e}");
            }
        }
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
/// 双判据，命中任一即剔除：
/// ① id 与本机当前广播 id 相同（Advertiser 注册的 DeviceInfo.id，对端（含
///    本机）解析时经 TXT "id" 原样带回）；
/// ② 条目 addr 落在本机地址集合内——物理层判据，与 id 无关。本机广播 id
///    含进程 pid（每次启动都变），应用重启后 discoverer 缓存/局域网里的
///    旧 pid 残留条目用 ① 匹配不到（v0.5.1 实机回归：重启后本机又出现在
///    列表）；按地址剔除对历史条目恒定成立。
/// `self_id` 为 None（未开启广播）时仅按地址过滤。
pub fn filter_self(
    devices: Vec<DeviceInfo>,
    self_id: Option<&str>,
    self_addrs: &[std::net::Ipv4Addr],
) -> Vec<DeviceInfo> {
    devices
        .into_iter()
        .filter(|d| {
            let id_hit = self_id.is_some_and(|sid| d.id == sid);
            let addr_hit = d
                .addr
                .parse::<std::net::IpAddr>()
                .ok()
                .and_then(|ip| match ip {
                    std::net::IpAddr::V4(v) => Some(v),
                    std::net::IpAddr::V6(_) => None,
                })
                .is_some_and(|v| self_addrs.contains(&v));
            !(id_hit || addr_hit)
        })
        .collect()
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
        let self_addrs = ["192.168.1.5".parse::<std::net::Ipv4Addr>().unwrap()];
        let filtered = filter_self(devices, Some("host-1234"), &self_addrs);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "对端主机");
        // 未开启广播：仅按地址过滤（id 判据缺位，地址判据兜底）。
        let devices = vec![DeviceInfo {
            id: "host-1234".into(),
            name: "本机".into(),
            addr: "192.168.1.5".into(),
            port: 48010,
            caps: "role=host".into(),
            last_seen: 0,
        }];
        assert_eq!(filter_self(devices, None, &self_addrs).len(), 0);
    }

    /// v0.5.2 回归修复：本机广播 id 含 pid（每次启动都变），应用重启后
    /// discoverer 缓存/局域网里旧 pid 的本机残留条目按当前 id 匹配不到，
    /// 曾漏进列表（用户实机反馈「过滤掉本机又出现了」）。地址判据对历史
    /// 条目恒定成立：旧 id + 本机地址 → 剔除；对端 id + 对端地址 → 保留。
    #[test]
    fn filter_self_drops_stale_self_entries_by_addr() {
        let devices = vec![
            DeviceInfo {
                id: "host-9999".into(), // 重启前的旧 pid 广播 id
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
        let self_addrs = [
            "192.168.1.5".parse::<std::net::Ipv4Addr>().unwrap(),
            std::net::Ipv4Addr::LOCALHOST,
        ];
        // 当前广播 id 已换代（host-1234），旧 id 条目仍须按地址剔除。
        let filtered = filter_self(devices, Some("host-1234"), &self_addrs);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "对端主机");
        // 回环地址同样判本机。
        let loopback = vec![DeviceInfo {
            id: "host-7777".into(),
            name: "本机".into(),
            addr: "127.0.0.1".into(),
            port: 48010,
            caps: "role=host".into(),
            last_seen: 0,
        }];
        assert_eq!(
            filter_self(loopback, Some("host-1234"), &self_addrs).len(),
            0
        );
    }

    /// 测试用设备夹具：不依赖真实网卡与 mDNS 网络。
    fn device_fixture(port: u16) -> DeviceInfo {
        DeviceInfo {
            id: "unit-test-id".into(),
            name: "unit-test-host".into(),
            addr: "127.0.0.1".into(),
            port,
            caps: "host".into(),
            last_seen: 0,
        }
    }
    #[test]
    fn update_port_noop_when_same() {
        // 端口未变化必须是 no-op——否则每次会话续期都触发无谓的重注册。
        let mut adv = Advertiser {
            daemon: ServiceDaemon::new().expect("daemon"),
            device: device_fixture(48010),
        };
        let before = adv.device().port;
        adv.update_port(48010).expect("same port should be ok");
        assert_eq!(adv.device().port, before);
    }

    #[test]
    fn update_port_changes_advertised_port() {
        // 端口退避后被广播的端口必须更新——否则客户端连到死端口。
        let mut adv = Advertiser {
            daemon: ServiceDaemon::new().expect("daemon"),
            device: device_fixture(48010),
        };
        adv.update_port(48123).expect("update should succeed");
        assert_eq!(adv.device().port, 48123, "被广播端口必须跟随实际监听端口");
    }
}
