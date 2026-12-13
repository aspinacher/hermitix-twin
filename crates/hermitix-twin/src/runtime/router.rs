//! 主机侧**单一读者调度**的路由表与收包泵（缺陷 D-01 修复 · 步骤 S1.1）。
//!
//! ## 为什么要有这两个东西
//!
//! 主机原来只有**一个 socket**，却有多个读者：握手（`accept`）与会话输入线程
//! 各自 `recv_from` ✓。UDP 单 socket 多读者的语义是「谁先读到谁处理」✓ →
//! 会话 A 的输入线程会**抢读并丢弃**客户端 B 的握手包 ✓（`from != expected_peer`
//! 直接 `continue` ✓）→ B 的 HELLO 永远等不到 ACK ✓ → 表现为「配对失败」✓。
//!
//! 本模块提供 S1 的两块地基：
//!
//! 1. [`SessionRouter`]：按**源地址**把包分发给对应会话 ✓；未登记的地址进
//!    「待握手队列」✓（握手阶段取用 ✓），**有界** ✓（防未知来源灌爆内存 ✓）；
//! 2. [`HostPacketPump`]：**唯一**的 socket 读者线程 ✓ —— 收包后一律交给路由表 ✓，
//!    自己不做任何协议判定 ✓。
//!
//! ## 落地顺序
//!
//! - S1.1（本模块 ✓）：路由表 + 收包泵 + 正反例 ✓；
//! - S1.2：握手切到泵上（`hermitix-session` 的 `accept` 需支持「从队列取包」✓）；
//! - S2：会话线程改为消费**自己的队列** ✓（不再直接读 socket ✓）；
//! - S3：握手与推流解耦 ✓ → 放开 `tests_control_e2e` ✓。

use crate::{tr, trf}; // R-200 ✓
use hermitix_core::Result;
use hermitix_session::PacketSource;
use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 待握手队列上限（未知来源的包在此暂存 ✓）。
///
/// 为什么有界：任何人都能往主机端口发包 ✓ → 无界队列 = 一条内存耗尽路径 ✓。
pub(crate) const PENDING_LIMIT: usize = 64;

/// 单个会话的收包队列容量（满则丢该会话的包 ✓，**不阻塞**调度器 ✓）。
pub(crate) const SESSION_QUEUE_LIMIT: usize = 256;

/// 一个待处理的数据包（来源地址 + 载荷 ✓）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoutedPacket {
    pub(crate) from: SocketAddr,
    pub(crate) payload: Vec<u8>,
}

/// 分发结果（便于测试与统计 ✓）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DispatchOutcome {
    /// 交给了已登记会话 ✓。
    Session,
    /// 进入待握手队列 ✓。
    Pending,
    /// 会话队列已满 → **丢弃该包** ✓（不阻塞调度器 ✓）。
    SessionFull,
    /// 待握手队列已满 → **丢弃最旧的一个** ✓（保最新 ✓：旧包多半是垃圾 ✓）。
    PendingOverflow,
}

/// 主机侧按源地址路由的数据包表。
///
/// 线程安全：`Mutex` 保护内部表 ✓（调度器写 ✓ / 会话与握手线程读 ✓）。
#[derive(Debug, Default)]
pub(crate) struct SessionRouter {
    inner: Mutex<RouterInner>,
    /// 因会话队列满而丢弃的包计数（可观测 ✓）。
    dropped_session_packets: AtomicU64,
    /// 因待握手队列溢出而丢弃的包计数（可观测 ✓）。
    dropped_pending_packets: AtomicU64,
}

#[derive(Debug, Default)]
struct RouterInner {
    sessions: HashMap<SocketAddr, SyncSender<Vec<u8>>>,
    pending: VecDeque<RoutedPacket>,
}

