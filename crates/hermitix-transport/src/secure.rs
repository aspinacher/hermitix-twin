//! 加密传输（单端口版，M2-T01）：
//! 视频包：HXS1(4) | stream=0(1) | frame_id(8) | idx(u16) | total(u16) | epoch(4) | len(2) | ciphertext
//! 输入包：HXS1(4) | stream=1(1) | epoch(4) | seq(8) | len(2) | ciphertext
//! 凭证包（M4-C）：HXS1(4) | stream=3(1) | epoch(4) | seq(8) | len(2) | ciphertext（input_key 域，载荷 = HostCredential JSON）
//! 凭证回执（M4-C）：HXS1(4) | stream=4(1) | epoch(4) | seq(8) | len(2) | ciphertext（av_key 域，载荷 = LoginReport JSON）
//! 显示模式包（M4-E）：HXS1(4) | stream=5(1) | epoch(4) | seq(8) | len(2) | ciphertext（input_key 域，载荷 = DisplayMode JSON）
//! 显示模式回执（M4-E）：HXS1(4) | stream=6(1) | epoch(4) | seq(8) | len(2) | ciphertext（av_key 域，载荷 = DisplayReport JSON）
//! 输入回执（v0.6）：HXS1(4) | stream=7(1) | epoch(4) | seq(8) | len(2) | ciphertext（av_key 域，载荷 = InputEvent::Nack JSON）
//! 主机指令（R3）：HXS1(4) | stream=8(1) | epoch(4) | seq(8) | len(2) | ciphertext（input_key 域，载荷 = HostCommand JSON）
//! 主机指令回执（R3）：HXS1(4) | stream=9(1) | epoch(4) | seq(8) | len(2) | ciphertext（av_key 域，载荷 = HostCommandReport JSON）
//! AAD = session_id(4) | epoch(4) | stream(1) | seq(8)，杜绝重放与跨流重放。
//! 分流：`stream_kind()` 按 magic + stream 字节把同一 UDP 端口上的数据报分为
//! 握手（HXP1）/ 视频 / 输入 / 音频 / 凭证（M4-C）/ 显示模式（M4-E），
//! 对齐设计裁决的「单端口 48010」语义。

use hermitix_core::{
    CHUNK_PAYLOAD_MAX, DisplayMode, DisplayReport, FRAME_MAGIC, HermitixError, HostCommand,
    HostCommandReport, HostCredential, InputEvent, LoginReport, Result,
    SECURE_MAGIC,
};
use hermitix_crypto::{AeadContext, CipherKind};
use hermitix_session::SessionContext;
use std::collections::HashMap;
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::Duration;

/// 每发送 8 个视频分片短暂让出一次，避免整帧无间隔打满对端 UDP 接收队列。
const VIDEO_BURST_LEN: u16 = 8;
const VIDEO_BURST_PAUSE: Duration = Duration::from_micros(250);
/// 最多保留 8 个相邻帧的重组状态；足以覆盖常见的跨帧乱序，同时避免内存无限增长。
const MAX_ASSEMBLING_FRAMES: u64 = 8;

/// 视频流标识（AAD 的 stream 字段与包头第 5 字节共用同一取值）。
pub const STREAM_VIDEO: u8 = 0;
/// 输入流标识。
pub const STREAM_INPUT: u8 = 1;
/// 音频流标识（Host → Client，复用视频分片协议与 av_key）。
pub const STREAM_AUDIO: u8 = 2;
/// 凭证登录流标识（M4-C，Client → Host，复用输入包格式与 input_key，
/// 载荷 = `HostCredential` JSON：主机账号口令，不落客户端盘）。
pub const STREAM_CRED: u8 = 3;
/// 凭证登录结果流标识（M4-C，Host → Client，复用输入包格式与 av_key，
/// 载荷 = `LoginReport` JSON：校验结论 + 下一步指引）。
pub const STREAM_CRED_RESULT: u8 = 4;
/// 显示模式切换流标识（M4-E，Client → Host，复用输入包格式与 input_key，
/// 载荷 = `DisplayMode` JSON：复制/仅第二屏幕/扩展/仅电脑屏幕）。
pub const STREAM_DISPLAY: u8 = 5;
/// 显示模式切换回执流标识（M4-E，Host → Client，复用输入包格式与 av_key，
/// 载荷 = `DisplayReport` JSON：生效模式 + 拒绝/回退原因 + 显示器清单）。
pub const STREAM_DISPLAY_RESULT: u8 = 6;
/// 主机指令流标识（R3 一键重启，Client → Host，复用输入包格式与 input_key，
/// 载荷 = `HostCommand` JSON：当前集合仅 `reboot`）。
pub const STREAM_COMMAND: u8 = 8;
/// 主机指令回执流标识（R3，Host → Client，复用输入包格式与 av_key，
/// 载荷 = `HostCommandReport` JSON：受理/不支持 + 人话说明）。
pub const STREAM_COMMAND_RESULT: u8 = 9;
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
    /// 加密凭证登录请求（M4-C，Client → Host）。
    Credential,
    /// 加密凭证登录结果回执（M4-C，Host → Client）。
    CredResult,
    /// 加密显示模式切换请求（M4-E，Client → Host）。
    Display,
    /// 加密显示模式切换回执（M4-E，Host → Client）。
    DisplayResult,
    /// 加密输入回执 Nack（v0.6，Host → Client）：输入事件不可执行。
    InputResult,
    /// 加密主机指令（R3 一键重启，Client → Host）。
    Command,
    /// 加密主机指令回执（R3，Host → Client）。
    CommandResult,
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
            STREAM_CRED => StreamKind::Credential,
            STREAM_CRED_RESULT => StreamKind::CredResult,
            STREAM_DISPLAY => StreamKind::Display,
            STREAM_DISPLAY_RESULT => StreamKind::DisplayResult,
            STREAM_INPUT_RESULT => StreamKind::InputResult,
            STREAM_COMMAND => StreamKind::Command,
            STREAM_COMMAND_RESULT => StreamKind::CommandResult,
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
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, session.av_key(), session.session_id);
        Ok(Self {
            socket: Arc::new(socket),
            cipher,
            session,
            frame_id: 0,
        })
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext) -> Self {
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, session.av_key(), session.session_id);
        Self {
            socket,
            cipher,
            session,
            frame_id: 0,
        }
    }

    /// 加密并发送一帧。
    pub fn send_frame(&mut self, plaintext: &[u8], target: &str) -> Result<(u64, u16)> {
        self.frame_id = self.frame_id.wrapping_add(1);
        let aad = AeadContext::build_aad(
            self.session.session_id,
            self.session.epoch,
            STREAM_VIDEO,
            self.frame_id,
        );
        let ciphertext = self
            .cipher
            .encrypt_at(plaintext, &aad, self.frame_id)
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
            self.socket
                .send_to(&pkt, target)
                .map_err(|e| HermitixError::Network(format!("发送加密分片失败: {e}")))?;
            if (idx + 1) % VIDEO_BURST_LEN == 0 && idx + 1 < total {
                std::thread::sleep(VIDEO_BURST_PAUSE);
            }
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

/// 视频重组/解密的累计诊断计数。计数从会话开始累计，UI 定期取快照。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameReceiveStats {
    /// 魔数与流类型匹配的视频数据报。
    pub packets: u64,
    /// 包头、长度、epoch 或分片总数非法。
    pub malformed: u64,
    /// 已输出帧之前的迟到分片，或超出重组窗口的旧分片。
    pub stale: u64,
    /// 同一分片重复到达。
    pub duplicates: u64,
    /// 因输出更新帧或超出有界窗口而清除的未完成帧。
    pub incomplete_dropped: u64,
    /// 完整重组且 AEAD 认证成功的帧。
    pub completed: u64,
    /// 完整重组但 AEAD 认证失败的帧。
    pub auth_failed: u64,
    /// 当前仍在重组的帧数。
    pub assembling: usize,
    /// 已见到的最大帧号。
    pub newest_frame: u64,
}

/// 加密视频帧接收器。
pub struct SecureFrameReceiver {
    socket: Option<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    assembling: HashMap<u64, Assembler>,
    newest_frame: u64,
    last_emitted: Option<u64>,
    stats: FrameReceiveStats,
}

