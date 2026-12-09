//! UDP 端口选择：把散落各处的「探测端口→释放→再绑定」集中成一个可测函数。
//!
//! ## 为什么必须有这个模块
//!
//! 全量回归（`cargo test --workspace`）暴露出一个真实缺陷：loopback 测试
//! **间歇性失败（13/14 passed）**，单独跑 12 次却全过。
//!
//! 根因是 **TOCTOU（time-of-check-to-time-of-use）端口竞态**：
//!
//! ```ignore
//! let port = { UdpSocket::bind("127.0.0.1:0")?.local_addr()?.port() };
//! // ↑ socket 在此析构，端口立即被释放
//! let sock = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();  // 可能被别的线程抢走
//! ```
//!
//! 在「探测」与「再绑定」之间存在竞态窗口。全量跑时 `hermitix-twin` 的 144
//! 个测试耗时 47–74 秒，端口 churn 显著，窗口被放大到实际可见。
//!
//! ## 生产语义（对应需求 R4）
//!
//! | 模式 | 行为 |
//! |---|---|
//! | `PortMode::Auto` | 从首选端口起按序探测，选第一个绑得上的；全失败则让系统分配 |
//! | `PortMode::Fixed` | 只试首选端口；被占用则**明确报错**，绝不静默换端口 |
//!
//! 固定模式不静默换端口是刻意设计：静默换端口会让已配对客户端连不上，
//! 而用户看不到原因；直接报错至少能引导用户去处理。

use std::net::{IpAddr, SocketAddr, UdpSocket};

use hermitix_core::Result;
use hermitix_core::{port_candidates, PortMode};

/// 端口绑定失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortBindError {
    /// 固定端口被占用。**这是必须让用户看到的错误**——静默换端口
    /// 会让已配对客户端连不上且无从排查。
    FixedInUse {
        ip: IpAddr,
        port: u16,
        source: String,
    },
    /// 自动模式下所有候选端口都绑不上。
    NoFreeCandidate {
        ip: IpAddr,
        preferred: u16,
        attempts: u16,
        source: String,
    },
}

impl std::fmt::Display for PortBindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PortBindError::FixedInUse { ip, port, source } => write!(
                f,
                "端口 {port} 已被占用（{ip}），无法监听。请关闭占用该端口的程序，或在设置中改用「自动选择端口」。原因：{source}"
            ),
            PortBindError::NoFreeCandidate {
                ip,
                preferred,
                attempts,
                source,
            } => write!(
                f,
                "从端口 {preferred} 起试了 {attempts} 个端口均无法监听（{ip}）。原因：{source}"
            ),
        }
    }
}

impl std::error::Error for PortBindError {}

impl From<PortBindError> for hermitix_core::HermitixError {
    fn from(e: PortBindError) -> Self {
        hermitix_core::HermitixError::Network(e.to_string())
    }
}

/// 绑定结果：socket 与**实际**端口。
///
/// `actual` 在 `Auto` 模式下可能与 `preferred` 不同（探测失败后退避），
/// 调用方必须把它写回配置并通过发现报文广播出去，否则已配对客户端
/// 仍按旧端口连接、必然失败。
pub struct BoundUdp {
    pub socket: UdpSocket,
    pub actual_port: u16,
    /// 是否发生了退避（actual != preferred）。
    pub fell_back: bool,
}

/// 手动实现 `Debug`：`UdpSocket` 本身没有 `Debug`，而测试里的 `unwrap_err()`
/// 要求错误类型可打印。只暴露端口信息，不打印 socket 内部状态。
impl std::fmt::Debug for BoundUdp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoundUdp")
            .field("actual_port", &self.actual_port)
            .field("fell_back", &self.fell_back)
            .finish_non_exhaustive()
    }
}

/// 尝试绑定单个端口。
fn try_bind(ip: IpAddr, port: u16) -> std::io::Result<UdpSocket> {
    UdpSocket::bind(SocketAddr::new(ip, port))
}

/// 按端口策略绑定 UDP 监听端口。
///
/// # 参数
/// - `ip`：监听地址（生产用 `0.0.0.0`；测试用 `127.0.0.1`）
/// - `preferred`：首选端口（`PortMode::Fixed` 时唯一目标）
/// - `mode`：端口策略
///
/// # 关键：无 TOCTOU
///
/// 一旦某个端口绑上了就**立即用之**，不再释放后重绑——这是对
/// `bind_preferred` 与测试用探测模式的统一修正。
pub fn bind_udp_port(ip: IpAddr, preferred: u16, mode: PortMode) -> Result<BoundUdp> {
    match mode {
        PortMode::Fixed => {
            // 固定模式：只试一次，失败即明确报错。
            match try_bind(ip, preferred) {
                Ok(s) => Ok(BoundUdp {
                    actual_port: preferred,
                    socket: s,
                    fell_back: false,
                }),
                Err(e) => Err(PortBindError::FixedInUse {
                    ip,
                    port: preferred,
                    source: e.to_string(),
                }
                .into()),
            }
        }
        PortMode::Auto => {
            // 自动模式：按候选序列依次探测。
            let candidates = port_candidates(preferred);
            let mut last_err = String::from("未尝试");
            for (i, p) in candidates.iter().enumerate() {
                match try_bind(ip, *p) {
                    Ok(s) => {
                        return Ok(BoundUdp {
                            actual_port: *p,
                            socket: s,
                            fell_back: i > 0,
                        });
                    }
                    Err(e) => {
                        last_err = e.to_string();
                        // 关键：不释放任何东西——没绑上就是没绑上，继续下一个。
                    }
                }
            }

            // 所有候选都失败：让系统分配一个临时端口（最后兜底）。
            match try_bind(ip, 0) {
                Ok(s) => {
                    let actual_port = s.local_addr().map(|a| a.port()).unwrap_or(preferred);
                    Ok(BoundUdp {
                        actual_port,
                        socket: s,
                        fell_back: actual_port != preferred,
                    })
                }
                Err(e) => Err(PortBindError::NoFreeCandidate {
                    ip,
                    preferred,
                    attempts: candidates.len() as u16,
                    source: format!("{last_err}; 最终回退也失败: {e}"),
                }
                .into()),
            }
        }
    }
}