impl SessionRouter {
    /// 新建空路由表 ✓。
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 登记会话的收包通道（同一地址重复登记 = 覆盖旧通道 ✓）。
    ///
    /// 覆盖而非报错：客户端重连可能复用源端口 ✓，旧通道已失效 ✓。
    pub(crate) fn register(&self, peer: SocketAddr, tx: SyncSender<Vec<u8>>) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.sessions.insert(peer, tx);
    }

    /// 注销会话（会话结束 ✓）；返回是否确实注销了 ✓。
    pub(crate) fn unregister(&self, peer: SocketAddr) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.sessions.remove(&peer).is_some()
    }

    /// 当前已登记的会话数（可观测 ✓）。
    pub(crate) fn session_count(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.sessions.len()
    }

    /// 待握手队列长度（可观测 ✓）。
    pub(crate) fn pending_len(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending.len()
    }

    /// 因队列满/溢出丢弃的包计数（可观测 ✓）。
    pub(crate) fn dropped_packets(&self) -> u64 {
        self.dropped_session_packets.load(Ordering::Relaxed)
            + self.dropped_pending_packets.load(Ordering::Relaxed)
    }

    /// 把一个包按源地址分发 ✓。
    ///
    /// - 已登记来源 → 进该会话队列 ✓（满则丢 ✓，**绝不阻塞** ✓）；
    /// - 未登记来源 → 进待握手队列 ✓（满则丢最旧 ✓）。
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

    /// 取**指定来源**的下一个待握手包 ✓（握手校验往返用 ✓）。
    pub(crate) fn take_pending_for(&self, peer: SocketAddr) -> Option<Vec<u8>>
    where
        Self: Sized,
    {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let pos = guard.pending.iter().position(|p| p.from == peer)?;
        guard.pending.remove(pos).map(|p| p.payload)
    }

    /// 取**任意来源**的下一个待握手包 ✓（等 HELLO 用 ✓）。
    pub(crate) fn take_pending_any(&self) -> Option<RoutedPacket> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending.pop_front()
    }

    /// 把某来源在**登记前**积压的待握手包取出来 ✓（按到达顺序 ✓）。
    ///
    /// 为什么需要：客户端在握手完成瞬间就可能发首个会话包 ✓，而主机登记
    /// 路由发生在握手返回之后 ✓ → 这段窗口内的包会落进「待握手队列」✓。
    /// 登记后立刻排空 ✓ → 这些包不会丢 ✓（否则表现为「客户端发了指令，主机没回执」✓）。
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

    /// 丢弃某来源的全部待握手包 ✓（握手失败/放弃时清理 ✓）。
    pub(crate) fn clear_pending_for(&self, peer: SocketAddr) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.pending.len();
        guard.pending.retain(|p| p.from != peer);
        before - guard.pending.len()
    }
}

/// 该 UDP 错误是否属于「**按报文**级」瞬态错误 ✓（跳过即可 ✓，不得退出 ✓）。
///
/// - `ConnectionReset` ✓：Windows 上对**已关闭端口**发包后，ICMP 端口不可达
///   会在**下一次** `recv_from` 报出 ✓（WSAECONNRESET/10054 ✓）——只影响那一条报文 ✓。
/// - `ConnectionRefused` ✓ / `HostUnreachable` ✓ / `NetworkUnreachable` ✓：同类 ICMP 反馈 ✓。
/// - `Interrupted` ✓：被信号打断 ✓ → 重试即可 ✓。
///
/// **反例** ✓：`PermissionDenied` / `InvalidInput` 等**不是**按报文级 ✓ → 必须退出 ✓
///（继续读只会空转 ✓）。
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

/// 主机 socket 的**唯一**读者线程（收包 → 路由表 ✓）。
///
/// 为什么必须唯一：UDP 单 socket 多读者 = 谁先读到谁处理 ✓ → 会话线程会
/// 抢读并**丢弃**其他客户端的握手包 ✓（D-01 的直接成因 ✓）。
#[derive(Debug)]
pub(crate) struct HostPacketPump {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl HostPacketPump {
    /// 启动收包泵（**接管** socket 的读权 ✓）。
    ///
    /// 停止：置停止标志 ✓ → 读超时后线程自行退出 ✓（不杀线程 ✓）。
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