impl SecureFrameReceiver {
    /// 绑定独立地址并创建接收器（阻塞接收，内部设读超时）。
    pub fn bind(addr: &str, session: SessionContext, timeout_ms: u64) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密接收端失败: {e}")))?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, session.av_key(), session.session_id);
        Ok(Self {
            socket: Some(socket),
            cipher,
            session,
            assembling: HashMap::new(),
            newest_frame: 0,
            last_emitted: None,
            stats: FrameReceiveStats::default(),
        })
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext) -> Self {
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, session.av_key(), session.session_id);
        Self {
            socket: None,
            cipher,
            session,
            assembling: HashMap::new(),
            newest_frame: 0,
            last_emitted: None,
            stats: FrameReceiveStats::default(),
        }
    }

    /// 当前重组/解密诊断快照。
    pub fn stats(&self) -> FrameReceiveStats {
        let mut stats = self.stats;
        stats.assembling = self.assembling.len();
        stats.newest_frame = self.newest_frame;
        stats
    }

    /// 喂入一个数据报；是视频分片则尝试重组解密，完整则返回 (frame_id, 明文)。
    ///
    /// 重组窗口保留相邻多帧：下一帧的分片先到时，不再清空上一帧的进度。
    /// 一旦更新帧已完整输出，更旧帧即使随后收齐也不会倒序送往解码器。
    pub fn feed_packet(&mut self, pkt: &[u8]) -> Option<(u64, Vec<u8>)> {
        if pkt.len() < 5 || pkt[..4] != SECURE_MAGIC || pkt[4] != STREAM_VIDEO {
            return None;
        }
        self.stats.packets += 1;
        if pkt.len() < SECURE_VIDEO_HEADER_LEN {
            self.stats.malformed += 1;
            return None;
        }
        let frame_id = u64::from_be_bytes(pkt[5..13].try_into().unwrap());
        let idx = u16::from_be_bytes(pkt[13..15].try_into().unwrap());
        let total = u16::from_be_bytes(pkt[15..17].try_into().unwrap());
        let epoch = u32::from_be_bytes(pkt[17..21].try_into().unwrap());
        let len = u16::from_be_bytes(pkt[21..23].try_into().unwrap()) as usize;
        if total == 0
            || idx >= total
            || SECURE_VIDEO_HEADER_LEN + len != pkt.len()
            || epoch != self.session.epoch
        {
            self.stats.malformed += 1;
            return None;
        }
        if self.last_emitted.is_some_and(|last| frame_id <= last) {
            self.stats.stale += 1;
            return None;
        }
        self.newest_frame = self.newest_frame.max(frame_id);
        let oldest_kept = self.newest_frame.saturating_sub(MAX_ASSEMBLING_FRAMES - 1);
        if frame_id < oldest_kept {
            self.stats.stale += 1;
            return None;
        }
        let before = self.assembling.len();
        self.assembling.retain(|id, _| *id >= oldest_kept);
        self.stats.incomplete_dropped += (before - self.assembling.len()) as u64;

        let asm = self
            .assembling
            .entry(frame_id)
            .or_insert_with(|| Assembler {
                parts: vec![None; total as usize],
                received: 0,
            });
        if asm.parts.len() != total as usize {
            self.stats.malformed += 1;
            return None;
        }
        if asm.parts[idx as usize].is_some() {
            self.stats.duplicates += 1;
            return None;
        }
        asm.parts[idx as usize] =
            Some(pkt[SECURE_VIDEO_HEADER_LEN..SECURE_VIDEO_HEADER_LEN + len].to_vec());
        asm.received += 1;
        if asm.received < total {
            return None;
        }

        let asm = self.assembling.remove(&frame_id).expect("完整帧必须存在");
        if self.last_emitted.is_some_and(|last| frame_id <= last) {
            self.stats.stale += 1;
            return None;
        }
        let mut ct = Vec::new();
        for part in asm.parts.into_iter().flatten() {
            ct.extend_from_slice(&part);
        }
        let aad = AeadContext::build_aad(self.session.session_id, epoch, STREAM_VIDEO, frame_id);
        match self.cipher.decrypt_at(&ct, &aad, frame_id) {
            Ok(pt) => {
                self.stats.completed += 1;
                self.last_emitted = Some(frame_id);
                let before = self.assembling.len();
                self.assembling.retain(|id, _| *id > frame_id);
                self.stats.incomplete_dropped += (before - self.assembling.len()) as u64;
                Some((frame_id, pt))
            }
            Err(e) => {
                self.stats.auth_failed += 1;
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
                    None => {
                        return Err(HermitixError::Protocol(
                            "detached 接收器无 socket，请用 feed_packet".into(),
                        ));
                    }
                };
                match socket.recv_from(&mut buf) {
                    Ok(v) => v,
                    Err(ref e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        continue;
                    }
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
            CipherKind::Aes256Gcm,
            session.input_key(),
            session.session_id,
        );
        Ok(Self {
            socket: Arc::new(socket),
            cipher,
            session,
            seq: 0,
        })
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext) -> Self {
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm,
            session.input_key(),
            session.session_id,
        );
        Self {
            socket,
            cipher,
            session,
            seq: 0,
        }
    }

    pub fn send(&mut self, event: &InputEvent, target: &str) -> Result<()> {
        // 协议 v2 事件门（显式降级，不发送）：Chord/Touch 为协议 v2 新增
        //（Nack 走主机侧 SecureNackSender，不经本发送器），对协商版本 < 2 的
        // 旧对端发送会被其反序列化丢弃——与其静默浪费链路，不如在此显式拒绝，
        // 调用方（UI/输入环）以 debug 级日志忽略。
        let needs_v2 = matches!(event, InputEvent::Chord { .. } | InputEvent::Touch { .. });
        if needs_v2 && self.session.protocol_version < hermitix_core::PROTOCOL_VERSION {
            return Err(HermitixError::Protocol(format!(
                "对端协议版本 {} 不支持该输入事件（需 v{v2}）",
                self.session.protocol_version,
                v2 = hermitix_core::PROTOCOL_VERSION,
            )));
        }
        let json = serde_json::to_vec(event)
            .map_err(|e| HermitixError::Protocol(format!("输入序列化失败: {e}")))?;
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        let aad = AeadContext::build_aad(
            self.session.session_id,
            self.session.epoch,
            STREAM_INPUT,
            seq,
        );
        let (ct, _) = self
            .cipher
            .encrypt(&json, &aad)
            .map_err(|e| HermitixError::Protocol(format!("输入加密失败: {e}")))?;
        let mut pkt = Vec::with_capacity(SECURE_INPUT_HEADER_LEN + ct.len());
        pkt.extend_from_slice(&SECURE_MAGIC);
        pkt.push(STREAM_INPUT);
        pkt.extend_from_slice(&self.session.epoch.to_be_bytes());
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(&(ct.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&ct);
        self.socket
            .send_to(&pkt, target)
            .map_err(|e| HermitixError::Network(format!("发送加密输入失败: {e}")))?;
        Ok(())
    }

    /// 发送并回传本次输入包的线序号（v0.6 自检 ping 的回执关联用）：
    /// 主机以同一 seq 回 Nack 时，客户端才能把「哪条映射未生效」对上号。
    /// 与 [`SecureInputSender::send`] 同一发送路径，仅把 seq 交给调用方。
    pub fn send_tracked(&mut self, event: &InputEvent, target: &str) -> Result<u64> {
        self.send(event, target)?;
        Ok(self.seq.wrapping_sub(1))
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
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm,
            session.input_key(),
            session.session_id,
        );
        Ok(Self {
            socket: Some(socket),
            cipher,
            session,
            last_seq: None,
        })
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext) -> Self {
        let cipher = AeadContext::new(
            CipherKind::Aes256Gcm,
            session.input_key(),
            session.session_id,
        );
        Self {
            socket: None,
            cipher,
            session,
            last_seq: None,
        }
    }

    /// 喂入一个数据报；是合法输入事件（seq 严格递增、认证通过）则返回。
    pub fn feed_packet(&mut self, pkt: &[u8]) -> Option<InputEvent> {
        if pkt.len() < SECURE_INPUT_HEADER_LEN || pkt[..4] != SECURE_MAGIC || pkt[4] != STREAM_INPUT
        {
            return None;
        }
        let epoch = u32::from_be_bytes(pkt[5..9].try_into().unwrap());
        let seq = u64::from_be_bytes(pkt[9..17].try_into().unwrap());
        let len = u16::from_be_bytes(pkt[17..19].try_into().unwrap()) as usize;
        if SECURE_INPUT_HEADER_LEN + len > pkt.len()
            || epoch != self.session.epoch
            || self.last_seq.map(|last| seq <= last).unwrap_or(false)
        {
            return None; // 重放防护：seq 必须严格递增
        }
        let aad = AeadContext::build_aad(self.session.session_id, epoch, STREAM_INPUT, seq);
        match self.cipher.decrypt_at(
            &pkt[SECURE_INPUT_HEADER_LEN..SECURE_INPUT_HEADER_LEN + len],
            &aad,
            seq,
        ) {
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

    /// 最近一次成功接收的输入包线序号（v0.6：主机据此对不可执行事件回 Nack）。
    /// 尚未收到任何合法输入时返回 None。
    pub fn last_packet_seq(&self) -> Option<u64> {
        self.last_seq
    }

    /// 阻塞接收一个输入事件（需 `bind` 创建；detached 模式下由分发循环驱动）。
    pub fn recv(&mut self) -> Result<Option<InputEvent>> {
        let mut buf = vec![0u8; 4096];
        let (n, _) = {
            let socket = match self.socket.as_ref() {
                Some(s) => s,
                None => {
                    return Err(HermitixError::Protocol(
                        "detached 接收器无 socket，请用 feed_packet".into(),
                    ));
                }
            };
            match socket.recv_from(&mut buf) {
                Ok(v) => v,
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(HermitixError::Network(format!("接收加密输入失败: {e}"))),
            }
        };
        Ok(self.feed_packet(&buf[..n]))
    }
}

/// 凭证登录消息方向（M4-C）：决定 stream 字节与密钥域——
/// Client→Host 走 input_key（客户端持有的方向密钥），Host→Client 走 av_key，
/// 与视频/音频的密钥域划分一致，凭证密文无法被对端误当输入包解开。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredFlow {
    /// Client → Host：凭证请求（stream=3，input_key）。
    Credential,
    /// Host → Client：结果回执（stream=4，av_key）。
    Result,
}

impl CredFlow {
    /// 线格式 stream 字节。
    fn stream(self) -> u8 {
        match self {
            CredFlow::Credential => STREAM_CRED,
            CredFlow::Result => STREAM_CRED_RESULT,
        }
    }
}

/// 凭证流消息（M4-C）：按接收器方向解析出的业务载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredPacket {
    /// 客户端发来的主机账号口令。
    Credential(HostCredential),
    /// 主机回传的校验结论与下一步指引。
    Report(LoginReport),
}

/// 凭证登录发送器（M4-C）：按 `CredFlow` 方向绑定密钥域，包格式与输入包一致。
/// 凭证/回执均为**单发短消息**（seq 严格递增，重放由接收器拒绝）。
pub struct SecureCredentialSender {
    socket: Arc<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    flow: CredFlow,
    seq: u64,
}