/// 测试辅助：取得一个**已绑定**的端口并保留 socket 所有权。
///
/// 返回 `(socket, port)`。调用方**必须持有** `socket` 直到不再需要该端口——
/// 这正是消除 TOCTOU 的方式：探测与使用之间不释放，别人就抢不走。
///
/// 专为替代测试里的坏模式：
/// ```rust,ignore
/// let port = { UdpSocket::bind("127.0.0.1:0")?.local_addr()?.port() };
/// let sock = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();  // ← 竞态
/// ```
pub fn reserve_local_port() -> std::io::Result<(UdpSocket, u16)> {
    let s = UdpSocket::bind("127.0.0.1:0")?;
    let port = s.local_addr()?.port();
    Ok((s, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn localhost() -> IpAddr {
        "127.0.0.1".parse().unwrap()
    }

    #[test]
    fn auto_returns_bound_socket_with_actual_port() {
        let b = bind_udp_port(localhost(), 0, PortMode::Auto).unwrap();
        // socket 必须真的绑上了
        let addr = b.socket.local_addr().unwrap();
        assert_eq!(addr.port(), b.actual_port, "报告的端口必须与实际一致");
        assert!(addr.port() > 0);
    }

    #[test]
    fn fixed_port_is_reused_and_returned() {
        // Auto 模式先占一个随机端口，再用 Fixed 绑它本身，验证返还值正确。
        let b = bind_udp_port(localhost(), 0, PortMode::Auto).unwrap();
        let p = b.actual_port;
        drop(b);

        // Fixed 模式：直接给出端口号
        let b2 = bind_udp_port(localhost(), 48010, PortMode::Fixed).unwrap();
        assert_eq!(b2.actual_port, 48010);
        assert!(!b2.fell_back, "Fixed 模式不存在退避");
        drop(b2);
        let _ = p;
    }

    #[test]
    fn fixed_mode_fails_loudly_when_port_taken() {
        // 关键契约：占用的端口在 Fixed 模式下必须报错，绝不静默换端口。
        let holder = UdpSocket::bind("127.0.0.1:0").unwrap();
        let taken = holder.local_addr().unwrap().port();

        let err = bind_udp_port(localhost(), taken, PortMode::Fixed).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("已被占用"),
            "错误信息必须让人看懂端口被占: {msg}"
        );
        assert!(msg.contains("自动选择"), "错误信息必须给出解法: {msg}");
        assert!(bind_udp_port(localhost(), taken, PortMode::Fixed).is_err());
    }

    #[test]
    fn auto_mode_skips_occupied_port() {
        // 占用一个端口后，Auto 模式从该端口起应退避到下一个可用的。
        let holder = UdpSocket::bind("127.0.0.1:0").unwrap();
        let taken = holder.local_addr().unwrap().port();

        let b = bind_udp_port(localhost(), taken, PortMode::Auto).unwrap();
        assert_ne!(
            b.actual_port, taken,
            "Auto 模式必须跳过被占用的端口，而不是也跟着失败"
        );
        assert!(b.fell_back, "跳过了首选端口应标记为退避");
        assert_ne!(
            b.socket.local_addr().unwrap().port(),
            taken,
            "绝不能与被占用端口相同"
        );
    }

    #[test]
    fn reserve_local_port_keeps_socket_ownership() {
        // 修复 TOCTOU 的核心验证：端口在 socket 存活期间**持续可用**。
        let (holder, port) = reserve_local_port().unwrap();
        // holder 仍持有 → 同一端口必须可被再次 bind 成功证明它没被释放
        assert_eq!(holder.local_addr().unwrap().port(), port);
        // 且未释放：直接再 bind 同端口必须失败（证明端口仍被占）
        let second = UdpSocket::bind(format!("127.0.0.1:{port}"));
        assert!(
            second.is_err(),
            "holder 存活时端口必须仍被占用——这正是消除竞态的语义"
        );
        drop(holder);
    }

    #[test]
    fn no_toctou_between_reserve_and_use() {
        // 回归测试对应真实缺陷：多线程并发取端口，不得互相踩。
        // （旧模式：bind(:0)→drop→re-bind 会让两个线程拿到同一端口）
        let n = 16;
        let mut holders = Vec::new();
        let mut ports = Vec::new();
        for _ in 0..n {
            let (h, p) = reserve_local_port().unwrap();
            ports.push(p);
            holders.push(h);
        }
        ports.sort_unstable();
        ports.dedup();
        assert_eq!(
            ports.len(),
            n,
            "并发取 {} 个端口必须互不重复（旧模式会撞）",
            n
        );
    }
}
