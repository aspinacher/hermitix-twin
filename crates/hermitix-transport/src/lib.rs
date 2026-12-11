//! UDP 传输：视频帧分片发送 / 重组，以及输入事件回传。
//! 协议：magic(4) | frame_id(u64) | idx(u16) | total(u16) | len(u16) | payload
//! 输入通道独立包：magic(4) | tag(u8=0x49 'I') | json_len(u16) | json

pub mod portpick;
pub mod secure;

use secure::{be_u16, be_u64};

use hermitix_core::{
    FrameHeader, HermitixError, InputEvent, Result, CHUNK_PAYLOAD_MAX, FRAME_HEADER_LEN,
    FRAME_MAGIC,
};
use std::collections::HashMap;
use std::net::UdpSocket;

const INPUT_TAG: u8 = b'I';

/// 视频帧分片发送器。
pub struct FrameSender {
    socket: UdpSocket,
    frame_id: u64,
}

impl FrameSender {
    /// 绑定到指定本地地址并创建发送器。
    pub fn bind(addr: &str) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定发送端 {addr} 失败: {e}")))?;
        Ok(Self {
            socket,
            frame_id: 0,
        })
    }

    /// 发送一帧（自动分片）。返回帧 ID 与分片数。
    pub fn send_frame(&mut self, data: &[u8], target: &str) -> Result<(u64, u16)> {
        self.frame_id = self.frame_id.wrapping_add(1);
        let total = data.len().div_ceil(CHUNK_PAYLOAD_MAX).max(1);
        if total > u16::MAX as usize {
            return Err(HermitixError::Protocol("帧过大，分片数溢出".into()));
        }
        let total = total as u16;
        for idx in 0..total {
            let start = idx as usize * CHUNK_PAYLOAD_MAX;
            let end = (start + CHUNK_PAYLOAD_MAX).min(data.len());
            let payload = &data[start..end];
            let mut packet = Vec::with_capacity(FRAME_HEADER_LEN + payload.len());
            packet.extend_from_slice(&FRAME_MAGIC);
            packet.extend_from_slice(&self.frame_id.to_be_bytes());
            packet.extend_from_slice(&idx.to_be_bytes());
            packet.extend_from_slice(&total.to_be_bytes());
            packet.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            packet.extend_from_slice(payload);
            self.socket
                .send_to(&packet, target)
                .map_err(|e| HermitixError::Network(format!("发送分片失败: {e}")))?;
        }
        Ok((self.frame_id, total))
    }
}

/// 分片重组器：按 frame_id 聚合分片。
#[derive(Default)]
struct Assembler {
    parts: Vec<Option<Vec<u8>>>,
    received: u16,
}

/// 视频帧接收器。
pub struct FrameReceiver {
    socket: UdpSocket,
    buf: Vec<u8>,
    assembling: HashMap<u64, Assembler>,
    current_frame: u64,
}

impl FrameReceiver {
    /// 绑定到指定地址并创建接收器（阻塞模式，内部可设超时）。
    pub fn bind(addr: &str, timeout_ms: u64) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定接收端 {addr} 失败: {e}")))?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(format!("设置超时失败: {e}")))?;
        Ok(Self {
            socket,
            buf: vec![0u8; 65535],
            assembling: HashMap::new(),
            current_frame: 0,
        })
    }

    /// 阻塞接收一帧完整数据，返回 (frame_id, jpeg_bytes)。
    pub fn recv_frame(&mut self) -> Result<(u64, Vec<u8>)> {
        loop {
            let (n, _from) = match self.socket.recv_from(&mut self.buf) {
                Ok(v) => v,
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue
                }
                Err(e) => return Err(HermitixError::Network(format!("接收失败: {e}"))),
            };
            if n < FRAME_HEADER_LEN || self.buf[..4] != FRAME_MAGIC {
                continue; // 非视频包（可能是输入包）
            }
            let frame_id = be_u64(&self.buf[4..12])
                .ok_or_else(|| HermitixError::Protocol("视频帧头 frame_id 位数不足".into()))?;
            let idx = be_u16(&self.buf[12..14])
                .ok_or_else(|| HermitixError::Protocol("视频帧头 idx 位数不足".into()))?;
            let total = be_u16(&self.buf[14..16])
                .ok_or_else(|| HermitixError::Protocol("视频帧头 total 位数不足".into()))?;
            let len = be_u16(&self.buf[16..18])
                .ok_or_else(|| HermitixError::Protocol("视频帧头 len 位数不足".into()))?
                as usize;
            if idx >= total || 18 + len > n {
                continue;
            }
            // 丢弃旧帧，只保留最新帧（低延迟优先，对齐 P9）。
            if frame_id < self.current_frame {
                continue;
            }
            if frame_id > self.current_frame {
                self.current_frame = frame_id;
                self.assembling.clear();
            }
            let asm = self
                .assembling
                .entry(frame_id)
                .or_insert_with(|| Assembler {
                    parts: vec![None; total as usize],
                    received: 0,
                });
            if idx as usize >= asm.parts.len() || asm.parts[idx as usize].is_some() {
                continue;
            }
            asm.parts[idx as usize] = Some(self.buf[18..18 + len].to_vec());
            asm.received += 1;
            if asm.received == total {
                let mut frame = Vec::new();
                for p in asm.parts.iter().flatten() {
                    frame.extend_from_slice(p);
                }
                self.assembling.remove(&frame_id);
                return Ok((frame_id, frame));
            }
        }
    }
}

/// 输入事件发送器（Client → Host）。
pub struct InputSender {
    socket: UdpSocket,
}