    /// 停止收包泵并等待线程退出 ✓。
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

/// 收包泵主循环（**自恢复** ✓）。
///
/// 为什么要有外层 ✓：泵是主机 socket 的**唯一**读者 ✓ → 它一死 ✓，主机就**永久失聪** ✓
/// （不可自愈 ✓ —— 实测复现 ✓）。因此外层负责**兜底重启** ✓：内层读循环因**非瞬态**
/// 错误退出时 ✓ → 退避后**重启读循环** ✓（socket 与路由表都还在 ✓）→ 主机继续可用 ✓。
/// 退避上限 2 s ✓：避免错误风暴时疯狂重试 ✓（CPU 与日志都要省 ✓）。
fn pump_loop(socket: Arc<UdpSocket>, router: Arc<SessionRouter>, stop: Arc<AtomicBool>) {
    // 读超时用于定期检查停止标志 ✓（不能无限阻塞 ✓）。
    let _ = socket.set_read_timeout(Some(Duration::from_millis(200)));
    pump_supervise(move |buf: &mut [u8]| socket.recv_from(buf), &router, &stop);
}

/// 收包泵**监督器** ✓：读循环因致命错误退出时 ✓ → 退避后**重启读循环** ✓（永不放弃 ✓）。
///
/// 读源做成**可注入** ✓ → 单测可**确定性**模拟「首次致命错误、随后正常包」✓ ✓
/// （本机环回 UDP 不产生 ICMP 端口不可达反馈 ✓ → 无法靠真实报文复现 ✓）。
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

/// 收包泵重启退避 ✓（纯函数 ✓ → 可单测 ✓）：100 ms 起 ✓ → 指数增长 ✓ → 2 s 封顶 ✓。
/// 封顶的意义 ✓：错误风暴时**不烧 CPU、不刷日志** ✓（但**永不放弃** ✓ —— 泵是单点 ✓）。
pub(crate) fn pump_backoff(attempt: u32) -> Duration {
    let base = 100u64.saturating_mul(1u64 << attempt.min(5));
    Duration::from_millis(base.min(2_000))
}

/// 单趟读循环 ✓：返回致命错误的描述 ✓（None = 正常结束 ✓）。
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
                // `recv_from` 上以 WSAECONNRESET(10054) 报出 ✓ —— 它只针对**上一条**
                // 出错的报文 ✓，**socket 本身仍然可用** ✓。
                // 若把它当致命错误退出 ✓ → 主机**唯一**的收包线程就此死亡 ✓ →
                // 主机永久失聪 ✓（之后任何客户端都连不上 ✓ —— 实测复现 ✓）。
                // ⇒ 这类**按报文**错误必须跳过并继续读 ✓。
                if is_transient_udp_error(&e) {
                    continue;
                }
                return Some(e.to_string());
            }
        }
    }
}

/// 主机侧基于**路由表**的收包来源 ✓（S1.2 接线端 ✓）。
///
/// 握手从这里取包 ✓ —— 而不是自己 `recv_from` ✓：否则会与已建立会话的线程
/// **抢读**同一个 socket ✓（D-01 的直接成因 ✓）。
#[derive(Debug)]
pub(crate) struct RouterSource {
    router: Arc<SessionRouter>,
    socket: Arc<UdpSocket>,
    wait_limit: Duration,
}

impl RouterSource {
    /// 绑定路由表与主机 socket ✓。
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
                // 文案带「超时」✓ → 主机 accept 循环据此「继续等待」而非终止 ✓。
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

    /// 正例：D-02b 的根因错误 ✓（Windows 向已关闭端口发包后的 ICMP 反馈 ✓）
    /// **不得**导致收包泵退出 ✓（退出 = 主机永久失聪 ✓）。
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

    /// 反例：非按报文级错误**必须**终止泵 ✓（继续读只会空转 ✓）。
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

    // **说明** ✓：曾尝试用「向已关闭端口发包 → 触发 ICMP → 验证泵存活」作端到端回归 ✓，
    // 但 **Windows 回环 UDP 不产生端口不可达反馈** ✓（ICMP 在环回被静默丢弃 ✓）→
    // 该用例**测不到目标分支** ✓ → 属于**假安全感** ✓ → 已撤除 ✓。
    // 真实的端到端回归锁是 `runtime_ui_messages_deliver_client_first_frame` ✓：
    // 客户端关闭 socket 后主机继续发帧 ✓ → 触发 ICMP ✓ → 旧行为下主机失聪 ✓ →
    // 客户端重连无人应答 ✓ → 用例失败 ✓（修复前 50 s 超时 ✗ / 修复后 8.1 s ✓）。

    /// **确定性回归锁** ✓（D-02b ✓）：读源可注入 ✓ → 模拟「首次致命错误 ✓ → 随后正常包」✓
    /// → 监督器必须**重启读循环** ✓ → 正常包仍能进路由表 ✓（旧行为：泵死了 ✗ 永远收不到 ✓）。
    ///
    /// 为什么必须注入 ✓：本机**环回 UDP 不产生 ICMP 端口不可达反馈** ✓（已实测 ✓）→
    /// 靠真实报文复现**测不到目标分支** ✓ → 属于**假安全感** ✓。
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
                        // 首次：致命错误 ✓（模拟泵读源彻底不可用 ✓）。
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

