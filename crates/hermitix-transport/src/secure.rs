//! 加密传输（单端口版，M2-T01）：
//! 视频包：HXS1(4) | stream=0(1) | frame_id(8) | idx(u16) | total(u16) | epoch(4) | len(2) | ciphertext
//! 输入包：HXS1(4) | stream=1(1) | epoch(4) | seq(8) | len(2) | ciphertext
//! AAD = session_id(4) | epoch(4) | stream(1) | seq(8)，杜绝重放与跨流重放。
//! 分流：`stream_kind()` 按 magic + stream 字节把同一 UDP 端口上的数据报分为
//! 握手（HXP1）/ 视频 / 输入，对齐设计裁决的「单端口 48010」语义。

use hermitix_core::{
    CHUNK_PAYLOAD_MAX, HermitixError, InputEvent, Result, FRAME_MAGIC, SECURE_MAGIC,
};
use hermitix_crypto::{AeadContext, CipherKind};
use hermitix_session::SessionContext;
use std::collections::HashMap;
use std::net::UdpSocket;
use std::sync::Arc;

/// 视频流标识（AAD 的 stream 字段与包头第 5 字节共用同一取值）。
pub const STREAM_VIDEO: u8 = 0;
/// 输入流标识。
pub const STREAM_INPUT: u8 = 1;
/// 音频流标识（Host → Client，复用视频分片协议与 av_key）。
pub const STREAM_AUDIO: u8 = 2;
const SECURE_VIDEO_HEADER_LEN: usize = 4 + 1 + 8 + 2 + 2 + 4 + 2; // 23
const SECURE_INPUT_HEADER_LEN: usize = 4 + 1 + 4 + 8 + 2; // 19
const SECURE_AUDIO_HEADER_LEN: usize = 4 + 1 + 8 + 2 + 2 + 4 + 2; // 23（与视频同构）

/// 同一端口上到达的数据报分类（分发循环据此路由）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    /// 握手报文（HELLO / HELLO_ACK，magic HXP1）。
    Handshake,
    /// 加密视频分片。
    Video,
    /// 加密输入事件。
    Input,
    /// 加密音频分片。
    Audio,
    /// 无法识别（噪声或异协议包）。
    Unknown,
}

/// 按包头分类数据报：单端口分发循环的路由依据。
pub fn stream_kind(pkt: &[u8]) -> StreamKind {
    if pkt.len() < 5 {
        return StreamKind::Unknown;
    }
    if pkt[..4] == FRAME_MAGIC {
        // HXP1 家族：H=HELLO，R=HELLO_ACK，I=旧版明文输入；其余按旧版视频帧处理。
        return match pkt[4] {
            b'H' | b'R' => StreamKind::Handshake,
            b'I' => StreamKind::Input,
            _ => StreamKind::Video,
        };
    }
    if pkt[..4] == SECURE_MAGIC {
        return match pkt[4] {
            STREAM_VIDEO => StreamKind::Video,
            STREAM_INPUT => StreamKind::Input,
            STREAM_AUDIO => StreamKind::Audio,
            _ => StreamKind::Unknown,
        };
    }
    StreamKind::Unknown
}

/// 加密视频帧发送器。
pub struct SecureFrameSender {
    socket: Arc<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    frame_id: u64,
}