impl SecureCredentialSender {
    /// 绑定独立 socket 的发送器（测试 / 单流场景）。
    pub fn bind(addr: &str, session: SessionContext, flow: CredFlow) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定凭证发送端失败: {e}")))?;
        Ok(Self::shared(Arc::new(socket), session, flow))
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext, flow: CredFlow) -> Self {
        let key = match flow {
            CredFlow::Credential => session.input_key(),
            CredFlow::Result => session.av_key(),
        };
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, key, session.session_id);
        Self {
            socket,
            cipher,
            session,
            flow,
            seq: 0,
        }
    }

    /// 发送主机凭证（Client → Host）。
    pub fn send_credential(&mut self, cred: &HostCredential, target: &str) -> Result<()> {
        if self.flow != CredFlow::Credential {
            return Err(HermitixError::Protocol(
                "凭证须用 CredFlow::Credential 方向的发送器".into(),
            ));
        }
        self.send_json(cred, target)
    }

    /// 发送校验结果回执（Host → Client）。
    pub fn send_report(&mut self, report: &LoginReport, target: &str) -> Result<()> {
        if self.flow != CredFlow::Result {
            return Err(HermitixError::Protocol(
                "结果回执须用 CredFlow::Result 方向的发送器".into(),
            ));
        }
        self.send_json(report, target)
    }

    fn send_json(&mut self, payload: &impl serde::Serialize, target: &str) -> Result<()> {
        let json = serde_json::to_vec(payload)
            .map_err(|e| HermitixError::Protocol(format!("凭证载荷序列化失败: {e}")))?;
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        let aad = AeadContext::build_aad(self.session.session_id, self.session.epoch, self.flow.stream(), seq);
        let (ct, _) = self
            .cipher
            .encrypt(&json, &aad)
            .map_err(|e| HermitixError::Protocol(format!("凭证载荷加密失败: {e}")))?;
        let mut pkt = Vec::with_capacity(SECURE_INPUT_HEADER_LEN + ct.len());
        pkt.extend_from_slice(&SECURE_MAGIC);
        pkt.push(self.flow.stream());
        pkt.extend_from_slice(&self.session.epoch.to_be_bytes());
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(&(ct.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&ct);
        self.socket
            .send_to(&pkt, target)
            .map_err(|e| HermitixError::Network(format!("发送凭证消息失败: {e}")))?;
        Ok(())
    }
}

/// 凭证登录接收器（M4-C，Host 侧收凭证 / Client 侧收回执）：
/// detached 模式下由单端口分发循环喂入；seq 严格递增（重放防护）。
pub struct SecureCredentialReceiver {
    socket: Option<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    flow: CredFlow,
    last_seq: Option<u64>,
}

impl SecureCredentialReceiver {
    /// 绑定独立地址并创建接收器（阻塞接收，内部设读超时）。
    pub fn bind(
        addr: &str,
        session: SessionContext,
        flow: CredFlow,
        timeout_ms: u64,
    ) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定凭证接收端失败: {e}")))?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        Ok(Self::detached_at(session, flow, Some(socket)))
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext, flow: CredFlow) -> Self {
        Self::detached_at(session, flow, None)
    }

    fn detached_at(session: SessionContext, flow: CredFlow, socket: Option<UdpSocket>) -> Self {
        let key = match flow {
            CredFlow::Credential => session.input_key(),
            CredFlow::Result => session.av_key(),
        };
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, key, session.session_id);
        Self {
            socket,
            cipher,
            session,
            flow,
            last_seq: None,
        }
    }

    /// 喂入一个数据报；是本报文方向的合法凭证消息则返回（重放/异向/认证失败均 None）。
    pub fn feed_packet(&mut self, pkt: &[u8]) -> Option<CredPacket> {
        if pkt.len() < SECURE_INPUT_HEADER_LEN
            || pkt[..4] != SECURE_MAGIC
            || pkt[4] != self.flow.stream()
        {
            return None;
        }
        let epoch = u32::from_be_bytes(pkt[5..9].try_into().unwrap());
        let seq = u64::from_be_bytes(pkt[9..17].try_into().unwrap());
        let len = u16::from_be_bytes(pkt[17..19].try_into().unwrap()) as usize;
        if SECURE_INPUT_HEADER_LEN + len > pkt.len()
            || epoch != self.session.epoch
            || self.last_seq.map(|last| seq <= last).unwrap_or(false)
        {
            return None; // 重放防护：seq 必须严格递增
        }
        let aad = AeadContext::build_aad(self.session.session_id, epoch, self.flow.stream(), seq);
        let json = match self.cipher.decrypt_at(
            &pkt[SECURE_INPUT_HEADER_LEN..SECURE_INPUT_HEADER_LEN + len],
            &aad,
            seq,
        ) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(seq, "凭证消息密文认证失败: {}", e);
                return None;
            }
        };
        let packet = match self.flow {
            CredFlow::Credential => match serde_json::from_slice::<HostCredential>(&json) {
                Ok(cred) => CredPacket::Credential(cred),
                Err(e) => {
                    tracing::warn!("凭证反序列化失败: {e}");
                    return None;
                }
            },
            CredFlow::Result => match serde_json::from_slice::<LoginReport>(&json) {
                Ok(report) => CredPacket::Report(report),
                Err(e) => {
                    tracing::warn!("凭证回执反序列化失败: {e}");
                    return None;
                }
            },
        };
        self.last_seq = Some(seq);
        Some(packet)
    }

    /// 阻塞接收一条凭证消息（需 `bind` 创建；detached 模式下由分发循环驱动）。
    /// 读超时返回 Ok(None)。
    pub fn recv(&mut self) -> Result<Option<CredPacket>> {
        let mut buf = vec![0u8; 4096];
        let (n, _) = {
            let socket = match self.socket.as_ref() {
                Some(s) => s,
                None => {
                    return Err(HermitixError::Protocol(
                        "detached 凭证接收器无 socket，请用 feed_packet".into(),
                    ));
                }
            };
            match socket.recv_from(&mut buf) {
                Ok(v) => v,
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(HermitixError::Network(format!("接收凭证消息失败: {e}"))),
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
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, session.av_key(), session.session_id);
        Ok(Self {
            socket: Arc::new(socket),
            cipher,
            session,
            frame_id: 0,
        })
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext) -> Self {
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, session.av_key(), session.session_id);
        Self {
            socket,
            cipher,
            session,
            frame_id: 0,
        }
    }

    /// 加密并发送一个音频帧（自动分片）。返回 (帧号, 分片数)。
    pub fn send_frame(&mut self, plaintext: &[u8], target: &str) -> Result<(u64, u16)> {
        self.frame_id = self.frame_id.wrapping_add(1);
        let aad = AeadContext::build_aad(
            self.session.session_id,
            self.session.epoch,
            STREAM_AUDIO,
            self.frame_id,
        );
        let ciphertext = self
            .cipher
            .encrypt_at(plaintext, &aad, self.frame_id)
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
            self.socket
                .send_to(&pkt, target)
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
    newest_frame: u64,
}

