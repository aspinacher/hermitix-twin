//! 主机侧**单一读者调度**的路由表与收包泵（缺陷 D-01 修复 · 步骤 S1.1）。
//!
//! ## 为什么要有这两个东西
//!
//! 主机原来只有**一个 socket**，却有多个读者：握手（`accept`）与会话输入线程
//!
//! 本模块提供 S1 的两块地基：
//!
//!
//! ## 落地顺序
//!

use crate::trf;
use hermitix_core::Result;
use hermitix_session::PacketSource;
use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(crate) const PENDING_LIMIT: usize = 64;

pub(crate) const SESSION_QUEUE_LIMIT: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoutedPacket {
    pub(crate) from: SocketAddr,
    pub(crate) payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DispatchOutcome {
    Session,
    Pending,
    SessionFull,
    PendingOverflow,
}

/// 主机侧按源地址路由的数据包表。
///
#[derive(Debug, Default)]
pub(crate) struct SessionRouter {
    inner: Mutex<RouterInner>,
    dropped_session_packets: AtomicU64,
    dropped_pending_packets: AtomicU64,
}

#[derive(Debug, Default)]
struct RouterInner {
    sessions: HashMap<SocketAddr, SyncSender<Vec<u8>>>,
    pending: VecDeque<RoutedPacket>,
}

impl SessionRouter {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn register(&self, peer: SocketAddr, tx: SyncSender<Vec<u8>>) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.sessions.insert(peer, tx);
    }

    pub(crate) fn unregister(&self, peer: SocketAddr) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.sessions.remove(&peer).is_some()
    }

    pub(crate) fn session_count(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.sessions.len()
    }

    pub(crate) fn pending_len(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending.len()
    }

    pub(crate) fn dropped_packets(&self) -> u64 {
        self.dropped_session_packets.load(Ordering::Relaxed)
            + self.dropped_pending_packets.load(Ordering::Relaxed)
    }

    pub(crate) fn dispatch(&self, from: SocketAddr, payload: Vec<u8>) -> DispatchOutcome {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = guard.sessions.get(&from) {
            return match tx.try_send(payload) {
                Ok(()) => DispatchOutcome::Session,
                Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                    self.dropped_session_packets.fetch_add(1, Ordering::Relaxed);
                    DispatchOutcome::SessionFull
                }
            };
        }
        if guard.pending.len() >= PENDING_LIMIT {
            guard.pending.pop_front();
            self.dropped_pending_packets.fetch_add(1, Ordering::Relaxed);
            guard.pending.push_back(RoutedPacket { from, payload });
            return DispatchOutcome::PendingOverflow;
        }
        guard.pending.push_back(RoutedPacket { from, payload });
        DispatchOutcome::Pending
    }

    pub(crate) fn take_pending_for(&self, peer: SocketAddr) -> Option<Vec<u8>>
    where
        Self: Sized,
    {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let pos = guard.pending.iter().position(|p| p.from == peer)?;
        guard.pending.remove(pos).map(|p| p.payload)
    }

    pub(crate) fn take_pending_any(&self) -> Option<RoutedPacket> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending.pop_front()
    }

    pub(crate) fn drain_pending_for(&self, peer: SocketAddr) -> Vec<Vec<u8>> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut drained = Vec::new();
        let mut rest = VecDeque::new();
        while let Some(pkt) = guard.pending.pop_front() {
            if pkt.from == peer {
                drained.push(pkt.payload);
            } else {
                rest.push_back(pkt);
            }
        }
        guard.pending = rest;
        drained
    }

    pub(crate) fn clear_pending_for(&self, peer: SocketAddr) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.pending.len();
        guard.pending.retain(|p| p.from != peer);
        before - guard.pending.len()
    }
}

pub(crate) fn is_transient_udp_error(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::HostUnreachable
            | std::io::ErrorKind::NetworkUnreachable
            | std::io::ErrorKind::NetworkDown
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::TimedOut
    )
}

#[derive(Debug)]
pub(crate) struct HostPacketPump {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl HostPacketPump {
    pub(crate) fn start(socket: Arc<UdpSocket>, router: Arc<SessionRouter>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let handle = std::thread::Builder::new()
            .name("host-packet-pump".into())
            .spawn(move || pump_loop(socket, router, stop_thread))
            .expect("启动收包泵失败");
        Self {
            stop,
            handle: Some(handle),
        }
    }