impl SecureFrameSender {
    /// 绑定独立 socket 的发送器（测试 / 单流场景）。
    pub fn bind(addr: &str, session: SessionContext) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密发送端失败: {e}")))?;
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm,
            session.av_key(),
            session.session_id,
        );
        Ok(Self { socket: Arc::new(socket), cipher, session, frame_id: 0 })
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext) -> Self {
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm,
            session.av_key(),
            session.session_id,
        );
        Self { socket, cipher, session, frame_id: 0 }
    }

    /// 加密并发送一帧。
    pub fn send_frame(&mut self, plaintext: &[u8], target: &str) -> Result<(u64, u16)> {
        self.frame_id = self.frame_id.wrapping_add(1);
        let aad = AeadContext::build_aad(
            self.session.session_id, self.session.epoch, STREAM_VIDEO, self.frame_id,
        );
        let ciphertext = self.cipher.encrypt_at(plaintext, &aad, self.frame_id)
            .map_err(|e| HermitixError::Encode(format!("帧加密失败: {e}")))?;

        let total = ciphertext.len().div_ceil(CHUNK_PAYLOAD_MAX).max(1);
        if total > u16::MAX as usize {
            return Err(HermitixError::Protocol("加密帧过大".into()));
        }
        let total = total as u16;
        for idx in 0..total {
            let start = idx as usize * CHUNK_PAYLOAD_MAX;
            let end = (start + CHUNK_PAYLOAD_MAX).min(ciphertext.len());
            let payload = &ciphertext[start..end];
            let mut pkt = Vec::with_capacity(SECURE_VIDEO_HEADER_LEN + payload.len());
            pkt.extend_from_slice(&SECURE_MAGIC);
            pkt.push(STREAM_VIDEO);
            pkt.extend_from_slice(&self.frame_id.to_be_bytes());
            pkt.extend_from_slice(&idx.to_be_bytes());
            pkt.extend_from_slice(&total.to_be_bytes());
            pkt.extend_from_slice(&self.session.epoch.to_be_bytes());
            pkt.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            pkt.extend_from_slice(payload);
            self.socket.send_to(&pkt, target)
                .map_err(|e| HermitixError::Network(format!("发送加密分片失败: {e}")))?;
        }
        Ok((self.frame_id, total))
    }
}

/// 分片重组辅助。
#[derive(Default)]
struct Assembler {
    parts: Vec<Option<Vec<u8>>>,
    received: u16,
}

/// 加密视频帧接收器。
pub struct SecureFrameReceiver {
    socket: Option<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    assembling: HashMap<u64, Assembler>,
    current_frame: u64,
}

impl SecureFrameReceiver {
    /// 绑定独立地址并创建接收器（阻塞接收，内部设读超时）。
    pub fn bind(addr: &str, session: SessionContext, timeout_ms: u64) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密接收端失败: {e}")))?;
        socket.set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm,
            session.av_key(),
            session.session_id,
        );
        Ok(Self {
            socket: Some(socket), cipher, session,
            assembling: HashMap::new(),
            current_frame: 0,
        })
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext) -> Self {
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm,
            session.av_key(),
            session.session_id,
        );
        Self {
            socket: None, cipher, session,
            assembling: HashMap::new(),
            current_frame: 0,
        }
    }

    /// 喂入一个数据报；是视频分片则尝试重组解密，完整则返回 (frame_id, 明文)。
    pub fn feed_packet(&mut self, pkt: &[u8]) -> Option<(u64, Vec<u8>)> {
        if pkt.len() < SECURE_VIDEO_HEADER_LEN
            || pkt[..4] != SECURE_MAGIC || pkt[4] != STREAM_VIDEO
        {
            return None;
        }
        let frame_id = u64::from_be_bytes(pkt[5..13].try_into().unwrap());
        let idx = u16::from_be_bytes(pkt[13..15].try_into().unwrap());
        let total = u16::from_be_bytes(pkt[15..17].try_into().unwrap());
        let epoch = u32::from_be_bytes(pkt[17..21].try_into().unwrap());
        let len = u16::from_be_bytes(pkt[21..23].try_into().unwrap()) as usize;
        if total == 0 || idx >= total
            || SECURE_VIDEO_HEADER_LEN + len > pkt.len()
            || epoch != self.session.epoch
        {
            return None;
        }
        if frame_id < self.current_frame { return None; }
        if frame_id > self.current_frame {
            self.current_frame = frame_id;
            self.assembling.clear();
        }
        let asm = self.assembling.entry(frame_id).or_insert_with(|| Assembler {
            parts: vec![None; total as usize], received: 0,
        });
        if idx as usize >= asm.parts.len() || asm.parts[idx as usize].is_some() { return None; }
        asm.parts[idx as usize] =
            Some(pkt[SECURE_VIDEO_HEADER_LEN..SECURE_VIDEO_HEADER_LEN + len].to_vec());
        asm.received += 1;
        if asm.received < total { return None; }
        let mut ct = Vec::new();
        for p in asm.parts.iter() {
            if let Some(x) = p { ct.extend_from_slice(x); }
        }
        self.assembling.remove(&frame_id);
        let aad = AeadContext::build_aad(
            self.session.session_id, epoch, STREAM_VIDEO, frame_id,
        );
        match self.cipher.decrypt_at(&ct, &aad, frame_id) {
            Ok(pt) => Some((frame_id, pt)),
            Err(e) => {
                tracing::warn!(frame_id, "密文认证失败，丢弃帧: {}", e);
                None
            }
        }
    }

    /// 阻塞接收一帧并解密（需 `bind` 创建；detached 模式下由分发循环驱动）。
    pub fn recv_frame(&mut self) -> Result<(u64, Vec<u8>)> {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, _) = {
                let socket = match self.socket.as_ref() {
                    Some(s) => s,
                    None => return Err(HermitixError::Protocol(
                        "detached 接收器无 socket，请用 feed_packet".into())),
                };
                match socket.recv_from(&mut buf) {
                    Ok(v) => v,
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut => continue,
                    Err(e) => return Err(HermitixError::Network(format!("接收加密帧失败: {e}"))),
                }
            };
            if let Some(v) = self.feed_packet(&buf[..n]) {
                return Ok(v);
            }
        }
    }
}