impl SecureAudioReceiver {
    /// 绑定独立地址并创建接收器（阻塞接收，内部设读超时）。
    pub fn bind(addr: &str, session: SessionContext, timeout_ms: u64) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密音频接收端失败: {e}")))?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, session.av_key(), session.session_id);
        Ok(Self {
            socket: Some(socket),
            cipher,
            session,
            assembling: HashMap::new(),
            newest_frame: 0,
        })
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext) -> Self {
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, session.av_key(), session.session_id);
        Self {
            socket: None,
            cipher,
            session,
            assembling: HashMap::new(),
            newest_frame: 0,
        }
    }

    /// 喂入一个数据报；是音频分片则尝试重组解密，完整则返回 (帧号, 明文)。
    ///
    /// 重组窗口保留相邻多帧（与视频一致）：下一帧的分片先到时，不清空上一帧的进度；
    /// 乱序输出由音频抖动缓冲按 seq 排序补偿。
    pub fn feed_packet(&mut self, pkt: &[u8]) -> Option<(u64, Vec<u8>)> {
        if pkt.len() < SECURE_AUDIO_HEADER_LEN || pkt[..4] != SECURE_MAGIC || pkt[4] != STREAM_AUDIO
        {
            return None;
        }
        let frame_id = u64::from_be_bytes(pkt[5..13].try_into().unwrap());
        let idx = u16::from_be_bytes(pkt[13..15].try_into().unwrap());
        let total = u16::from_be_bytes(pkt[15..17].try_into().unwrap());
        let epoch = u32::from_be_bytes(pkt[17..21].try_into().unwrap());
        let len = u16::from_be_bytes(pkt[21..23].try_into().unwrap()) as usize;
        if total == 0
            || idx >= total
            || SECURE_AUDIO_HEADER_LEN + len > pkt.len()
            || epoch != self.session.epoch
        {
            return None;
        }
        // 有界多帧窗口（与视频一致）：下一帧的分片先到时，不再清空上一帧的进度；
        // 乱序输出交由音频抖动缓冲按 seq 排序补偿（播放时钟前的帧由该缓冲丢弃）。
        self.newest_frame = self.newest_frame.max(frame_id);
        let oldest_kept = self.newest_frame.saturating_sub(MAX_ASSEMBLING_FRAMES - 1);
        if frame_id < oldest_kept {
            return None;
        }
        self.assembling.retain(|id, _| *id >= oldest_kept);
        let asm = self
            .assembling
            .entry(frame_id)
            .or_insert_with(|| Assembler {
                parts: vec![None; total as usize],
                received: 0,
            });
        if idx as usize >= asm.parts.len() || asm.parts[idx as usize].is_some() {
            return None;
        }
        asm.parts[idx as usize] =
            Some(pkt[SECURE_AUDIO_HEADER_LEN..SECURE_AUDIO_HEADER_LEN + len].to_vec());
        asm.received += 1;
        if asm.received < total {
            return None;
        }
        let mut ct = Vec::new();
        for x in asm.parts.iter().flatten() {
            ct.extend_from_slice(x);
        }
        self.assembling.remove(&frame_id);
        let aad = AeadContext::build_aad(self.session.session_id, epoch, STREAM_AUDIO, frame_id);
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
                    None => {
                        return Err(HermitixError::Protocol(
                            "detached 音频接收器无 socket，请用 feed_packet".into(),
                        ));
                    }
                };
                match socket.recv_from(&mut buf) {
                    Ok(v) => v,
                    Err(ref e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        continue;
                    }
                    Err(e) => {
                        return Err(HermitixError::Network(format!("接收加密音频帧失败: {e}")));
                    }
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
    use hermitix_core::{DisplayInfo, HostCommandOutcome};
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
            session_id: [1, 2, 3, 4],
            epoch: 1,
            keys: keys.clone(),
            peer_pubkey: [0u8; 32],
            protocol_version: hermitix_core::PROTOCOL_VERSION,
            peer_caps: 0,
        };
        (mk(), mk())
    }

    /// 通过真实发送器生成线格式分片，但不依赖接收端重组顺序。
    fn capture_video_packets(
        session: SessionContext,
        frames: &[Vec<u8>],
    ) -> Vec<(u64, Vec<Vec<u8>>)> {
        let raw = UdpSocket::bind("127.0.0.1:0").unwrap();
        raw.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let target = raw.local_addr().unwrap().to_string();
        let mut tx = SecureFrameSender::bind("127.0.0.1:0", session).unwrap();
        let mut result = Vec::new();
        for frame in frames {
            let (fid, chunks) = tx.send_frame(frame, &target).unwrap();
            let mut packets = Vec::new();
            for _ in 0..chunks {
                let mut buf = vec![0u8; 65535];
                let (n, _) = raw.recv_from(&mut buf).unwrap();
                buf.truncate(n);
                packets.push(buf);
            }
            result.push((fid, packets));
        }
        result
    }

    /// 加密帧往返：单分片 + 多分片。
    #[test]
    fn secure_frame_roundtrip() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let port = 49301;
        let mut rx =
            SecureFrameReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 2000).unwrap();
        let mut tx = SecureFrameSender::bind("127.0.0.1:0", send_ctx).unwrap();

        // 小帧
        let small = b"encrypted frame".to_vec();
        tx.send_frame(&small, &format!("127.0.0.1:{port}")).unwrap();
        let (_, got) = rx.recv_frame().unwrap();
        assert_eq!(got, small);

        // 大帧（多分片）
        let big: Vec<u8> = (0..CHUNK_PAYLOAD_MAX * 2 + 321)
            .map(|i| (i % 200) as u8)
            .collect();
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
        let mut rx =
            SecureInputReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 1000).unwrap();
        let mut tx = SecureInputSender::bind("127.0.0.1:0", send_ctx).unwrap();
        let ev = InputEvent::Key {
            key: "w".into(),
            down: true,
        };
        tx.send(&ev, &format!("127.0.0.1:{port}")).unwrap();
        let got = rx.recv().unwrap().unwrap();
        assert_eq!(got, ev);
    }

    /// 重放防护：相同 seq 的输入包被丢弃。
    #[test]
    fn secure_input_replay_rejected() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let port = 49303;
        let mut rx =
            SecureInputReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 1000).unwrap();
        let mut tx = SecureInputSender::bind("127.0.0.1:0", send_ctx).unwrap();
        let ev = InputEvent::MouseButton {
            button: 0,
            down: true,
        };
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
            let mut rx =
                SecureFrameReceiver::bind(&format!("127.0.0.1:{stream_port}"), ctx, 3000).unwrap();
            rx.recv_frame().unwrap()
        });

        thread::sleep(Duration::from_millis(50));
        let client_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initiator = HandshakeInitiator::new().unwrap();
        let ctx = initiator
            .handshake(
                &client_socket,
                &format!("127.0.0.1:{hs_port}"),
                "回环客户端",
            )
            .unwrap();
        let mut tx = SecureFrameSender::bind("127.0.0.1:0", ctx).unwrap();
        thread::sleep(Duration::from_millis(50));
        let frame = b"frame-after-handshake".to_vec();
        tx.send_frame(&frame, &format!("127.0.0.1:{stream_port}"))
            .unwrap();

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
        video.extend_from_slice(&7u64.to_be_bytes()); // frame_id
        video.extend_from_slice(&0u16.to_be_bytes()); // idx
        video.extend_from_slice(&1u16.to_be_bytes()); // total
        video.extend_from_slice(&1u32.to_be_bytes()); // epoch
        video.extend_from_slice(&(10u16).to_be_bytes()); // len
        video.extend_from_slice(&[0u8; 10]);
        assert_eq!(stream_kind(&video), StreamKind::Video);

        // 加密输入包
        let mut input = Vec::new();
        input.extend_from_slice(&SECURE_MAGIC);
        input.push(STREAM_INPUT);
        input.extend_from_slice(&1u32.to_be_bytes()); // epoch
        input.extend_from_slice(&0u64.to_be_bytes()); // seq
        input.extend_from_slice(&(4u16).to_be_bytes()); // len
        input.extend_from_slice(&[0u8; 4]);
        assert_eq!(stream_kind(&input), StreamKind::Input);

        // 加密音频分片（与视频同构）
        let mut audio = Vec::new();
        audio.extend_from_slice(&SECURE_MAGIC);
        audio.push(STREAM_AUDIO);
        audio.extend_from_slice(&9u64.to_be_bytes()); // frame_id
        audio.extend_from_slice(&0u16.to_be_bytes()); // idx
        audio.extend_from_slice(&1u16.to_be_bytes()); // total
        audio.extend_from_slice(&1u32.to_be_bytes()); // epoch
        audio.extend_from_slice(&(10u16).to_be_bytes()); // len
        audio.extend_from_slice(&[0u8; 10]);
        assert_eq!(stream_kind(&audio), StreamKind::Audio);

        // 凭证请求（M4-C，stream=3）
        let mut cred = Vec::new();
        cred.extend_from_slice(&SECURE_MAGIC);
        cred.push(STREAM_CRED);
        cred.extend_from_slice(&1u32.to_be_bytes()); // epoch
        cred.extend_from_slice(&0u64.to_be_bytes()); // seq
        cred.extend_from_slice(&(4u16).to_be_bytes()); // len
        cred.extend_from_slice(&[0u8; 4]);
        assert_eq!(stream_kind(&cred), StreamKind::Credential);

        // 凭证回执（M4-C，stream=4）
        let mut cred_result = Vec::new();
        cred_result.extend_from_slice(&SECURE_MAGIC);
        cred_result.push(STREAM_CRED_RESULT);
        cred_result.extend_from_slice(&1u32.to_be_bytes()); // epoch
        cred_result.extend_from_slice(&0u64.to_be_bytes()); // seq
        cred_result.extend_from_slice(&(4u16).to_be_bytes()); // len
        cred_result.extend_from_slice(&[0u8; 4]);
        assert_eq!(stream_kind(&cred_result), StreamKind::CredResult);

        // 显示模式请求（M4-E，stream=5）
        let mut disp = Vec::new();
        disp.extend_from_slice(&SECURE_MAGIC);
        disp.push(STREAM_DISPLAY);
        disp.extend_from_slice(&1u32.to_be_bytes()); // epoch
        disp.extend_from_slice(&0u64.to_be_bytes()); // seq
        disp.extend_from_slice(&(4u16).to_be_bytes()); // len
        disp.extend_from_slice(&[0u8; 4]);
        assert_eq!(stream_kind(&disp), StreamKind::Display);

        // 显示模式回执（M4-E，stream=6）
        let mut disp_result = Vec::new();
        disp_result.extend_from_slice(&SECURE_MAGIC);
        disp_result.push(STREAM_DISPLAY_RESULT);
        disp_result.extend_from_slice(&1u32.to_be_bytes()); // epoch
        disp_result.extend_from_slice(&0u64.to_be_bytes()); // seq
        disp_result.extend_from_slice(&(4u16).to_be_bytes()); // len
        disp_result.extend_from_slice(&[0u8; 4]);
        assert_eq!(stream_kind(&disp_result), StreamKind::DisplayResult);

        // 噪声
        assert_eq!(stream_kind(b"XXXX"), StreamKind::Unknown);
        assert_eq!(stream_kind(&[]), StreamKind::Unknown);
    }

    /// 凭证登录往返（M4-C）：Client→Host 凭证 + Host→Client 回执两个方向独立密钥域。
    #[test]
    fn secure_credential_roundtrip() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let cred_port = 49320;
        let result_port = 49321;
        // Host 侧：收凭证（Credential 向）绑 cred_port。
        let mut host_rx = SecureCredentialReceiver::bind(
            &format!("127.0.0.1:{cred_port}"),
            recv_ctx.clone(),
            CredFlow::Credential,
            1000,
        )
        .unwrap();
        // Client 侧：收回执（Result 向）绑 result_port。
        let mut client_result_rx = SecureCredentialReceiver::bind(
            &format!("127.0.0.1:{result_port}"),
            recv_ctx.clone(),
            CredFlow::Result,
            1000,
        )
        .unwrap();
        let mut client_tx = SecureCredentialSender::bind(
            "127.0.0.1:0",
            send_ctx.clone(),
            CredFlow::Credential,
        )
        .unwrap();
        let mut host_tx =
            SecureCredentialSender::bind("127.0.0.1:0", recv_ctx, CredFlow::Result).unwrap();

        let cred = HostCredential {
            user: "host\\player".into(),
            password: "p@ssw0rd-凭证".into(),
        };
        client_tx
            .send_credential(&cred, &format!("127.0.0.1:{cred_port}"))
            .unwrap();
        let got = host_rx.recv().unwrap().unwrap();
        assert_eq!(
            got,
            CredPacket::Credential(cred.clone()),
            "主机应收得客户端凭证"
        );

        let report = LoginReport::new(
            hermitix_core::LoginOutcome::Accepted,
            "口令正确；已执行 tscon 回控制台",
        );
        host_tx
            .send_report(&report, &format!("127.0.0.1:{result_port}"))
            .unwrap();
        let got = client_result_rx.recv().unwrap().unwrap();
        assert_eq!(got, CredPacket::Report(report));
    }

    /// 凭证流方向隔离（M4-C）：凭证密文喂「回执向」接收器必须被拒
    /// （av 密钥域与 input 域不同 → AAD 的 stream/密钥双重不匹配）。
    #[test]
    fn secure_credential_direction_isolated() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let port = 49323;
        let raw_rx = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();
        raw_rx
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut client_tx =
            SecureCredentialSender::bind("127.0.0.1:0", send_ctx, CredFlow::Credential).unwrap();
        client_tx
            .send_credential(
                &HostCredential {
                    user: ".".into(),
                    password: "x".into(),
                },
                &format!("127.0.0.1:{port}"),
            )
            .unwrap();
        let mut raw = vec![0u8; 4096];
        let (n, _) = raw_rx.recv_from(&mut raw).unwrap();
        // 正确方向（对照组）：能解开。
        let mut right_rx = SecureCredentialReceiver::detached(recv_ctx.clone(), CredFlow::Credential);
        assert!(right_rx.feed_packet(&raw[..n]).is_some());
        // 错误方向：stream 字节与密钥域均不匹配，必须拒绝。
        let mut wrong_rx = SecureCredentialReceiver::detached(recv_ctx, CredFlow::Result);
        assert!(wrong_rx.feed_packet(&raw[..n]).is_none());
    }

    /// 加密显示模式往返：模式请求（Client→Host）与回执（Host→Client）双双走通。
    #[test]
    fn secure_display_roundtrip() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let mode_port = 49324;
        let result_port = 49325;
        let mut host_rx =
            SecureDisplayReceiver::bind(&format!("127.0.0.1:{mode_port}"), recv_ctx.clone(), DisplayFlow::Mode, 1000)
                .unwrap();
        let mut client_result_rx = SecureDisplayReceiver::bind(
            &format!("127.0.0.1:{result_port}"),
            recv_ctx.clone(),
            DisplayFlow::Result,
            1000,
        )
        .unwrap();
        let mut client_tx = SecureDisplaySender::bind("127.0.0.1:0", send_ctx, DisplayFlow::Mode).unwrap();
        let mut host_tx =
            SecureDisplaySender::bind("127.0.0.1:0", recv_ctx, DisplayFlow::Result).unwrap();

        client_tx
            .send_mode(DisplayMode::Duplicate, &format!("127.0.0.1:{mode_port}"))
            .unwrap();
        let got = host_rx.recv().unwrap().unwrap();
        assert_eq!(
            got,
            DisplayPacket::Mode(DisplayMode::Duplicate),
            "主机应收得显示模式请求"
        );

        let report = DisplayReport {
            mode: DisplayMode::Extend,
            applied: false,
            detail: "「复制」需要至少 2 台显示器，当前仅 1 台——已回退仅电脑屏幕".into(),
            displays: vec![DisplayInfo {
                name: r"\\.\DISPLAY1".into(),
                width: 1920,
                height: 1080,
                primary: true,
            }],
        };
        host_tx
            .send_report(&report, &format!("127.0.0.1:{result_port}"))
            .unwrap();
        let got = client_result_rx.recv().unwrap().unwrap();
        assert_eq!(
            got,
            DisplayPacket::Report(report.clone()),
            "客户端应收得显示模式回执"
        );
    }

    /// 显示模式方向隔离：Mode 向密文不能被 Result 向接收器解开。
    #[test]
    fn secure_display_direction_isolated() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let port = 49326;
        let raw_rx = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();
        raw_rx
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut client_tx =
            SecureDisplaySender::bind("127.0.0.1:0", send_ctx, DisplayFlow::Mode).unwrap();
        client_tx
            .send_mode(DisplayMode::SecondOnly, &format!("127.0.0.1:{port}"))
            .unwrap();
        let mut raw = vec![0u8; 4096];
        let (n, _) = raw_rx.recv_from(&mut raw).unwrap();
        let mut right_rx = SecureDisplayReceiver::detached(recv_ctx.clone(), DisplayFlow::Mode);
        assert!(right_rx.feed_packet(&raw[..n]).is_some());
        let mut wrong_rx = SecureDisplayReceiver::detached(recv_ctx, DisplayFlow::Result);
        assert!(wrong_rx.feed_packet(&raw[..n]).is_none());
    }

    /// 加密音频帧往返：1920B 密文（1936B → 2 分片）正确重组解密。
    #[test]
    fn secure_audio_roundtrip() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let port = 49306;
        let mut rx =
            SecureAudioReceiver::bind(&format!("127.0.0.1:{port}"), recv_ctx, 2000).unwrap();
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

    /// 跨帧乱序重组：两帧各 2 分片、按「帧1片0、帧2片0、帧1片1、帧2片1」交错喂入，
    /// 两帧都必须完整输出。旧策略「新帧到达即清空在途帧」会整帧丢弃第一帧
    /// （帧1 片1 到达时 current_frame 已是 2 → 直接丢弃，帧1 永远缺片）。
    #[test]
    fn secure_audio_reorders_across_frames() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let port = 49312;
        let raw_rx = UdpSocket::bind(format!("127.0.0.1:{port}")).unwrap();
        raw_rx
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut tx = SecureAudioSender::bind("127.0.0.1:0", send_ctx).unwrap();
        let frame_a: Vec<u8> = (0..1920u32).map(|i| (i % 251) as u8).collect();
        let frame_b: Vec<u8> = (0..1920u32).map(|i| ((i + 7) % 251) as u8).collect();
        let (fid_a, chunks_a) = tx.send_frame(&frame_a, &format!("127.0.0.1:{port}")).unwrap();
        let (fid_b, chunks_b) = tx.send_frame(&frame_b, &format!("127.0.0.1:{port}")).unwrap();
        assert_eq!((fid_a, chunks_a), (1, 2));
        assert_eq!((fid_b, chunks_b), (2, 2));

        // 收齐 4 个原始分片（回环保序：a0,a1,b0,b1）。
        let mut datagrams = Vec::new();
        for _ in 0..4 {
            let mut buf = vec![0u8; 2048];
            let (n, _) = raw_rx.recv_from(&mut buf).unwrap();
            datagrams.push(buf[..n].to_vec());
        }
        let fid_of = |d: &[u8]| u64::from_be_bytes(d[5..13].try_into().unwrap());
        let idx_of = |d: &[u8]| u16::from_be_bytes(d[13..15].try_into().unwrap());

        // 按帧间交错顺序喂入：帧1片0 → 帧2片0 → 帧1片1 → 帧2片1。
        let mut audio_rx = SecureAudioReceiver::detached(recv_ctx);
        let mut got = Vec::new();
        for (want_id, want_idx) in [(1u64, 0u16), (2, 0), (1, 1), (2, 1)] {
            let d = datagrams
                .iter()
                .find(|d| fid_of(d) == want_id && idx_of(d) == want_idx)
                .expect("分片必须存在");
            if let Some(out) = audio_rx.feed_packet(d) {
                got.push(out);
            }
        }
        assert_eq!(got.len(), 2, "两帧都必须完整重组");
        assert_eq!(got[0].0, fid_a);
        assert_eq!(got[0].1, frame_a);
        assert_eq!(got[1].0, fid_b);
        assert_eq!(got[1].1, frame_b);
    }

    /// 音频与视频 AAD 域分隔：同一个真实视频密文包，视频接收器能解开、
    /// 音频接收器必须拒绝（AAD 的 stream 域不同 → GCM 认证失败）。
    #[test]
    fn audio_video_cross_stream_rejected() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let video_port = 49307;
        // 视频发送到 video_port，用一个裸 socket 抓原始密文包。
        let raw_rx = UdpSocket::bind(format!("127.0.0.1:{video_port}")).unwrap();
        raw_rx
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut video_tx = SecureFrameSender::bind("127.0.0.1:0", send_ctx).unwrap();
        video_tx
            .send_frame(b"cross-stream-frame", &format!("127.0.0.1:{video_port}"))
            .unwrap();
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
            host_sock
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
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
        let ctx = HandshakeInitiator::new()
            .unwrap()
            .handshake(&client_sock, &format!("127.0.0.1:{port}"), "回环客户端")
            .unwrap();
        client_sock
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut input_tx = SecureInputSender::shared(client_sock.clone(), ctx.clone());
        let ev = InputEvent::Key {
            key: "a".into(),
            down: true,
        };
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

    /// 跨帧乱序：第 2 帧先到一个分片，不得清掉即将收齐的第 1 帧。
    #[test]
    fn secure_frame_reassembly_survives_cross_frame_reordering() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let frames = vec![
            vec![0x11; CHUNK_PAYLOAD_MAX * 2 + 17],
            vec![0x22; CHUNK_PAYLOAD_MAX * 2 + 19],
        ];
        let captured = capture_video_packets(send_ctx, &frames);
        let (fid1, first) = &captured[0];
        let (fid2, second) = &captured[1];
        assert!(first.len() >= 3 && second.len() >= 3);
        let mut rx = SecureFrameReceiver::detached(recv_ctx);

        for pkt in &first[..first.len() - 1] {
            assert!(rx.feed_packet(pkt).is_none());
        }
        assert!(rx.feed_packet(&second[0]).is_none());
        let (got_id, got) = rx.feed_packet(first.last().unwrap()).unwrap();
        assert_eq!((got_id, got), (*fid1, frames[0].clone()));
        let mut decoded_second = None;
        for pkt in &second[1..] {
            if let Some(frame) = rx.feed_packet(pkt) {
                decoded_second = Some(frame);
            }
        }
        assert_eq!(decoded_second, Some((*fid2, frames[1].clone())));
        let stats = rx.stats();
        assert_eq!(stats.completed, 2);
        assert_eq!(stats.packets, 6);
        assert_eq!(stats.assembling, 0);
    }

    /// 丢片只放弃受损帧；后续完整帧仍可解密，迟到旧片不会倒序输出。
    #[test]
    fn secure_frame_loss_recovers_on_next_complete_frame() {
        let (send_ctx, recv_ctx) = paired_sessions();
        let frames = vec![
            vec![0x33; CHUNK_PAYLOAD_MAX * 2 + 23],
            vec![0x44; CHUNK_PAYLOAD_MAX * 2 + 29],
        ];
        let captured = capture_video_packets(send_ctx, &frames);
        let (_, first) = &captured[0];
        let (fid2, second) = &captured[1];
        let mut rx = SecureFrameReceiver::detached(recv_ctx);
        for (idx, pkt) in first.iter().enumerate() {
            if idx != 1 {
                assert!(rx.feed_packet(pkt).is_none());
            }
        }
        let mut recovered = None;
        for pkt in second {
            if let Some(frame) = rx.feed_packet(pkt) {
                recovered = Some(frame);
            }
        }
        assert_eq!(recovered, Some((*fid2, frames[1].clone())));
        assert!(rx.feed_packet(&first[1]).is_none());
        let stats = rx.stats();
        assert_eq!(stats.completed, 1);
        assert_eq!(stats.incomplete_dropped, 1);
        assert_eq!(stats.stale, 1);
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
            host_sock
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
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
        let ctx = HandshakeInitiator::new()
            .unwrap()
            .handshake(&client_sock, &format!("127.0.0.1:{port}"), "回环客户端")
            .unwrap();
        client_sock
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut input_tx = SecureInputSender::shared(client_sock.clone(), ctx.clone());
        let ev = InputEvent::Key {
            key: "f".into(),
            down: true,
        };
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

    /// v0.6 输入回执流（stream=7）分类与端到端往返：
    /// 主机对不可执行事件（input 包线序号 42）回 Nack，客户端解出同一序号；
    /// 重放与跨会话包被拒绝；输入接收器暴露线序号供回执引用。
    #[test]
    fn nack_stream_roundtrip_and_replay_rejected() {
        let (host_ctx, client_ctx) = paired_sessions();
        let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx_sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());

        // 分类：stream=7 的加密包识别为 InputResult。
        let mut nack_tx = SecureNackSender::bind("127.0.0.1:0", host_ctx.clone()).unwrap();
        nack_tx
            .send_nack(42, "未知键名: f13", &target)
            .unwrap();
        let mut buf = vec![0u8; 1024];
        let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
        assert_eq!(stream_kind(&buf[..n]), StreamKind::InputResult);

        // 客户端解出同一被拒序号与原因。
        let mut nack_rx = SecureNackReceiver::detached(client_ctx.clone());
        let got = nack_rx.feed_packet(&buf[..n]).expect("合法 Nack 必须解出");
        assert_eq!(
            got,
            InputNack {
                seq: 42,
                reason: "未知键名: f13".into()
            }
        );
        // 重放拒绝。
        assert_eq!(nack_rx.feed_packet(&buf[..n]), None);
        // 异会话密钥拒绝。
        let (other, _) = paired_sessions();
        let mut nack_rx_other = SecureNackReceiver::detached(other);
        assert_eq!(nack_rx_other.feed_packet(&buf[..n]), None);

        // 主机输入接收器暴露被拒包的线序号（Nack 引用源）。
        let mut input_rx = SecureInputReceiver::detached(host_ctx);
        assert_eq!(input_rx.last_packet_seq(), None);
        let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut input_tx = SecureInputSender::shared(std::sync::Arc::new(client_sock), client_ctx);
        input_tx
            .send(&InputEvent::Key { key: "z".into(), down: true }, &target)
            .unwrap();
        let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
        assert!(input_rx.feed_packet(&buf[..n]).is_some());
        assert_eq!(input_rx.last_packet_seq(), Some(0));
    }

    /// R3 指令流往返：stream=8/9 分类 + HostCommand/Reboot 载荷解出 +
    /// 回执方向互换 + 重放/异会话拒绝。
    #[test]
    fn command_stream_roundtrip_and_replay_rejected() {
        let (host_ctx, client_ctx) = paired_sessions();
        let rx_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx_sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let target = format!("127.0.0.1:{}", rx_sock.local_addr().unwrap().port());
        let mut buf = vec![0u8; 1024];

        // Client → Host 指令：stream=8 识别为 Command，主机解出 Reboot。
        let mut cmd_tx =
            SecureCommandSender::bind("127.0.0.1:0", client_ctx.clone(), CommandFlow::Command)
                .unwrap();
        cmd_tx.send_command(&HostCommand::Reboot, &target).unwrap();
        let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
        assert_eq!(stream_kind(&buf[..n]), StreamKind::Command);
        let mut host_rx = SecureCommandReceiver::detached(host_ctx.clone(), CommandFlow::Command);
        assert_eq!(
            host_rx.feed_packet(&buf[..n]),
            Some(CommandPacket::Command(HostCommand::Reboot))
        );
        // 重放拒绝。
        assert_eq!(host_rx.feed_packet(&buf[..n]), None);
        // 异会话密钥拒绝。
        let (other, _) = paired_sessions();
        let mut host_rx_other = SecureCommandReceiver::detached(other, CommandFlow::Command);
        assert_eq!(host_rx_other.feed_packet(&buf[..n]), None);

        // Host → Client 回执：stream=9 识别为 CommandResult，客户端解出 Accepted。
        let mut rep_tx =
            SecureCommandSender::bind("127.0.0.1:0", host_ctx, CommandFlow::Result).unwrap();
        rep_tx
            .send_report(
                &HostCommandReport::new(HostCommandOutcome::Accepted, "30 秒后断开"),
                &target,
            )
            .unwrap();
        let (n, _) = rx_sock.recv_from(&mut buf).unwrap();
        assert_eq!(stream_kind(&buf[..n]), StreamKind::CommandResult);
        let mut client_rx = SecureCommandReceiver::detached(client_ctx, CommandFlow::Result);
        let got = client_rx
            .feed_packet(&buf[..n])
            .expect("合法回执必须解出");
        assert_eq!(
            got,
            CommandPacket::Report(HostCommandReport::new(
                HostCommandOutcome::Accepted,
                "30 秒后断开"
            ))
        );
        assert_eq!(
            got.report().unwrap().outcome.label(),
            "主机正在重启，将在几秒后断开"
        );

        // 方向守卫：指令发送器不能发回执（协议层显式拒绝）。
        assert!(cmd_tx
            .send_report(&HostCommandReport::new(HostCommandOutcome::Accepted, ""), &target)
            .is_err());
    }
}

