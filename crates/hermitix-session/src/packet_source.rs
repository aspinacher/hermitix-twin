//! 握手收包来源抽象（缺陷 D-01 修复 · 步骤 S1.2）。
//!
//! ## 为什么需要它
//!
//! 主机侧要支持**同时**给多台客户端握手（协议 §12：只读观看者最多 4 路 ✓），
//! 而一个 UDP socket 只能有**一个**读者 ✓（谁先 `recv_from` 谁处理 ✓）。
//! 于是握手不能直接读 socket ✓ —— 它得从**调度器队列**取包 ✓，
//! 同时会话帧按源地址进各自的队列 ✓（D-01 的修复面 ✓）。
//!
//! ## 契约
//!
//! - `recv`：取**任意**来源的下一个包 ✓；
//! - `recv_from_peer`：取**指定来源**的下一个包 ✓
//!   （握手校验往返必须按来源取 ✓ —— 否则会吃掉别的客户端的包 ✓）；
//! - `set_wait_limit`：设置收包等待上限 ✓（超过即按「超时」处理 ✓）；
//! - `send`：发包 ✓。
//!
//! 超时语义：取不到包时返回 `HermitixError::Network` ✓，文案含「超时」✓
//! （主机 accept 循环据此「继续等待」而非终止 ✓ —— 见 `is_timeout_message` ✓）。

use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

use hermitix_core::{HermitixError, Result};

/// 握手收包来源 ✓。
pub trait PacketSource {
    /// 取**任意**来源的下一个包 ✓。
    fn recv(&mut self) -> Result<(Vec<u8>, SocketAddr)>;

    /// 取**指定来源**的下一个包 ✓。
    ///
    /// 握手校验往返必须按来源取 ✓：否则会消费掉别的客户端的包 ✓
    /// （那正是 D-01 的直接成因 ✓）。
    fn recv_from_peer(&mut self, peer: SocketAddr) -> Result<(Vec<u8>, SocketAddr)>;

    /// 设置收包等待上限 ✓（超过即按「超时」处理 ✓）。
    ///
    /// 单客户端路径映射到 socket 的读超时 ✓；调度器路径映射到队列等待上限 ✓。
    fn set_wait_limit(&mut self, limit: Duration);

    /// 发一个包 ✓。
    fn send(&self, data: &[u8], to: SocketAddr) -> Result<usize>;
}

/// 直接从 UDP socket 收发的来源 ✓（单客户端旧路径 ✓）。
///
/// 语义与旧实现**完全一致** ✓：拿到的包来源不匹配就丢弃 ✓（旧的 socket 语义 ✓），
/// 读超时按 socket 的 `set_read_timeout` ✓。
#[derive(Debug)]
pub struct UdpSource<'a> {
    socket: &'a UdpSocket,
    buf: Vec<u8>,
}

impl<'a> UdpSource<'a> {
    /// 绑定一个 socket ✓。
    pub fn new(socket: &'a UdpSocket) -> Self {
        Self {
            socket,
            buf: vec![0u8; 8192],
        }
    }

    /// 设置读超时 ✓（与旧路径的 `set_read_timeout` 等价 ✓）。
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<()> {
        self.socket
            .set_read_timeout(timeout)
            .map_err(|e| HermitixError::Network(e.to_string()))
    }
}

impl PacketSource for UdpSource<'_> {
    fn recv(&mut self) -> Result<(Vec<u8>, SocketAddr)> {
        let (n, from) = self.socket.recv_from(&mut self.buf).map_err(|e| {
            let kind = e.kind();
            if kind == std::io::ErrorKind::WouldBlock || kind == std::io::ErrorKind::TimedOut {
                HermitixError::Network(format!("等待握手包超时: {e}"))
            } else {
                HermitixError::Network(format!("等待握手包失败: {e}"))
            }
        })?;
        Ok((self.buf[..n].to_vec(), from))
    }

    fn recv_from_peer(&mut self, peer: SocketAddr) -> Result<(Vec<u8>, SocketAddr)> {
        loop {
            let (payload, from) = self.recv()?;
            if from == peer {
                return Ok((payload, from));
            }
            // 其他来源的包：丢弃（旧 socket 语义 ✓ —— 旧实现是「读到不认识的包就 continue」✓）。
        }
    }

    fn set_wait_limit(&mut self, limit: Duration) {
        let _ = self.socket.set_read_timeout(Some(limit));
    }

    fn send(&self, data: &[u8], to: SocketAddr) -> Result<usize> {
        self.socket
            .send_to(data, to)
            .map_err(|e| HermitixError::Network(format!("发送握手包失败: {e}")))
    }
}