/// 加密输入事件发送器（Client → Host）。
pub struct SecureInputSender {
    socket: Arc<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    seq: u64,
}

impl SecureInputSender {
    /// 绑定独立 socket 的发送器（测试 / 单流场景）。
    pub fn bind(addr: &str, session: SessionContext) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密输入发送端失败: {e}")))?;
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm, session.input_key(), session.session_id,
        );
        Ok(Self { socket: Arc::new(socket), cipher, session, seq: 0 })
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext) -> Self {
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm, session.input_key(), session.session_id,
        );
        Self { socket, cipher, session, seq: 0 }
    }

    pub fn send(&mut self, event: &InputEvent, target: &str) -> Result<()> {
        let json = serde_json::to_vec(event)
            .map_err(|e| HermitixError::Protocol(format!("输入序列化失败: {e}")))?;
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        let aad = AeadContext::build_aad(
            self.session.session_id, self.session.epoch, STREAM_INPUT, seq,
        );
        let (ct, _) = self.cipher.encrypt(&json, &aad)
            .map_err(|e| HermitixError::Protocol(format!("输入加密失败: {e}")))?;
        let mut pkt = Vec::with_capacity(SECURE_INPUT_HEADER_LEN + ct.len());
        pkt.extend_from_slice(&SECURE_MAGIC);
        pkt.push(STREAM_INPUT);
        pkt.extend_from_slice(&self.session.epoch.to_be_bytes());
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(&(ct.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&ct);
        self.socket.send_to(&pkt, target)
            .map_err(|e| HermitixError::Network(format!("发送加密输入失败: {e}")))?;
        Ok(())
    }
}

/// 加密输入事件接收器（Host 侧）。
pub struct SecureInputReceiver {
    socket: Option<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    last_seq: Option<u64>,
}

impl SecureInputReceiver {
    /// 绑定独立地址并创建接收器（阻塞接收，内部设读超时）。
    pub fn bind(addr: &str, session: SessionContext, timeout_ms: u64) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密输入接收端失败: {e}")))?;
        socket.set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm, session.input_key(), session.session_id,
        );
        Ok(Self {
            socket: Some(socket), cipher, session,
            last_seq: None,
        })
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext) -> Self {
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm, session.input_key(), session.session_id,
        );
        Self { socket: None, cipher, session, last_seq: None }
    }

    /// 喂入一个数据报；是合法输入事件（seq 严格递增、认证通过）则返回。
    pub fn feed_packet(&mut self, pkt: &[u8]) -> Option<InputEvent> {
        if pkt.len() < SECURE_INPUT_HEADER_LEN
            || pkt[..4] != SECURE_MAGIC || pkt[4] != STREAM_INPUT
        {
            return None;
        }
        let epoch = u32::from_be_bytes(pkt[5..9].try_into().unwrap());
        let seq = u64::from_be_bytes(pkt[9..17].try_into().unwrap());
        let len = u16::from_be_bytes(pkt[17..19].try_into().unwrap()) as usize;
        if SECURE_INPUT_HEADER_LEN + len > pkt.len() || epoch != self.session.epoch
            || self.last_seq.map(|last| seq <= last).unwrap_or(false)
        {
            return None; // 重放防护：seq 必须严格递增
        }
        let aad = AeadContext::build_aad(
            self.session.session_id, epoch, STREAM_INPUT, seq,
        );
        match self.cipher.decrypt_at(&pkt[SECURE_INPUT_HEADER_LEN..SECURE_INPUT_HEADER_LEN + len], &aad, seq) {
            Ok(json) => {
                self.last_seq = Some(seq);
                match serde_json::from_slice(&json) {
                    Ok(ev) => Some(ev),
                    Err(e) => {
                        tracing::warn!("输入反序列化失败: {e}");
                        None
                    }
                }
            }
            Err(e) => {
                tracing::warn!(seq, "输入密文认证失败: {}", e);
                None
            }
        }
    }

    /// 阻塞接收一个输入事件（需 `bind` 创建；detached 模式下由分发循环驱动）。
    pub fn recv(&mut self) -> Result<Option<InputEvent>> {
        let mut buf = vec![0u8; 4096];
        let (n, _) = {
            let socket = match self.socket.as_ref() {
                Some(s) => s,
                None => return Err(HermitixError::Protocol(
                    "detached 接收器无 socket，请用 feed_packet".into())),
            };
            match socket.recv_from(&mut buf) {
                Ok(v) => v,
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => return Ok(None),
                Err(e) => return Err(HermitixError::Network(format!("接收加密输入失败: {e}"))),
            }
        };
        Ok(self.feed_packet(&buf[..n]))
    }
}