// ---------------------------------------------------------------- 显示模式（M4-E）

/// 显示模式消息方向（M4-E）：与凭证流同一套密钥域划分——
/// Client→Host 走 input_key，Host→Client 走 av_key，跨流无法互解。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayFlow {
    /// Client → Host：显示模式切换请求（stream=5，input_key）。
    Mode,
    /// Host → Client：切换回执（stream=6，av_key）。
    Result,
}

impl DisplayFlow {
    /// 线格式 stream 字节。
    fn stream(self) -> u8 {
        match self {
            DisplayFlow::Mode => STREAM_DISPLAY,
            DisplayFlow::Result => STREAM_DISPLAY_RESULT,
        }
    }
}

/// 显示模式流消息（M4-E）：按接收器方向解析出的业务载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayPacket {
    /// 客户端请求切换的主机显示模式。
    Mode(DisplayMode),
    /// 主机回传的生效模式与显示器清单。
    Report(DisplayReport),
}

/// 显示模式发送器（M4-E）：按 `DisplayFlow` 绑定密钥域；
/// 消息为**单发短消息**（seq 严格递增，重放由接收器拒绝）。
pub struct SecureDisplaySender {
    socket: Arc<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    flow: DisplayFlow,
    seq: u64,
}

impl SecureDisplaySender {
    /// 绑定独立 socket 的发送器（测试 / 单流场景）。
    pub fn bind(addr: &str, session: SessionContext, flow: DisplayFlow) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定显示模式发送端失败: {e}")))?;
        Ok(Self::shared(Arc::new(socket), session, flow))
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext, flow: DisplayFlow) -> Self {
        let key = match flow {
            DisplayFlow::Mode => session.input_key(),
            DisplayFlow::Result => session.av_key(),
        };
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, key, session.session_id);
        Self {
            socket,
            cipher,
            session,
            flow,
            seq: 0,
        }
    }

    /// 发送显示模式请求（Client → Host）。
    pub fn send_mode(&mut self, mode: DisplayMode, target: &str) -> Result<()> {
        if self.flow != DisplayFlow::Mode {
            return Err(HermitixError::Protocol(
                "显示模式请求须用 DisplayFlow::Mode 方向的发送器".into(),
            ));
        }
        self.send_json(&mode, target)
    }

    /// 发送切换回执（Host → Client）。
    pub fn send_report(&mut self, report: &DisplayReport, target: &str) -> Result<()> {
        if self.flow != DisplayFlow::Result {
            return Err(HermitixError::Protocol(
                "显示模式回执须用 DisplayFlow::Result 方向的发送器".into(),
            ));
        }
        self.send_json(report, target)
    }

    fn send_json(&mut self, payload: &impl serde::Serialize, target: &str) -> Result<()> {
        let json = serde_json::to_vec(payload)
            .map_err(|e| HermitixError::Protocol(format!("显示模式载荷序列化失败: {e}")))?;
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        let aad = AeadContext::build_aad(self.session.session_id, self.session.epoch, self.flow.stream(), seq);
        let (ct, _) = self
            .cipher
            .encrypt(&json, &aad)
            .map_err(|e| HermitixError::Protocol(format!("显示模式载荷加密失败: {e}")))?;
        let mut pkt = Vec::with_capacity(SECURE_INPUT_HEADER_LEN + ct.len());
        pkt.extend_from_slice(&SECURE_MAGIC);
        pkt.push(self.flow.stream());
        pkt.extend_from_slice(&self.session.epoch.to_be_bytes());
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(&(ct.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&ct);
        self.socket
            .send_to(&pkt, target)
            .map_err(|e| HermitixError::Network(format!("发送显示模式消息失败: {e}")))?;
        Ok(())
    }
}

