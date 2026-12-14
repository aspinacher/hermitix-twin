//! 握手收包来源抽象（缺陷 D-01 修复 · 步骤 S1.2）。
//!
//!
//!
//! ## 契约
//!
//!

use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

use hermitix_core::{HermitixError, Result};

pub trait PacketSource {
    fn recv(&mut self) -> Result<(Vec<u8>, SocketAddr)>;

    fn recv_from_peer(&mut self, peer: SocketAddr) -> Result<(Vec<u8>, SocketAddr)>;

    fn set_wait_limit(&mut self, limit: Duration);

    fn send(&self, data: &[u8], to: SocketAddr) -> Result<usize>;
}

#[derive(Debug)]
pub struct UdpSource<'a> {
    socket: &'a UdpSocket,
    buf: Vec<u8>,
}

impl<'a> UdpSource<'a> {
    pub fn new(socket: &'a UdpSocket) -> Self {
        Self {
            socket,
            buf: vec![0u8; 8192],
        }
    }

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