impl InputSender {
    pub fn bind(addr: &str) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定输入发送端失败: {e}")))?;
        Ok(Self { socket })
    }

    /// 发送一个输入事件（JSON 编码，原型阶段简单可靠）。
    pub fn send(&self, event: &InputEvent, target: &str) -> Result<()> {
        let json = serde_json::to_vec(event)
            .map_err(|e| HermitixError::Protocol(format!("输入序列化失败: {e}")))?;
        if json.len() > u16::MAX as usize {
            return Err(HermitixError::Protocol("输入事件过大".into()));
        }
        let mut packet = Vec::with_capacity(7 + json.len());
        packet.extend_from_slice(&FRAME_MAGIC);
        packet.push(INPUT_TAG);
        packet.extend_from_slice(&(json.len() as u16).to_be_bytes());
        packet.extend_from_slice(&json);
        self.socket
            .send_to(&packet, target)
            .map_err(|e| HermitixError::Network(format!("发送输入失败: {e}")))?;
        Ok(())
    }
}

/// 输入事件接收器（Host 侧）。
pub struct InputReceiver {
    socket: UdpSocket,
    buf: Vec<u8>,
}

impl InputReceiver {
    pub fn bind(addr: &str, timeout_ms: u64) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定输入接收端失败: {e}")))?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(format!("设置超时失败: {e}")))?;
        Ok(Self {
            socket,
            buf: vec![0u8; 4096],
        })
    }

    /// 阻塞接收一个输入事件。
    pub fn recv(&mut self) -> Result<Option<InputEvent>> {
        let (n, _from) = match self.socket.recv_from(&mut self.buf) {
            Ok(v) => v,
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                return Ok(None)
            }
            Err(e) => return Err(HermitixError::Network(format!("接收输入失败: {e}"))),
        };
        if n < 7 || self.buf[..4] != FRAME_MAGIC || self.buf[4] != INPUT_TAG {
            return Ok(None);
        }
        let len = be_u16(&self.buf[5..7])
            .ok_or_else(|| HermitixError::Protocol("输入包头 len 位数不足".into()))?
            as usize;
        if 7 + len > n {
            return Ok(None);
        }
        let event = serde_json::from_slice(&self.buf[7..7 + len])
            .map_err(|e| HermitixError::Protocol(format!("输入反序列化失败: {e}")))?;
        Ok(Some(event))
    }
}

/// 解析帧头（供诊断工具使用）。
pub fn parse_header(packet: &[u8]) -> Option<FrameHeader> {
    if packet.len() < FRAME_HEADER_LEN || packet[..4] != FRAME_MAGIC {
        return None;
    }
    Some(FrameHeader {
        frame_id: u64::from_be_bytes(packet[4..12].try_into().ok()?),
        chunk_index: u16::from_be_bytes(packet[12..14].try_into().ok()?),
        chunk_total: u16::from_be_bytes(packet[14..16].try_into().ok()?),
        payload_len: u16::from_be_bytes(packet[16..18].try_into().ok()?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证帧分片→重组闭环（真实 UDP 回环）。
    #[test]
    fn frame_roundtrip_single_chunk() {
        let port = 49101;
        let mut rx = FrameReceiver::bind(&format!("127.0.0.1:{port}"), 1000).unwrap();
        let mut tx = FrameSender::bind("127.0.0.1:0").unwrap();
        let payload = b"hello hermitix".to_vec();
        let (fid, chunks) = tx
            .send_frame(&payload, &format!("127.0.0.1:{port}"))
            .unwrap();
        assert_eq!(fid, 1);
        assert_eq!(chunks, 1);
        let (got_id, got) = rx.recv_frame().unwrap();
        assert_eq!(got_id, fid);
        assert_eq!(got, payload);
    }

    /// 验证大帧多分片重组顺序正确。
    #[test]
    fn frame_roundtrip_multi_chunk() {
        let port = 49102;
        let mut rx = FrameReceiver::bind(&format!("127.0.0.1:{port}"), 2000).unwrap();
        let mut tx = FrameSender::bind("127.0.0.1:0").unwrap();
        // 3.5 个分片 → 4 片
        let payload: Vec<u8> = (0..(CHUNK_PAYLOAD_MAX * 3 + 500))
            .map(|i| (i % 251) as u8)
            .collect();
        let (_fid, chunks) = tx
            .send_frame(&payload, &format!("127.0.0.1:{port}"))
            .unwrap();
        assert_eq!(chunks, 4);
        let (_id, got) = rx.recv_frame().unwrap();
        assert_eq!(got, payload);
    }

    /// 验证输入事件回传闭环。
    #[test]
    fn input_event_roundtrip() {
        let port = 49103;
        let mut rx = InputReceiver::bind(&format!("127.0.0.1:{port}"), 1000).unwrap();
        let tx = InputSender::bind("127.0.0.1:0").unwrap();
        let ev = InputEvent::MouseMove { nx: 0.5, ny: 0.25 };
        tx.send(&ev, &format!("127.0.0.1:{port}")).unwrap();
        let got = rx.recv().unwrap().unwrap();
        assert_eq!(got, ev);
    }

    /// 验证帧头解析。
    #[test]
    fn header_parse() {
        let mut pkt = Vec::new();
        pkt.extend_from_slice(&FRAME_MAGIC);
        pkt.extend_from_slice(&42u64.to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.extend_from_slice(&3u16.to_be_bytes());
        pkt.extend_from_slice(&100u16.to_be_bytes());
        let h = parse_header(&pkt).unwrap();
        assert_eq!(h.frame_id, 42);
        assert_eq!(h.chunk_index, 1);
        assert_eq!(h.chunk_total, 3);
        assert_eq!(h.payload_len, 100);
    }
}