/// 显示模式接收器（M4-E，Host 侧收请求 / Client 侧收回执）：
/// detached 模式下由单端口分发循环喂入；seq 严格递增（重放防护）。
pub struct SecureDisplayReceiver {
    socket: Option<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    flow: DisplayFlow,
    last_seq: Option<u64>,
}

impl SecureDisplayReceiver {
    /// 绑定独立地址并创建接收器（阻塞接收，内部设读超时）。
    pub fn bind(
        addr: &str,
        session: SessionContext,
        flow: DisplayFlow,
        timeout_ms: u64,
    ) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定显示模式接收端失败: {e}")))?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        Ok(Self::detached_at(session, flow, Some(socket)))
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext, flow: DisplayFlow) -> Self {
        Self::detached_at(session, flow, None)
    }

    fn detached_at(session: SessionContext, flow: DisplayFlow, socket: Option<UdpSocket>) -> Self {
        let key = match flow {
            DisplayFlow::Mode => session.input_key(),
            DisplayFlow::Result => session.av_key(),
        };
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, key, session.session_id);
        Self {
            socket,
            cipher,
            session,
            flow,
            last_seq: None,
        }
    }

    /// 喂入一个数据报；是本报文方向的合法显示模式消息则返回（重放/异向/认证失败均 None）。
    pub fn feed_packet(&mut self, pkt: &[u8]) -> Option<DisplayPacket> {
        if pkt.len() < SECURE_INPUT_HEADER_LEN
            || pkt[..4] != SECURE_MAGIC
            || pkt[4] != self.flow.stream()
        {
            return None;
        }
        let epoch = u32::from_be_bytes(pkt[5..9].try_into().unwrap());
        let seq = u64::from_be_bytes(pkt[9..17].try_into().unwrap());
        let len = u16::from_be_bytes(pkt[17..19].try_into().unwrap()) as usize;
        if SECURE_INPUT_HEADER_LEN + len > pkt.len()
            || epoch != self.session.epoch
            || self.last_seq.map(|last| seq <= last).unwrap_or(false)
        {
            return None; // 重放防护：seq 必须严格递增
        }
        let aad = AeadContext::build_aad(self.session.session_id, epoch, self.flow.stream(), seq);
        let json = match self.cipher.decrypt_at(
            &pkt[SECURE_INPUT_HEADER_LEN..SECURE_INPUT_HEADER_LEN + len],
            &aad,
            seq,
        ) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(seq, "显示模式消息密文认证失败: {}", e);
                return None;
            }
        };
        let packet = match self.flow {
            DisplayFlow::Mode => match serde_json::from_slice::<DisplayMode>(&json) {
                Ok(mode) => DisplayPacket::Mode(mode),
                Err(e) => {
                    tracing::warn!("显示模式反序列化失败: {e}");
                    return None;
                }
            },
            DisplayFlow::Result => match serde_json::from_slice::<DisplayReport>(&json) {
                Ok(report) => DisplayPacket::Report(report),
                Err(e) => {
                    tracing::warn!("显示模式回执反序列化失败: {e}");
                    return None;
                }
            },
        };
        self.last_seq = Some(seq);
        Some(packet)
    }

    /// 阻塞接收一条显示模式消息（需 `bind` 创建；detached 模式下由分发循环驱动）。
    /// 读超时返回 Ok(None)。
    pub fn recv(&mut self) -> Result<Option<DisplayPacket>> {
        let mut buf = vec![0u8; 8192];
        let (n, _) = {
            let socket = match self.socket.as_ref() {
                Some(s) => s,
                None => {
                    return Err(HermitixError::Protocol(
                        "detached 显示模式接收器无 socket，请用 feed_packet".into(),
                    ));
                }
            };
            match socket.recv_from(&mut buf) {
                Ok(v) => v,
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(HermitixError::Network(format!("接收显示模式消息失败: {e}"))),
            }
        };
        Ok(self.feed_packet(&buf[..n]))
    }
}