    pub(crate) fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for HostPacketPump {
    fn drop(&mut self) {
        self.stop();
    }
}

fn pump_loop(socket: Arc<UdpSocket>, router: Arc<SessionRouter>, stop: Arc<AtomicBool>) {
    let _ = socket.set_read_timeout(Some(Duration::from_millis(200)));
    pump_supervise(move |buf: &mut [u8]| socket.recv_from(buf), &router, &stop);
}

fn pump_supervise<F>(mut read: F, router: &SessionRouter, stop: &AtomicBool)
where
    F: FnMut(&mut [u8]) -> std::io::Result<(usize, SocketAddr)>,
{
    let mut attempt: u32 = 0;
    while !stop.load(Ordering::Relaxed) {
        let outcome = pump_read_loop(&mut read, router, stop);
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let backoff = pump_backoff(attempt);
        tracing::error!(
            "收包泵读循环退出（已自恢复重启 ✓）：{outcome:?} —— {} ms 后重启 ✓",
            backoff.as_millis()
        );
        std::thread::sleep(backoff);
        attempt = attempt.saturating_add(1);
    }
}

pub(crate) fn pump_backoff(attempt: u32) -> Duration {
    let base = 100u64.saturating_mul(1u64 << attempt.min(5));
    Duration::from_millis(base.min(2_000))
}

fn pump_read_loop<F>(read: &mut F, router: &SessionRouter, stop: &AtomicBool) -> Option<String>
where
    F: FnMut(&mut [u8]) -> std::io::Result<(usize, SocketAddr)>,
{
    let mut buf = vec![0u8; 8192];
    loop {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        match read(&mut buf) {
            Ok((n, from)) => {
                router.dispatch(from, buf[..n].to_vec());
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(e) => {
                // Windows：向**已关闭端口**发包后，ICMP 端口不可达会在**下一次**
                if is_transient_udp_error(&e) {
                    continue;
                }
                return Some(e.to_string());
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct RouterSource {
    router: Arc<SessionRouter>,
    socket: Arc<UdpSocket>,
    wait_limit: Duration,
}

impl RouterSource {
    pub(crate) fn new(router: Arc<SessionRouter>, socket: Arc<UdpSocket>) -> Self {
        Self {
            router,
            socket,
            wait_limit: Duration::from_millis(200),
        }
    }
}

impl PacketSource for RouterSource {
    fn recv(&mut self) -> Result<(Vec<u8>, SocketAddr)> {
        let deadline = std::time::Instant::now() + self.wait_limit;
        loop {
            if let Some(pkt) = self.router.take_pending_any() {
                return Ok((pkt.payload, pkt.from));
            }
            if std::time::Instant::now() >= deadline {
                return Err(hermitix_core::HermitixError::Network(
                    "等待握手包超时（主机正在处理其他会话或暂无新客户端）".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn recv_from_peer(&mut self, peer: SocketAddr) -> Result<(Vec<u8>, SocketAddr)> {
        let deadline = std::time::Instant::now() + self.wait_limit;
        loop {
            if let Some(payload) = self.router.take_pending_for(peer) {
                return Ok((payload, peer));
            }
            if std::time::Instant::now() >= deadline {
                return Err(hermitix_core::HermitixError::Network(
                    "等待握手包超时（对端未在时限内回应）".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn set_wait_limit(&mut self, limit: Duration) {
        self.wait_limit = limit;
    }

    fn send(&self, data: &[u8], to: SocketAddr) -> Result<usize> {
        self.socket.send_to(data, to).map_err(|e| {
            hermitix_core::HermitixError::Network(trf!(
                "ru.handshake_send_fail",
                &[("e", &e.to_string())]
            ))
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_udp_errors_are_not_fatal() {
        for kind in [
            std::io::ErrorKind::ConnectionReset,
            std::io::ErrorKind::ConnectionRefused,
            std::io::ErrorKind::HostUnreachable,
            std::io::ErrorKind::NetworkUnreachable,
            std::io::ErrorKind::Interrupted,
            std::io::ErrorKind::WouldBlock,
            std::io::ErrorKind::TimedOut,
        ] {
            let err = std::io::Error::from(kind);
            assert!(
                is_transient_udp_error(&err),
                "{kind:?} 属按报文级瞬态错误 ✓ → 收包泵必须继续读 ✓"
            );
        }
    }

    #[test]
    fn non_transient_udp_errors_stay_fatal() {
        for kind in [
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::InvalidInput,
            std::io::ErrorKind::InvalidData,
        ] {
            let err = std::io::Error::from(kind);
            assert!(
                !is_transient_udp_error(&err),
                "{kind:?} 非按报文级 ✓ → 必须终止 ✓"
            );
        }
    }

    #[test]
    fn pump_restarts_after_fatal_read_error() {
        let router = Arc::new(SessionRouter::new());
        let stop = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicU64::new(0));
        let calls_reader = calls.clone();
        let stop_reader = stop.clone();
        let router_reader = router.clone();
        let worker = std::thread::spawn(move || {
            pump_supervise(
                move |buf: &mut [u8]| {
                    let n = calls_reader.fetch_add(1, Ordering::Relaxed);
                    if n == 0 {
                        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
                    } else {
                        buf[..5].copy_from_slice(b"hello");
                        Ok((5, addr(1001)))
                    }
                },
                &router_reader,
                &stop_reader,
            );
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut got = false;
        while std::time::Instant::now() < deadline && !got {
            if let Some(pkt) = router.take_pending_any() {
                got = pkt.payload == b"hello";
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        stop.store(true, Ordering::Relaxed);
        let _ = worker.join();
        assert!(got, "致命错误后监督器必须重启读循环 ✓（D-02b 回归锁 ✓）");
    }
    #[test]
    fn pump_backoff_grows_and_caps() {
        assert_eq!(pump_backoff(0), Duration::from_millis(100));
        assert_eq!(pump_backoff(1), Duration::from_millis(200));
        assert_eq!(pump_backoff(2), Duration::from_millis(400));
        assert_eq!(
            pump_backoff(20),
            Duration::from_secs(2),
            "退避必须封顶 ✓（防错误风暴 ✓）"
        );
    }

    use std::sync::mpsc::{sync_channel, Receiver};

    fn addr(port: u16) -> SocketAddr {
        format!("127.0.0.1:{port}").parse().expect("地址解析失败")
    }

    #[test]
    fn dispatch_routes_by_source_address() {
        let router = SessionRouter::new();
        let (tx_a, _rx_a) = sync_channel(SESSION_QUEUE_LIMIT);
        router.register(addr(1001), tx_a);

        assert_eq!(
            router.dispatch(addr(1001), b"a-packet".to_vec()),
            DispatchOutcome::Session
        );
        assert_eq!(
            router.dispatch(addr(2002), b"b-hello".to_vec()),
            DispatchOutcome::Pending
        );
        assert_eq!(router.session_count(), 1);
        assert_eq!(router.pending_len(), 1);
    }

    #[test]
    fn two_peers_never_cross_talk() {
        let router = SessionRouter::new();
        let (tx_a, rx_a) = sync_channel(SESSION_QUEUE_LIMIT);
        let (tx_b, rx_b) = sync_channel(SESSION_QUEUE_LIMIT);
        router.register(addr(1001), tx_a);
        router.register(addr(1002), tx_b);

        router.dispatch(addr(1001), b"from-a".to_vec());
        router.dispatch(addr(1002), b"from-b".to_vec());
        router.dispatch(addr(1001), b"from-a-2".to_vec());

        assert_eq!(rx_a.recv().expect("A 应收到自己的包"), b"from-a".to_vec());
        assert_eq!(rx_a.recv().expect("A 应收到自己的包"), b"from-a-2".to_vec());
        assert_eq!(rx_b.recv().expect("B 应收到自己的包"), b"from-b".to_vec());
        assert!(rx_b.try_recv().is_err(), "B 不该收到 A 的包 ✓");
    }

    #[test]
    fn pending_can_be_taken_per_peer_in_order() {
        let router = SessionRouter::new();
        router.dispatch(addr(2002), b"hello-b".to_vec());
        router.dispatch(addr(1001), b"hello-a".to_vec());
        router.dispatch(addr(2002), b"verify-b".to_vec());

        assert_eq!(
            router.take_pending_for(addr(2002)),
            Some(b"hello-b".to_vec()),
            "应先取到该来源最早的包 ✓"
        );
        assert_eq!(
            router.take_pending_for(addr(2002)),
            Some(b"verify-b".to_vec()),
        );
        assert_eq!(
            router.take_pending_for(addr(2002)),
            None,
            "取空应返回 None ✓"
        );
        assert_eq!(router.pending_len(), 1, "A 的包仍未被取走 ✓");
    }

    #[test]
    fn pending_queue_is_bounded_and_drops_oldest() {
        let router = SessionRouter::new();
        for i in 0..(PENDING_LIMIT + 10) {
            router.dispatch(addr(3000 + (i % 100) as u16), vec![i as u8; 4]);
        }
        assert_eq!(router.pending_len(), PENDING_LIMIT, "待握手队列必须封顶 ✓");
        assert!(router.dropped_packets() >= 10, "溢出必须计数 ✓");
        assert_eq!(
            router.take_pending_any().expect("队列非空"),
            RoutedPacket {
                from: addr(3010),
                payload: vec![10u8; 4]
            },
            "溢出时应保留最新的包 ✓（旧的先丢 ✓）"
        );
    }

    #[test]
    fn full_session_queue_drops_without_blocking() {
        let router = SessionRouter::new();
        let (tx_a, _rx_a) = sync_channel(1);
        router.register(addr(1001), tx_a);

        assert_eq!(
            router.dispatch(addr(1001), b"first".to_vec()),
            DispatchOutcome::Session
        );
        assert_eq!(
            router.dispatch(addr(1001), b"second".to_vec()),
            DispatchOutcome::SessionFull,
            "队列满必须报满 ✓（不得阻塞 ✓）"
        );
        assert_eq!(router.dropped_packets(), 1, "丢弃必须计数 ✓");
    }

    #[test]
    fn unregister_stops_delivery_to_dead_session() {
        let router = SessionRouter::new();
        let (tx_a, rx_a) = sync_channel(SESSION_QUEUE_LIMIT);
        router.register(addr(1001), tx_a);
        assert!(router.unregister(addr(1001)), "注销应返回 true ✓");
        assert!(!router.unregister(addr(1001)), "重复注销应返回 false ✓");

        assert_eq!(
            router.dispatch(addr(1001), b"late".to_vec()),
            DispatchOutcome::Pending,
            "注销后该来源的包只能进待握手队列 ✓"
        );
        assert!(rx_a.try_recv().is_err(), "死会话不得再收到包 ✓");
    }

    #[test]
    fn pump_routes_real_packets_to_the_right_peer() {
        let host = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("绑定主机 socket 失败"));
        let host_port = host.local_addr().expect("取主机端口失败").port();
        let router = Arc::new(SessionRouter::new());
        let mut pump = HostPacketPump::start(host.clone(), router.clone());

        let client_a = UdpSocket::bind("127.0.0.1:0").expect("绑定 A 失败");
        let a_port = client_a.local_addr().expect("取 A 端口失败").port();
        let (tx_a2, rx_a2): (_, Receiver<Vec<u8>>) = sync_channel(SESSION_QUEUE_LIMIT);
        router.register(addr(a_port), tx_a2);
        client_a
            .send_to(b"hello-from-a", ("127.0.0.1", host_port))
            .expect("A 发送失败");

        let client_b = UdpSocket::bind("127.0.0.1:0").expect("绑定 B 失败");
        client_b
            .send_to(b"hello-from-b", ("127.0.0.1", host_port))
            .expect("B 发送失败");

        let got = rx_a2
            .recv_timeout(Duration::from_secs(5))
            .expect("A 的包应到达 ✓");
        assert_eq!(got, b"hello-from-a".to_vec(), "A 只能收到自己的包 ✓");

        let mut found_b = false;
        for _ in 0..50 {
            if let Some(p) = router.take_pending_any() {
                if p.payload == b"hello-from-b".to_vec() {
                    found_b = true;
                    break;
                }
            } else {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        assert!(found_b, "B 的包必须进待握手队列 ✓（不得被 A 吞掉 ✓）");

        pump.stop();
    }
    #[test]
    fn router_source_takes_pending_and_keeps_other_peers() {
        let router = Arc::new(SessionRouter::new());
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("绑定 socket 失败"));
        let mut src = RouterSource::new(router.clone(), socket.clone());
        router.dispatch(addr(1001), b"hello-a".to_vec());
        router.dispatch(addr(2002), b"hello-b".to_vec());

        let (payload, from) = src.recv().expect("应取到待握手包 ✓");
        assert_eq!(payload, b"hello-a".to_vec());
        assert_eq!(from, addr(1001));

        let (payload_b, from_b) = src.recv_from_peer(addr(2002)).expect("应取到 B 的包 ✓");
        assert_eq!(payload_b, b"hello-b".to_vec());
        assert_eq!(from_b, addr(2002));
    }

    #[test]
    fn router_source_times_out_when_nothing_pending() {
        let router = Arc::new(SessionRouter::new());
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("绑定 socket 失败"));
        let mut src = RouterSource::new(router, socket);
        src.set_wait_limit(Duration::from_millis(60));
        let err = src.recv().expect_err("无包时必须超时 ✓");
        assert!(
            err.to_string().contains("超时"),
            "错误文案须含「超时」: {err}"
        );
    }
    #[test]
    fn drain_pending_for_keeps_pre_registration_packets() {
        let router = SessionRouter::new();
        let (tx_a, rx_a) = sync_channel(SESSION_QUEUE_LIMIT);
        router.dispatch(addr(1001), b"early-1".to_vec());
        router.dispatch(addr(1001), b"early-2".to_vec());
        router.dispatch(addr(2002), b"other-peer".to_vec());

        router.register(addr(1001), tx_a.clone());
        let drained = router.drain_pending_for(addr(1001));
        for payload in &drained {
            tx_a.try_send(payload.clone()).expect("排空的包应入队 ✓");
        }
        assert_eq!(drained.len(), 2, "登记前的包必须排空 ✓");
        assert_eq!(drained[0], b"early-1".to_vec(), "排空须保序 ✓");
        assert_eq!(
            rx_a.recv().expect("A 应收到排空的包 ✓"),
            b"early-1".to_vec()
        );
        assert_eq!(
            rx_a.recv().expect("A 应收到排空的包 ✓"),
            b"early-2".to_vec()
        );
        assert_eq!(router.pending_len(), 1, "他源包必须留在待握手队列 ✓");
    }
}