    /// 正例：已登记来源 → 进**自己**的会话队列 ✓；未登记来源 → 进待握手队列 ✓。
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

    /// 反例：**两个客户端不得串台** —— A 的包绝不能进 B 的队列 ✓。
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

    /// 正例：待握手队列按来源取包 ✓（校验往返只认自己的 ✓）。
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

    /// 反例：待握手队列**有界** —— 未知来源灌包不得撑爆内存 ✓。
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
                // 第 11 个包（i=10 ✓）的来源：3000 + (10 % 100) = 3010 ✓
                from: addr(3010),
                payload: vec![10u8; 4]
            },
            "溢出时应保留最新的包 ✓（旧的先丢 ✓）"
        );
    }

    /// 反例：会话队列满 → **丢包且不阻塞**调度器 ✓（绝不能卡住收包泵 ✓）。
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

    /// 反例：注销后该来源的包不得再进会话队列 ✓（不得投递给已死会话 ✓）。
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

    /// 端到端（真实 socket ✓）：收包泵是**唯一**读者 ✓，两个客户端的包各归各位 ✓。
    #[test]
    fn pump_routes_real_packets_to_the_right_peer() {
        let host = Arc::new(UdpSocket::bind("127.0.0.1:0").expect("绑定主机 socket 失败"));
        let host_port = host.local_addr().expect("取主机端口失败").port();
        let router = Arc::new(SessionRouter::new());
        let mut pump = HostPacketPump::start(host.clone(), router.clone());

        // 客户端 A：先登记真实源地址（源端口即路由键 ✓），再发包 ✓。
        let client_a = UdpSocket::bind("127.0.0.1:0").expect("绑定 A 失败");
        let a_port = client_a.local_addr().expect("取 A 端口失败").port();
        let (tx_a2, rx_a2): (_, Receiver<Vec<u8>>) = sync_channel(SESSION_QUEUE_LIMIT);
        router.register(addr(a_port), tx_a2);
        client_a
            .send_to(b"hello-from-a", ("127.0.0.1", host_port))
            .expect("A 发送失败");

        // 客户端 B：未登记 → 应进待握手队列 ✓。
        let client_b = UdpSocket::bind("127.0.0.1:0").expect("绑定 B 失败");
        client_b
            .send_to(b"hello-from-b", ("127.0.0.1", host_port))
            .expect("B 发送失败");

        let got = rx_a2
            .recv_timeout(Duration::from_secs(5))
            .expect("A 的包应到达 ✓");
        assert_eq!(got, b"hello-from-a".to_vec(), "A 只能收到自己的包 ✓");

        // B 的包在待握手队列里 ✓（不会被 A 的会话吞掉 ✓）。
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
    /// 正例：`RouterSource` 从待握手队列取包 ✓；按来源取时**不动**别人的包 ✓。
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

        // 按来源取：B 的包还在 ✓（不被 A 的握手消费 ✓）。
        let (payload_b, from_b) = src.recv_from_peer(addr(2002)).expect("应取到 B 的包 ✓");
        assert_eq!(payload_b, b"hello-b".to_vec());
        assert_eq!(from_b, addr(2002));
    }

    /// 反例：没有待握手包 → **超时**（含「超时」二字 ✓ → 主机据此继续等待 ✓）。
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
    /// 正例：**登记前**到达的包在登记后排空进会话队列 ✓（不得丢失 ✓）。
    #[test]
    fn drain_pending_for_keeps_pre_registration_packets() {
        let router = SessionRouter::new();
        let (tx_a, rx_a) = sync_channel(SESSION_QUEUE_LIMIT);
        // 登记前：该来源的包先落进待握手队列 ✓。
        router.dispatch(addr(1001), b"early-1".to_vec());
        router.dispatch(addr(1001), b"early-2".to_vec());
        router.dispatch(addr(2002), b"other-peer".to_vec());

        router.register(addr(1001), tx_a.clone());
        let drained = router.drain_pending_for(addr(1001));
        // 调用方负责把排空的包送进会话队列 ✓（主机侧同一口径 ✓）。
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
        // 别的来源的包**不得**被排空带走 ✓。
        assert_eq!(router.pending_len(), 1, "他源包必须留在待握手队列 ✓");
    }
}