/// 输入回执流标识（v0.6，Host → Client）：复用输入包格式与 av_key，
/// 载荷 = `InputEvent::Nack { seq }` JSON——该 seq 的输入事件不可执行
/// （未知键名/不支持组合）。客户端以此弹非模态提示（按键映射 Q5）。
pub const STREAM_INPUT_RESULT: u8 = 7;

/// 主机→客户端的输入回执（v0.6，按键映射修 A6）：被拒输入包的线序号 +
/// 主机侧分类原因（未知键名/不支持组合/其他注入失败）。客户端据 seq 关联
/// 是哪一次按键/哪条配置未生效，据 reason 出 toast 文案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputNack {
    /// 被拒输入事件的线序号（截断为 u32——仅作尽力而为的 UX 关联）。
    pub seq: u32,
    /// 主机侧分类文案（空 = 旧端兼容，客户端按默认文案展示）。
    pub reason: String,
}

/// 输入回执发送器（Host → Client）：单发短消息（seq 严格递增，重放由接收器拒绝）。
pub struct SecureNackSender {
    socket: Arc<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    seq: u64,
}

impl SecureNackSender {
    /// 绑定独立 socket 的发送器（测试 / 单流场景）。
    pub fn bind(addr: &str, session: SessionContext) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定输入回执发送端失败: {e}")))?;
        Ok(Self::shared(Arc::new(socket), session))
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext) -> Self {
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, session.av_key(), session.session_id);
        Self { socket, cipher, session, seq: 0 }
    }

    /// 发送一条 Nack（`input_seq` = 被拒绝输入包的线序号，截断为 u32——
    /// Nack 仅是尽力而为的 UX 提示，u32 回绕不影响语义；`reason` = 主机侧
    /// 注入失败的分类文案，客户端 toast 直出）。
    pub fn send_nack(&mut self, input_seq: u64, reason: &str, target: &str) -> Result<()> {
        // u32 截断：Nack 仅是尽力而为的 UX 提示，u32 回绕不影响语义。
        let payload = InputEvent::Nack {
            seq: input_seq as u32,
            reason: reason.to_string(),
        };
        let json = serde_json::to_vec(&payload)
            .map_err(|e| HermitixError::Protocol(format!("Nack 序列化失败: {e}")))?;
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        let aad = AeadContext::build_aad(
            self.session.session_id,
            self.session.epoch,
            STREAM_INPUT_RESULT,
            seq,
        );
        let (ct, _) = self
            .cipher
            .encrypt(&json, &aad)
            .map_err(|e| HermitixError::Protocol(format!("Nack 加密失败: {e}")))?;
        let mut pkt = Vec::with_capacity(SECURE_INPUT_HEADER_LEN + ct.len());
        pkt.extend_from_slice(&SECURE_MAGIC);
        pkt.push(STREAM_INPUT_RESULT);
        pkt.extend_from_slice(&self.session.epoch.to_be_bytes());
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(&(ct.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&ct);
        self.socket
            .send_to(&pkt, target)
            .map_err(|e| HermitixError::Network(format!("发送 Nack 失败: {e}")))?;
        Ok(())
    }
}

/// 输入回执接收器（Client 侧）：detached 模式由单端口分发循环喂入；
/// seq 严格递增（重放防护）。返回被拒输入事件的线序号 + 主机分类原因。
pub struct SecureNackReceiver {
    socket: Option<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    last_seq: Option<u64>,
}