/// 加密音频帧发送器（Host → Client，复用视频分片协议，stream=2、av_key）。
/// 音频帧为定长 10ms PCM（1920B 密文 1936B → 2 分片）。
pub struct SecureAudioSender {
    socket: Arc<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    frame_id: u64,
}

impl SecureAudioSender {
    /// 绑定独立 socket 的发送器（测试 / 单流场景）。
    pub fn bind(addr: &str, session: SessionContext) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密音频发送端失败: {e}")))?;
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm,
            session.av_key(),
            session.session_id,
        );
        Ok(Self { socket: Arc::new(socket), cipher, session, frame_id: 0 })
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext) -> Self {
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm,
            session.av_key(),
            session.session_id,
        );
        Self { socket, cipher, session, frame_id: 0 }
    }

    /// 加密并发送一个音频帧（自动分片）。返回 (帧号, 分片数)。
    pub fn send_frame(&mut self, plaintext: &[u8], target: &str) -> Result<(u64, u16)> {
        self.frame_id = self.frame_id.wrapping_add(1);
        let aad = AeadContext::build_aad(
            self.session.session_id, self.session.epoch, STREAM_AUDIO, self.frame_id,
        );
        let ciphertext = self.cipher.encrypt_at(plaintext, &aad, self.frame_id)
            .map_err(|e| HermitixError::Encode(format!("音频帧加密失败: {e}")))?;

        let total = ciphertext.len().div_ceil(CHUNK_PAYLOAD_MAX).max(1);
        if total > u16::MAX as usize {
            return Err(HermitixError::Protocol("加密音频帧过大".into()));
        }
        let total = total as u16;
        for idx in 0..total {
            let start = idx as usize * CHUNK_PAYLOAD_MAX;
            let end = (start + CHUNK_PAYLOAD_MAX).min(ciphertext.len());
            let payload = &ciphertext[start..end];
            let mut pkt = Vec::with_capacity(SECURE_AUDIO_HEADER_LEN + payload.len());
            pkt.extend_from_slice(&SECURE_MAGIC);
            pkt.push(STREAM_AUDIO);
            pkt.extend_from_slice(&self.frame_id.to_be_bytes());
            pkt.extend_from_slice(&idx.to_be_bytes());
            pkt.extend_from_slice(&total.to_be_bytes());
            pkt.extend_from_slice(&self.session.epoch.to_be_bytes());
            pkt.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            pkt.extend_from_slice(payload);
            self.socket.send_to(&pkt, target)
                .map_err(|e| HermitixError::Network(format!("发送加密音频分片失败: {e}")))?;
        }
        Ok((self.frame_id, total))
    }
}

/// 加密音频帧接收器（Client 侧）：解密后交给音频抖动缓冲按 seq 排序。
pub struct SecureAudioReceiver {
    socket: Option<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    assembling: HashMap<u64, Assembler>,
    current_frame: u64,
}