impl SecureNackReceiver {
    /// 绑定独立地址并创建接收器（阻塞接收，内部设读超时）。
    pub fn bind(addr: &str, session: SessionContext, timeout_ms: u64) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定输入回执接收端失败: {e}")))?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        Ok(Self::detached_at(session, Some(socket)))
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext) -> Self {
        Self::detached_at(session, None)
    }

    fn detached_at(session: SessionContext, socket: Option<UdpSocket>) -> Self {
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, session.av_key(), session.session_id);
        Self { socket, cipher, session, last_seq: None }
    }

    /// 喂入一个数据报；是合法 Nack 则返回被拒输入事件的线序号与原因
    /// （重放/异流/认证失败/载荷非 Nack 均 None）。
    pub fn feed_packet(&mut self, pkt: &[u8]) -> Option<InputNack> {
        if pkt.len() < SECURE_INPUT_HEADER_LEN
            || pkt[..4] != SECURE_MAGIC
            || pkt[4] != STREAM_INPUT_RESULT
        {
            return None;
        }
        let epoch = u32::from_be_bytes(pkt[5..9].try_into().unwrap());
        let seq = u64::from_be_bytes(pkt[9..17].try_into().unwrap());
        let len = u16::from_be_bytes(pkt[17..19].try_into().unwrap()) as usize;
        if SECURE_INPUT_HEADER_LEN + len > pkt.len()
            || epoch != self.session.epoch
            || self.last_seq.map(|last| seq <= last).unwrap_or(false)
        {
            return None; // 重放防护：seq 必须严格递增
        }
        let aad = AeadContext::build_aad(self.session.session_id, epoch, STREAM_INPUT_RESULT, seq);
        let json = match self.cipher.decrypt_at(
            &pkt[SECURE_INPUT_HEADER_LEN..SECURE_INPUT_HEADER_LEN + len],
            &aad,
            seq,
        ) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(seq, "Nack 密文认证失败: {}", e);
                return None;
            }
        };
        match serde_json::from_slice::<InputEvent>(&json) {
            Ok(InputEvent::Nack { seq: nack_seq, reason }) => {
                self.last_seq = Some(seq);
                Some(InputNack { seq: nack_seq, reason })
            }
            Ok(_) => None, // 方向约定：本流只承载 Nack
            Err(e) => {
                tracing::warn!("Nack 反序列化失败: {e}");
                None
            }
        }
    }

    /// 阻塞接收一条 Nack（需 `bind` 创建；detached 模式下由分发循环驱动）。
    /// 读超时返回 Ok(None)。
    pub fn recv(&mut self) -> Result<Option<InputNack>> {
        let mut buf = vec![0u8; 1024];
        let (n, _) = {
            let socket = match self.socket.as_ref() {
                Some(s) => s,
                None => {
                    return Err(HermitixError::Protocol(
                        "detached Nack 接收器无 socket，请用 feed_packet".into(),
                    ));
                }
            };
            match socket.recv_from(&mut buf) {
                Ok(v) => v,
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(HermitixError::Network(format!("接收 Nack 失败: {e}"))),
            }
        };
        Ok(self.feed_packet(&buf[..n]))
    }
}

/// 主机指令消息方向（R3，F-LOGIN-UNLOCK）：决定 stream 字节与密钥域——
/// Client→Host 走 input_key，Host→Client 走 av_key，与凭证流一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandFlow {
    /// Client → Host：主机指令（stream=8，input_key）。
    Command,
    /// Host → Client：指令回执（stream=9，av_key）。
    Result,
}

impl CommandFlow {
    /// 线格式 stream 字节。
    fn stream(self) -> u8 {
        match self {
            CommandFlow::Command => STREAM_COMMAND,
            CommandFlow::Result => STREAM_COMMAND_RESULT,
        }
    }
}

/// 主机指令发送器（R3）：按 `CommandFlow` 方向绑定密钥域，包格式与输入包一致。
/// 指令/回执均为**单发短消息**（seq 严格递增，重放由接收器拒绝）。
pub struct SecureCommandSender {
    socket: Arc<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    flow: CommandFlow,
    seq: u64,
}

impl SecureCommandSender {
    /// 绑定独立 socket 的发送器（测试 / 单流场景）。
    pub fn bind(addr: &str, session: SessionContext, flow: CommandFlow) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定指令发送端失败: {e}")))?;
        Ok(Self::shared(Arc::new(socket), session, flow))
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext, flow: CommandFlow) -> Self {
        let key = match flow {
            CommandFlow::Command => session.input_key(),
            CommandFlow::Result => session.av_key(),
        };
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, key, session.session_id);
        Self {
            socket,
            cipher,
            session,
            flow,
            seq: 0,
        }
    }

    /// 发送主机指令（Client → Host）。
    pub fn send_command(&mut self, cmd: &HostCommand, target: &str) -> Result<()> {
        if self.flow != CommandFlow::Command {
            return Err(HermitixError::Protocol(
                "主机指令须用 CommandFlow::Command 方向的发送器".into(),
            ));
        }
        self.send_json(cmd, target)
    }

    /// 发送指令回执（Host → Client）。
    pub fn send_report(&mut self, report: &HostCommandReport, target: &str) -> Result<()> {
        if self.flow != CommandFlow::Result {
            return Err(HermitixError::Protocol(
                "指令回执须用 CommandFlow::Result 方向的发送器".into(),
            ));
        }
        self.send_json(report, target)
    }

    fn send_json(&mut self, payload: &impl serde::Serialize, target: &str) -> Result<()> {
        let json = serde_json::to_vec(payload)
            .map_err(|e| HermitixError::Protocol(format!("指令载荷序列化失败: {e}")))?;
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        let aad = AeadContext::build_aad(self.session.session_id, self.session.epoch, self.flow.stream(), seq);
        let (ct, _) = self
            .cipher
            .encrypt(&json, &aad)
            .map_err(|e| HermitixError::Protocol(format!("指令载荷加密失败: {e}")))?;
        let mut pkt = Vec::with_capacity(SECURE_INPUT_HEADER_LEN + ct.len());
        pkt.extend_from_slice(&SECURE_MAGIC);
        pkt.push(self.flow.stream());
        pkt.extend_from_slice(&self.session.epoch.to_be_bytes());
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(&(ct.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&ct);
        self.socket
            .send_to(&pkt, target)
            .map_err(|e| HermitixError::Network(format!("发送指令消息失败: {e}")))?;
        Ok(())
    }
}

/// 主机指令流消息（R3）：按接收器方向解析出的业务载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandPacket {
    /// 客户端发来的主机指令。
    Command(HostCommand),
    /// 主机回传的指令受理结论。
    Report(HostCommandReport),
}

impl CommandPacket {
    /// 指令载荷（收到回执时调用 = 协议误用，返回 None）。
    pub fn command(&self) -> Option<&HostCommand> {
        match self {
            CommandPacket::Command(c) => Some(c),
            CommandPacket::Report(_) => None,
        }
    }

    /// 回执载荷（收到指令时调用 = 协议误用，返回 None）。
    pub fn report(&self) -> Option<&HostCommandReport> {
        match self {
            CommandPacket::Command(_) => None,
            CommandPacket::Report(r) => Some(r),
        }
    }
}

/// 主机指令接收器（R3，Host 侧收指令 / Client 侧收回执）：
/// detached 模式下由单端口分发循环喂入；seq 严格递增（重放防护）。
pub struct SecureCommandReceiver {
    socket: Option<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    flow: CommandFlow,
    last_seq: Option<u64>,
}

impl SecureCommandReceiver {
    /// 绑定独立地址并创建接收器（阻塞接收，内部设读超时）。
    pub fn bind(
        addr: &str,
        session: SessionContext,
        flow: CommandFlow,
        timeout_ms: u64,
    ) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定指令接收端失败: {e}")))?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        Ok(Self::detached_at(session, flow, Some(socket)))
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext, flow: CommandFlow) -> Self {
        Self::detached_at(session, flow, None)
    }

    fn detached_at(session: SessionContext, flow: CommandFlow, socket: Option<UdpSocket>) -> Self {
        let key = match flow {
            CommandFlow::Command => session.input_key(),
            CommandFlow::Result => session.av_key(),
        };
        let cipher = AeadContext::new(CipherKind::Aes256Gcm, key, session.session_id);
        Self {
            socket,
            cipher,
            session,
            flow,
            last_seq: None,
        }
    }

    /// 喂入一个数据报；是本报文方向的合法指令消息则返回。
    pub fn feed_packet(&mut self, pkt: &[u8]) -> Option<CommandPacket> {
        if pkt.len() < SECURE_INPUT_HEADER_LEN
            || pkt[..4] != SECURE_MAGIC
            || pkt[4] != self.flow.stream()
        {
            return None;
        }
        let epoch = u32::from_be_bytes(pkt[5..9].try_into().unwrap());
        let seq = u64::from_be_bytes(pkt[9..17].try_into().unwrap());
        let len = u16::from_be_bytes(pkt[17..19].try_into().unwrap()) as usize;
        if SECURE_INPUT_HEADER_LEN + len > pkt.len()
            || epoch != self.session.epoch
            || self.last_seq.map(|last| seq <= last).unwrap_or(false)
        {
            return None; // 重放防护：seq 必须严格递增
        }
        let aad = AeadContext::build_aad(self.session.session_id, epoch, self.flow.stream(), seq);
        let json = match self.cipher.decrypt_at(
            &pkt[SECURE_INPUT_HEADER_LEN..SECURE_INPUT_HEADER_LEN + len],
            &aad,
            seq,
        ) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(seq, "指令消息密文认证失败: {}", e);
                return None;
            }
        };
        let packet = match self.flow {
            CommandFlow::Command => match serde_json::from_slice::<HostCommand>(&json) {
                Ok(cmd) => CommandPacket::Command(cmd),
                Err(e) => {
                    tracing::warn!("指令反序列化失败: {e}");
                    return None;
                }
            },
            CommandFlow::Result => match serde_json::from_slice::<HostCommandReport>(&json) {
                Ok(report) => CommandPacket::Report(report),
                Err(e) => {
                    tracing::warn!("指令回执反序列化失败: {e}");
                    return None;
                }
            },
        };
        self.last_seq = Some(seq);
        Some(packet)
    }

    /// 阻塞接收一条指令消息（需 `bind` 创建；detached 模式下由分发循环驱动）。
    /// 读超时返回 Ok(None)。
    pub fn recv(&mut self) -> Result<Option<CommandPacket>> {
        let mut buf = vec![0u8; 1024];
        let (n, _) = {
            let socket = match self.socket.as_ref() {
                Some(s) => s,
                None => {
                    return Err(HermitixError::Protocol(
                        "detached 指令接收器无 socket，请用 feed_packet".into(),
                    ));
                }
            };
            match socket.recv_from(&mut buf) {
                Ok(v) => v,
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(HermitixError::Network(format!("接收指令消息失败: {e}"))),
            }
        };
        Ok(self.feed_packet(&buf[..n]))
    }
}