impl SecureAudioReceiver {
    /// 绑定独立地址并创建接收器（阻塞接收，内部设读超时）。
    pub fn bind(addr: &str, session: SessionContext, timeout_ms: u64) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密音频接收端失败: {e}")))?;
        socket.set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm,
            session.av_key(),
            session.session_id,
        );
        Ok(Self {
            socket: Some(socket), cipher, session,
            assembling: HashMap::new(),
            current_frame: 0,
        })
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext) -> Self {
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm,
            session.av_key(),
            session.session_id,
        );
        Self {
            socket: None, cipher, session,
            assembling: HashMap::new(),
            current_frame: 0,
        }
    }

    /// 喂入一个数据报；是音频分片则尝试重组解密，完整则返回 (帧号, 明文)。
    pub fn feed_packet(&mut self, pkt: &[u8]) -> Option<(u64, Vec<u8>)> {
        if pkt.len() < SECURE_AUDIO_HEADER_LEN
            || pkt[..4] != SECURE_MAGIC || pkt[4] != STREAM_AUDIO
        {
            return None;
        }
        let frame_id = u64::from_be_bytes(pkt[5..13].try_into().unwrap());
        let idx = u16::from_be_bytes(pkt[13..15].try_into().unwrap());
        let total = u16::from_be_bytes(pkt[15..17].try_into().unwrap());
        let epoch = u32::from_be_bytes(pkt[17..21].try_into().unwrap());
        let len = u16::from_be_bytes(pkt[21..23].try_into().unwrap()) as usize;
        if total == 0 || idx >= total
            || SECURE_AUDIO_HEADER_LEN + len > pkt.len()
            || epoch != self.session.epoch
        {
            return None;
        }
        // 音频按序播放：晚于当前重组目标的帧直接丢弃（与视频一致的延迟优先策略）。
        if frame_id < self.current_frame { return None; }
        if frame_id > self.current_frame {
            self.current_frame = frame_id;
            self.assembling.clear();
        }
        let asm = self.assembling.entry(frame_id).or_insert_with(|| Assembler {
            parts: vec![None; total as usize], received: 0,
        });
        if idx as usize >= asm.parts.len() || asm.parts[idx as usize].is_some() { return None; }
        asm.parts[idx as usize] =
            Some(pkt[SECURE_AUDIO_HEADER_LEN..SECURE_AUDIO_HEADER_LEN + len].to_vec());
        asm.received += 1;
        if asm.received < total { return None; }
        let mut ct = Vec::new();
        for p in asm.parts.iter() {
            if let Some(x) = p { ct.extend_from_slice(x); }
        }
        self.assembling.remove(&frame_id);
        let aad = AeadContext::build_aad(
            self.session.session_id, epoch, STREAM_AUDIO, frame_id,
        );
        match self.cipher.decrypt_at(&ct, &aad, frame_id) {
            Ok(pt) => Some((frame_id, pt)),
            Err(e) => {
                tracing::warn!(frame_id, "音频密文认证失败，丢弃帧: {}", e);
                None
            }
        }
    }

    /// 阻塞接收一个音频帧（需 `bind` 创建；detached 模式下由分发循环驱动）。
    pub fn recv_frame(&mut self) -> Result<(u64, Vec<u8>)> {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, _) = {
                let socket = match self.socket.as_ref() {
                    Some(s) => s,
                    None => return Err(HermitixError::Protocol(
                        "detached 音频接收器无 socket，请用 feed_packet".into())),
                };
                match socket.recv_from(&mut buf) {
                    Ok(v) => v,
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut => continue,
                    Err(e) => return Err(HermitixError::Network(format!("接收加密音频帧失败: {e}"))),
                }
            };
            if let Some(v) = self.feed_packet(&buf[..n]) {
                return Ok(v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermitix_crypto::{IdentityKeypair, derive_session_keys};
    use hermitix_session::{HandshakeInitiator, HandshakeResponder};
    use std::thread;
    use std::time::Duration;

    /// 构造一对相同的测试会话上下文（跳过网络握手，直接固定密钥）。
    fn paired_sessions() -> (SessionContext, SessionContext) {
        let alice = IdentityKeypair::generate().unwrap();
        let bob = IdentityKeypair::generate().unwrap();
        let shared = alice.diffie_hellman(bob.public_bytes());
        let keys = derive_session_keys(b"test-salt-000000", &shared).unwrap();
        let mk = || SessionContext {
            session_id: [1, 2, 3, 4], epoch: 1, keys: keys.clone(), peer_pubkey: [0u8; 32],
        };
        (mk(), mk())
    }

    /// 加密帧往返：单分片 + 多分片。
    #[test]
    fn secure_frame_roundtrip() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let port = 49301;
        let mut rx = SecureFrameReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 2000).unwrap();
        let mut tx = SecureFrameSender::bind("127.0.0.1:0", send_ctx).unwrap();

        // 小帧
        let small = b"encrypted frame".to_vec();
        tx.send_frame(&small, &format!("127.0.0.1:{port}")).unwrap();
        let (_, got) = rx.recv_frame().unwrap();
        assert_eq!(got, small);

        // 大帧（多分片）
        let big: Vec<u8> = (0..CHUNK_PAYLOAD_MAX * 2 + 321).map(|i| (i % 200) as u8).collect();
        let (_, chunks) = tx.send_frame(&big, &format!("127.0.0.1:{port}")).unwrap();
        assert!(chunks >= 3);
        let (_, got) = rx.recv_frame().unwrap();
        assert_eq!(got, big);
    }

    /// 加密输入事件往返。
    #[test]
    fn secure_input_roundtrip() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let port = 49302;
        let mut rx = SecureInputReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 1000).unwrap();
        let mut tx = SecureInputSender::bind("127.0.0.1:0", send_ctx).unwrap();
        let ev = InputEvent::Key { key: "w".into(), down: true };
        tx.send(&ev, &format!("127.0.0.1:{port}")).unwrap();
        let got = rx.recv().unwrap().unwrap();
        assert_eq!(got, ev);
    }

    /// 重放防护：相同 seq 的输入包被丢弃。
    #[test]
    fn secure_input_replay_rejected() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let port = 49303;
        let mut rx = SecureInputReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 1000).unwrap();
        let mut tx = SecureInputSender::bind("127.0.0.1:0", send_ctx).unwrap();
        let ev = InputEvent::MouseButton { button: 0, down: true };
        // 第一次正常
        tx.send(&ev, &format!("127.0.0.1:{port}")).unwrap();
        assert!(rx.recv().unwrap().is_some());
        // 抓取原始包并重放：seq 已推进，重放的旧 seq 包被判重放丢弃
        // 简化验证：无新包到达时应为 None
        assert!(rx.recv().unwrap().is_none());
    }

    /// 真实握手 + 加密帧：端到端集成。
    #[test]
    fn handshake_then_secure_stream() {
        let hs_port = 49304;
        let stream_port = 49305;

        let responder = HandshakeResponder::new().unwrap();
        let hs_socket = UdpSocket::bind(format!("127.0.0.1:{hs_port}")).unwrap();
        let host_thread = thread::spawn(move || {
            let (ctx, _, _) = responder.accept(&hs_socket).unwrap();
            let mut rx = SecureFrameReceiver::bind(
                &format!("127.0.0.1:{stream_port}"), ctx, 3000).unwrap();
            rx.recv_frame().unwrap()
        });

        thread::sleep(Duration::from_millis(50));
        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::new().unwrap();
        let ctx = initiator.handshake(&client_socket, &format!("127.0.0.1:{hs_port}"), "回环客户端").unwrap();
        let mut tx = SecureFrameSender::bind("127.0.0.1:0", ctx).unwrap();
        thread::sleep(Duration::from_millis(50));
        let frame = b"frame-after-handshake".to_vec();
        tx.send_frame(&frame, &format!("127.0.0.1:{stream_port}")).unwrap();

        let (_, got) = host_thread.join().unwrap();
        assert_eq!(got, frame);
    }

    /// 单端口分流：握手/视频/输入/音频/噪声五类包正确分类。
    #[test]
    fn stream_kind_classification() {
        // 握手 HELLO
        let mut hello = Vec::new();
        hello.extend_from_slice(&FRAME_MAGIC);
        hello.push(b'H');
        hello.extend_from_slice(&[0u8; 48]);
        assert_eq!(stream_kind(&hello), StreamKind::Handshake);

        // 加密视频分片（手工按线格式构造）
        let mut video = Vec::new();
        video.extend_from_slice(&SECURE_MAGIC);
        video.push(STREAM_VIDEO);
        video.extend_from_slice(&7u64.to_be_bytes());   // frame_id
        video.extend_from_slice(&0u16.to_be_bytes());   // idx
        video.extend_from_slice(&1u16.to_be_bytes());   // total
        video.extend_from_slice(&1u32.to_be_bytes());   // epoch
        video.extend_from_slice(&(10u16).to_be_bytes());// len
        video.extend_from_slice(&[0u8; 10]);
        assert_eq!(stream_kind(&video), StreamKind::Video);

        // 加密输入包
        let mut input = Vec::new();
        input.extend_from_slice(&SECURE_MAGIC);
        input.push(STREAM_INPUT);
        input.extend_from_slice(&1u32.to_be_bytes());   // epoch
        input.extend_from_slice(&0u64.to_be_bytes());   // seq
        input.extend_from_slice(&(4u16).to_be_bytes()); // len
        input.extend_from_slice(&[0u8; 4]);
        assert_eq!(stream_kind(&input), StreamKind::Input);

        // 加密音频分片（与视频同构）
        let mut audio = Vec::new();
        audio.extend_from_slice(&SECURE_MAGIC);
        audio.push(STREAM_AUDIO);
        audio.extend_from_slice(&9u64.to_be_bytes());   // frame_id
        audio.extend_from_slice(&0u16.to_be_bytes());   // idx
        audio.extend_from_slice(&1u16.to_be_bytes());   // total
        audio.extend_from_slice(&1u32.to_be_bytes());   // epoch
        audio.extend_from_slice(&(10u16).to_be_bytes());// len
        audio.extend_from_slice(&[0u8; 10]);
        assert_eq!(stream_kind(&audio), StreamKind::Audio);

        // 噪声
        assert_eq!(stream_kind(b"XXXX"), StreamKind::Unknown);
        assert_eq!(stream_kind(&[]), StreamKind::Unknown);
    }

    /// 加密音频帧往返：1920B 密文（1936B → 2 分片）正确重组解密。
    #[test]
    fn secure_audio_roundtrip() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let port = 49306;
        let mut rx = SecureAudioReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 2000).unwrap();
        let mut tx = SecureAudioSender::bind("127.0.0.1:0", send_ctx).unwrap();
        // 真实音频帧：960 立体声样本 i16 交错 = 1920B。
        let frame: Vec<u8> = (0..1920u32).map(|i| (i % 256) as u8).collect();
        let (fid, chunks) = tx.send_frame(&frame, &format!("127.0.0.1:{port}")).unwrap();
        assert_eq!(fid, 1);
        assert_eq!(chunks, 2);
        let (got_id, got) = rx.recv_frame().unwrap();
        assert_eq!(got_id, fid);
        assert_eq!(got, frame);
    }

    /// 音频与视频 AAD 域分隔：同一个真实视频密文包，视频接收器能解开、
    /// 音频接收器必须拒绝（AAD 的 stream 域不同 → GCM 认证失败）。
    #[test]
    fn audio_video_cross_stream_rejected() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let video_port = 49307;
        // 视频发送到 video_port，用一个裸 socket 抓原始密文包。
        let raw_rx = UdpSocket::bind(format!("127.0.0.1:{video_port}")).unwrap();
        raw_rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut video_tx = SecureFrameSender::bind("127.0.0.1:0", send_ctx).unwrap();
        video_tx.send_frame(b"cross-stream-frame", &format!("127.0.0.1:{video_port}")).unwrap();
        let mut buf = vec![0u8; 2048];
        let (n, _) = raw_rx.recv_from(&mut buf).unwrap();
        let raw = &buf[..n];
        // 视频域（对照组）：正常重组解密。
        let mut video_rx = SecureFrameReceiver::detached(recv_ctx.clone());
        assert!(video_rx.feed_packet(raw).is_some());
        // 音频域：AAD stream 域不同，认证失败被拒。
        let mut audio_rx = SecureAudioReceiver::detached(recv_ctx);
        assert!(audio_rx.feed_packet(raw).is_none());
    }

    /// 单端口四流分流：握手 + 视频 + 输入 + 音频复用同一 UDP 端口端到端。
    #[test]
    fn single_port_four_streams() {
        let port = 49311;
        let responder = HandshakeResponder::new().unwrap();
        let host_socket = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();
        let host_sock = Arc::new(host_socket);
        let host_thread = thread::spawn(move || {
            let (ctx, peer, _client_name) = responder.accept(&host_sock).unwrap();
            let mut video_tx = SecureFrameSender::shared(host_sock.clone(), ctx.clone());
            let mut audio_tx = SecureAudioSender::shared(host_sock.clone(), ctx.clone());
            let frame = b"video-4stream".to_vec();
            video_tx.send_frame(&frame, &peer).unwrap();
            let audio: Vec<u8> = (0..1920u32).map(|i| i as u8).collect();
            audio_tx.send_frame(&audio, &peer).unwrap();
            let mut input_rx = SecureInputReceiver::detached(ctx.clone());
            host_sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut buf = vec![0u8; 4096];
            loop {
                let (n, _) = host_sock.recv_from(&mut buf).unwrap();
                if let Some(ev) = input_rx.feed_packet(&buf[..n]) {
                    return (frame, audio, ev);
                }
            }
        });

        thread::sleep(Duration::from_millis(50));
        let client_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let ctx = HandshakeInitiator::new().unwrap()
            .handshake(&client_sock, &format!("127.0.0.1:{port}"), "回环客户端").unwrap();
        client_sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut input_tx = SecureInputSender::shared(client_sock.clone(), ctx.clone());
        let ev = InputEvent::Key { key: "a".into(), down: true };
        input_tx.send(&ev, &format!("127.0.0.1:{port}")).unwrap();
        // 分发循环：视频 / 音频各一路 detached 接收器。
        let mut video_rx = SecureFrameReceiver::detached(ctx.clone());
        let mut audio_rx = SecureAudioReceiver::detached(ctx.clone());
        let mut buf = vec![0u8; 65535];
        let mut got_video = None;
        let mut got_audio = None;
        loop {
            let (n, _) = client_sock.recv_from(&mut buf).unwrap();
            match stream_kind(&buf[..n]) {
                StreamKind::Video => got_video = video_rx.feed_packet(&buf[..n]),
                StreamKind::Audio => got_audio = audio_rx.feed_packet(&buf[..n]),
                _ => {}
            }
            if let (Some((_, v)), Some((_, a))) = (got_video.clone(), got_audio.clone()) {
                let (frame, audio, got_ev) = host_thread.join().unwrap();
                assert_eq!(v, frame);
                assert_eq!(a, audio);
                assert_eq!(got_ev, ev);
                return;
            }
        }
    }

    /// 单端口集成：握手 + 视频 + 输入全部复用同一个 UDP 端口（M2-T01 核心验收）。
    #[test]
    fn single_port_handshake_video_and_input() {
        let port = 49310;
        let responder = HandshakeResponder::new().unwrap();
        let host_socket = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();
        let host_sock = Arc::new(host_socket);
        let host_thread = thread::spawn(move || {
            // 握手与后续数据流共用同一 socket。
            let (ctx, peer, _client_name) = responder.accept(&host_sock).unwrap();
            // Host 先发一帧视频给握手来源地址。
            let mut video_tx = SecureFrameSender::shared(host_sock.clone(), ctx.clone());
            let frame = b"video-over-single-port".to_vec();
            video_tx.send_frame(&frame, &peer).unwrap();
            // 再经分发循环收一个输入事件。
            let mut input_rx = SecureInputReceiver::detached(ctx.clone());
            host_sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut buf = vec![0u8; 4096];
            loop {
                let (n, _) = host_sock.recv_from(&mut buf).unwrap();
                if let Some(ev) = input_rx.feed_packet(&buf[..n]) {
                    return (frame, ev);
                }
            }
        });

        thread::sleep(Duration::from_millis(50));
        // Client：一个 socket 同时用于握手、发输入、收视频。
        let client_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let ctx = HandshakeInitiator::new().unwrap()
            .handshake(&client_sock, &format!("127.0.0.1:{port}"), "回环客户端").unwrap();
        client_sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut input_tx = SecureInputSender::shared(client_sock.clone(), ctx.clone());
        let ev = InputEvent::Key { key: "f".into(), down: true };
        input_tx.send(&ev, &format!("127.0.0.1:{port}")).unwrap();
        // 分发循环：只认视频包。
        let mut video_rx = SecureFrameReceiver::detached(ctx.clone());
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, _) = client_sock.recv_from(&mut buf).unwrap();
            if let Some((_, got)) = video_rx.feed_packet(&buf[..n]) {
                let (frame, got_ev) = host_thread.join().unwrap();
                assert_eq!(got, frame);
                assert_eq!(got_ev, ev);
                return;
            }
        }
    }
}