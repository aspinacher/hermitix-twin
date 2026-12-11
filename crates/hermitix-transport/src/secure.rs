//! 加密传输（单端口版，M2-T01）：
//! 视频包：HXS1(4) | stream=0(1) | frame_id(8) | idx(u16) | total(u16) | epoch(4) | len(2) | ciphertext
//! 输入包：HXS1(4) | stream=1(1) | epoch(4) | seq(8) | len(2) | ciphertext
//! 显示模式包（M4-E）：HXS1(4) | stream=3(1) | epoch(4) | seq(8) | len(2) | ciphertext（input_key 域，载荷 = DisplayMode JSON）
//! 显示模式回执（M4-E）：HXS1(4) | stream=4(1) | epoch(4) | seq(8) | len(2) | ciphertext（av_key 域，载荷 = DisplayReport JSON）
//! 输入回执（v0.6）：HXS1(4) | stream=5(1) | epoch(4) | seq(8) | len(2) | ciphertext（av_key 域，载荷 = InputEvent::Nack JSON）
//! 主机指令（R3）：HXS1(4) | stream=6(1) | epoch(4) | seq(8) | len(2) | ciphertext（input_key 域，载荷 = HostCommand JSON）
//! 主机指令回执（R3）：HXS1(4) | stream=7(1) | epoch(4) | seq(8) | len(2) | ciphertext（av_key 域，载荷 = HostCommandReport JSON）
//! AAD = session_id(4) | epoch(4) | stream(1) | seq(8)，杜绝重放与跨流重放。
//! （v0.12.0：凭证流 3/4 随凭证登录移除，显示/指令/回执流依次前移——收发两端同版本发布。）
//! 分流：`stream_kind()` 按 magic + stream 字节把同一 UDP 端口上的数据报分为
//! 握手（HXP1）/ 视频 / 输入 / 音频 / 凭证（M4-C）/ 显示模式（M4-E），
//! 对齐设计裁决的「单端口 48010」语义。

use self::rotation::EpochAnomaly;

/// **载荷长度守卫** ✓：把 `len as u16` 的**静默截断**改成显式报错 ✓。
///
/// 为什么必须守 ✓：所有加密流的包头都是 `len(2)`（u16 ✓）✓ → 载荷超过 65,535 字节时
/// `as u16` 会**静默截断** ✗ → 包头写的是一个错长度、后面却挂着更长的密文 ✓ → 对端按错
/// 长度解包 → **协议错位**（后续包全部解析失败 ✗）✓。本仓既有同类守卫 ✓（`lib.rs` 的
/// 输入事件 ✓ / `audio.rs` 的分片数 ✓）→ 本函数把口径收成一处 ✓ 三处遗漏点已接入 ✓。
///
/// 边界 ✓：`u16::MAX` 本身**合法** ✓（不误报 ✓）；`+1` 即报错 ✓ 并说清是哪个载荷 ✓。
pub(crate) fn len_as_u16(len: usize, what: &str) -> Result<u16> {
    if len > u16::MAX as usize {
        return Err(HermitixError::Protocol(format!(
            "{what}过大（{len} 字节 > u16 上限 65535）——拒绝发出错长度的包"
        )));
    }
    Ok(len as u16)
}

use self::replay::replay_policy_for_stream;
use hermitix_core::{
    DisplayMode, DisplayReport, HermitixError, HostCommand, HostCommandReport, InputEvent,
    RekeyAck, ReplayWindow, Result, CHUNK_PAYLOAD_MAX, FRAME_MAGIC, SECURE_MAGIC,
};
use hermitix_crypto::AeadContext;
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
/// 显示模式切换流标识（M4-E，Client → Host，复用输入包格式与 input_key，
/// 载荷 = `DisplayMode` JSON：复制/仅第二屏幕/扩展/仅电脑屏幕）。
pub const STREAM_DISPLAY: u8 = 3;
/// 显示模式切换回执流标识（M4-E，Host → Client，复用输入包格式与 av_key，
/// 载荷 = `DisplayReport` JSON：生效模式 + 拒绝/回退原因 + 显示器清单）。
pub const STREAM_DISPLAY_RESULT: u8 = 4;
/// 主机指令流标识（R3 一键重启，Client → Host，复用输入包格式与 input_key，
/// 载荷 = `HostCommand` JSON：当前集合仅 `reboot`）。
pub const STREAM_COMMAND: u8 = 6;
/// 主机指令回执流标识（R3，Host → Client，复用输入包格式与 av_key，
/// 载荷 = `HostCommandReport` JSON：受理/不支持 + 人话说明）。
pub const STREAM_COMMAND_RESULT: u8 = 7;
/// 输入回执流标识（v0.6，Host → Client，复用输入包格式与 av_key，
/// 载荷 = `InputEvent::Nack` JSON：主机注入失败的原因与 seq）。
pub const STREAM_INPUT_RESULT: u8 = 5;
const SECURE_VIDEO_HEADER_LEN: usize = 4 + 1 + 8 + 2 + 2 + 4 + 2; // 23

/// **非 panic 的大端读数助手** ✓（2026-12-12 增设 ✓）。
///
/// 为什么需要 ✓：收包解析原先写 `pkt[5..9].try_into().unwrap()` ✓ —— 目前**有长度守卫兜底**
/// 所以不会炸 ✓；但这是**攻击者可控输入上的 panic 点** ✓：将来谁加字段忘了同步守卫 ✓
/// 恶意包一触即 panic ✗。改为 `Option` 助手 ✓：位数不对就 `None` ✓ **守卫漂移也炸不起来** ✓
///（fail-safe ✓ 与 R-76 的长度守卫同思路 ✓）✓。
#[inline]
pub(crate) fn be_u16(b: &[u8]) -> Option<u16> {
    let a: [u8; 2] = b.try_into().ok()?;
    Some(u16::from_be_bytes(a))
}

#[inline]
pub(crate) fn be_u32(b: &[u8]) -> Option<u32> {
    let a: [u8; 4] = b.try_into().ok()?;
    Some(u32::from_be_bytes(a))
}

#[inline]
pub(crate) fn be_u64(b: &[u8]) -> Option<u64> {
    let a: [u8; 8] = b.try_into().ok()?;
    Some(u64::from_be_bytes(a))
}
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
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    frame_id: u64,
}

impl SecureFrameSender {
    /// 当前纪元（协议 §10 的纪元切换 ✓）。
    pub fn epoch(&self) -> u32 {
        self.current_epoch
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 协议 §10：**切换到新纪元与新密钥**。
    ///
    /// 顺序要紧 ✓：先换钥（旧钥降为「上一把」✓，窗口内仍可解乱序包 ✓），
    /// 再翻纪元 ✓ → 在途的旧包仍用**旧纪元 + 旧钥**（自洽 ✓）→ 对端的
    /// 纪元窗口 ✓ + 旧钥兜底 ✓ 正好接住 ✓。
    pub fn switch_to(&mut self, new_epoch: u32, new_key: [u8; 32], grace: std::time::Duration) {
        // 先记住旧纪元（窗口要开给**旧**纪元 ✓，不是新纪元 ✗）。
        let _previous = self.epoch();
        self.cipher.rotate_key(new_key, grace);
        self.current_epoch
            .store(new_epoch, std::sync::atomic::Ordering::Release);
    }

    /// 绑定独立 socket 的发送器（测试 / 单流场景）。
    pub fn bind(addr: &str, session: SessionContext) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密发送端失败: {e}")))?;
        let cipher = AeadContext::new(session.cipher_kind(), session.av_key(), session.session_id);
        Ok(Self {
            socket: Arc::new(socket),
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
            session,
            frame_id: 0,
        })
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext) -> Self {
        let cipher = AeadContext::new(session.cipher_kind(), session.av_key(), session.session_id);
        Self {
            socket,
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
            session,
            frame_id: 0,
        }
    }

    /// 加密并发送一帧。
    pub fn send_frame(&mut self, plaintext: &[u8], target: &str) -> Result<(u64, u16)> {
        self.frame_id = self.frame_id.wrapping_add(1);
        let aad = AeadContext::build_aad(
            self.session.session_id,
            self.epoch(),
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
            pkt.extend_from_slice(&self.epoch().to_be_bytes());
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
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    /// 协议 §10：轮换窗口（窗口内仍接受上一纪元的包 ✓）。
    epoch_window: EpochWindow,
    assembling: HashMap<u64, Assembler>,
    newest_frame: u64,
    last_emitted: Option<u64>,
    stats: FrameReceiveStats,
}

impl SecureFrameReceiver {
    /// 当前纪元（协议 §10 的纪元切换 ✓）。
    pub fn epoch(&self) -> u32 {
        self.current_epoch
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 协议 §10：**切换到新纪元与新密钥**。
    ///
    /// 顺序要紧 ✓：先换钥（旧钥降为「上一把」✓，窗口内仍可解乱序包 ✓），
    /// 再翻纪元 ✓ → 在途的旧包仍用**旧纪元 + 旧钥**（自洽 ✓）→ 对端的
    /// 纪元窗口 ✓ + 旧钥兜底 ✓ 正好接住 ✓。
    pub fn switch_to(&mut self, new_epoch: u32, new_key: [u8; 32], grace: std::time::Duration) {
        // 先记住旧纪元（窗口要开给**旧**纪元 ✓，不是新纪元 ✗）。
        let _previous = self.epoch();
        self.cipher.rotate_key(new_key, grace);
        self.current_epoch
            .store(new_epoch, std::sync::atomic::Ordering::Release);
        // 接收端：旧纪元在窗口内仍被接受 ✓（乱序包不丢 ✓）。
        self.epoch_window.open(_previous, grace);
    }

    /// 检测到的 **epoch 跳变**次数（协议 §10 的触发条件 ✓；诊断与上层接线用 ✓）。
    pub fn epoch_jump_count(&self) -> u64 {
        self.epoch_window.jump_count()
    }

    /// 该纪元的包是否会被接受（协议 §10 的纪元窗口；测试与诊断用）。
    pub fn accepts_epoch(&self, epoch: u32) -> bool {
        self.epoch_window.accepts(epoch, self.epoch())
    }

    /// 绑定独立地址并创建接收器（阻塞接收，内部设读超时）。
    pub fn bind(addr: &str, session: SessionContext, timeout_ms: u64) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密接收端失败: {e}")))?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        let cipher = AeadContext::new(session.cipher_kind(), session.av_key(), session.session_id);
        Ok(Self {
            socket: Some(socket),
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
            session,
            epoch_window: EpochWindow::default(),
            assembling: HashMap::new(),
            newest_frame: 0,
            last_emitted: None,
            stats: FrameReceiveStats::default(),
        })
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext) -> Self {
        let cipher = AeadContext::new(session.cipher_kind(), session.av_key(), session.session_id);
        Self {
            socket: None,
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
            session,
            epoch_window: EpochWindow::default(),
            assembling: HashMap::new(),
            newest_frame: 0,
            last_emitted: None,
            stats: FrameReceiveStats::default(),
        }
    }

    /// 关闭纪元轮换窗口（旧纪元立即作废）。
    pub fn close_rotation(&mut self) {
        self.epoch_window.close();
    }

    /// 纪元轮换窗口是否仍开放（诊断用）。
    pub fn rotation_open(&self) -> bool {
        self.epoch_window.is_open()
    }

    /// 开启纪元轮换窗口（协议 §10）：窗口内仍接受 `previous_epoch` 的包。
    pub fn open_rotation(&mut self, previous_epoch: u32, grace: std::time::Duration) {
        self.epoch_window.open(previous_epoch, grace);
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
        let frame_id = be_u64(&pkt[5..13])?;
        let idx = be_u16(&pkt[13..15])?;
        let total = be_u16(&pkt[15..17])?;
        let epoch = be_u32(&pkt[17..21])?;
        let len = be_u16(&pkt[21..23])? as usize;
        if total == 0 || idx >= total || SECURE_VIDEO_HEADER_LEN + len != pkt.len() || {
            // 协议 §10：纪元跳变检测（计数 ✓ + 明确告警 ✓）。
            let anomaly = self.epoch_window.classify(epoch, self.epoch());
            if let EpochAnomaly::Jump { from, to } = anomaly {
                tracing::warn!("§10：检测到 epoch 跳变（{from} → {to}）");
            }
            !matches!(
                anomaly,
                EpochAnomaly::Current | EpochAnomaly::PreviousInWindow
            )
        } {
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
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    seq: u64,
}

impl SecureInputSender {
    /// 当前纪元（协议 §10 的纪元切换 ✓）。
    pub fn epoch(&self) -> u32 {
        self.current_epoch
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 协议 §10：**切换到新纪元与新密钥**。
    ///
    /// 顺序要紧 ✓：先换钥（旧钥降为「上一把」✓，窗口内仍可解乱序包 ✓），
    /// 再翻纪元 ✓ → 在途的旧包仍用**旧纪元 + 旧钥**（自洽 ✓）→ 对端的
    /// 纪元窗口 ✓ + 旧钥兜底 ✓ 正好接住 ✓。
    pub fn switch_to(&mut self, new_epoch: u32, new_key: [u8; 32], grace: std::time::Duration) {
        // 先记住旧纪元（窗口要开给**旧**纪元 ✓，不是新纪元 ✗）。
        let _previous = self.epoch();
        self.cipher.rotate_key(new_key, grace);
        self.current_epoch
            .store(new_epoch, std::sync::atomic::Ordering::Release);
    }

    /// 绑定独立 socket 的发送器（测试 / 单流场景）。
    pub fn bind(addr: &str, session: SessionContext) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密输入发送端失败: {e}")))?;
        let cipher = AeadContext::new(
            session.cipher_kind(),
            session.input_key(),
            session.session_id,
        );
        Ok(Self {
            socket: Arc::new(socket),
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
            session,
            seq: 0,
        })
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext) -> Self {
        let cipher = AeadContext::new(
            session.cipher_kind(),
            session.input_key(),
            session.session_id,
        );
        Self {
            socket,
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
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
        let aad = AeadContext::build_aad(self.session.session_id, self.epoch(), STREAM_INPUT, seq);
        let (ct, _) = self
            .cipher
            .encrypt(&json, &aad)
            .map_err(|e| HermitixError::Protocol(format!("输入加密失败: {e}")))?;
        let mut pkt = Vec::with_capacity(SECURE_INPUT_HEADER_LEN + ct.len());
        pkt.extend_from_slice(&SECURE_MAGIC);
        pkt.push(STREAM_INPUT);
        pkt.extend_from_slice(&self.epoch().to_be_bytes());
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
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    /// 协议 §10：轮换窗口（窗口内仍接受上一纪元的包 ✓）。
    epoch_window: EpochWindow,
    /// 重放防护窗口（策略见 `secure::replay`）：输入事件流是「最新意图」语义，
    /// 用严格递增——乱序包（KeyDown 晚于 KeyUp 到达）若被接收会造成按键粘滞。
    window: ReplayWindow,
}

impl SecureInputReceiver {
    /// 当前纪元（协议 §10 的纪元切换 ✓）。
    pub fn epoch(&self) -> u32 {
        self.current_epoch
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 协议 §10：**切换到新纪元与新密钥**。
    ///
    /// 顺序要紧 ✓：先换钥（旧钥降为「上一把」✓，窗口内仍可解乱序包 ✓），
    /// 再翻纪元 ✓ → 在途的旧包仍用**旧纪元 + 旧钥**（自洽 ✓）→ 对端的
    /// 纪元窗口 ✓ + 旧钥兜底 ✓ 正好接住 ✓。
    pub fn switch_to(&mut self, new_epoch: u32, new_key: [u8; 32], grace: std::time::Duration) {
        // 先记住旧纪元（窗口要开给**旧**纪元 ✓，不是新纪元 ✗）。
        let _previous = self.epoch();
        self.cipher.rotate_key(new_key, grace);
        self.current_epoch
            .store(new_epoch, std::sync::atomic::Ordering::Release);
        // 接收端：旧纪元在窗口内仍被接受 ✓（乱序包不丢 ✓）。
        let _previous = self.epoch();
        self.epoch_window.open(_previous, grace);
    }

    /// 该纪元的包是否会被接受（协议 §10 的纪元窗口；测试与诊断用）。
    pub fn accepts_epoch(&self, epoch: u32) -> bool {
        self.epoch_window.accepts(epoch, self.epoch())
    }

    /// 检测到的纪元跳变次数（协议 §10 的触发条件 ✓；主机侧触发判定用 ✓）。
    pub fn epoch_jump_count(&self) -> u64 {
        self.epoch_window.jump_count()
    }

    /// 开启纪元轮换窗口（协议 §10）：窗口内仍接受 `previous_epoch` 的包。
    pub fn open_rotation(&mut self, previous_epoch: u32, grace: std::time::Duration) {
        self.epoch_window.open(previous_epoch, grace);
    }

    /// 关闭纪元轮换窗口（旧纪元立即作废）。
    pub fn close_rotation(&mut self) {
        self.epoch_window.close();
    }

    /// 纪元轮换窗口是否仍开放（诊断用）。
    pub fn rotation_open(&self) -> bool {
        self.epoch_window.is_open()
    }

    /// 绑定独立地址并创建接收器（阻塞接收，内部设读超时）。
    pub fn bind(addr: &str, session: SessionContext, timeout_ms: u64) -> Result<Self> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| HermitixError::Network(format!("绑定加密输入接收端失败: {e}")))?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        let cipher = AeadContext::new(
            session.cipher_kind(),
            session.input_key(),
            session.session_id,
        );
        Ok(Self {
            socket: Some(socket),
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
            session,
            epoch_window: EpochWindow::default(),
            window: ReplayWindow::new(replay_policy_for_stream(STREAM_INPUT)),
        })
    }

    /// 无 socket 的接收器：由外部（单端口分发循环）喂入数据报。
    pub fn detached(session: SessionContext) -> Self {
        let cipher = AeadContext::new(
            session.cipher_kind(),
            session.input_key(),
            session.session_id,
        );
        Self {
            socket: None,
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
            session,
            epoch_window: EpochWindow::default(),
            window: ReplayWindow::new(replay_policy_for_stream(STREAM_INPUT)),
        }
    }

    /// 喂入一个数据报；是合法输入事件（seq 合规、认证通过）则返回。
    pub fn feed_packet(&mut self, pkt: &[u8]) -> Option<InputEvent> {
        if pkt.len() < SECURE_INPUT_HEADER_LEN || pkt[..4] != SECURE_MAGIC || pkt[4] != STREAM_INPUT
        {
            return None;
        }
        let epoch = be_u32(&pkt[5..9])?;
        let seq = be_u64(&pkt[9..17])?;
        let len = be_u16(&pkt[17..19])? as usize;
        if SECURE_INPUT_HEADER_LEN + len > pkt.len() || {
            // 协议 §10：纪元跳变检测（计数 ✓ + 明确告警 ✓）。
            let anomaly = self.epoch_window.classify(epoch, self.epoch());
            if let EpochAnomaly::Jump { from, to } = anomaly {
                tracing::warn!("§10：检测到 epoch 跳变（{from} → {to}）");
            }
            !matches!(
                anomaly,
                EpochAnomaly::Current | EpochAnomaly::PreviousInWindow
            )
        } {
            return None;
        }
        // 重放防护：先判定（输入流 = 严格递增，乱序包一并丢弃）。
        // **认证通过后才 commit**——否则伪造包可把 highest 顶走、打瘫会话。
        if !self.window.check(seq) {
            return None;
        }
        let aad = AeadContext::build_aad(self.session.session_id, epoch, STREAM_INPUT, seq);
        match self.cipher.decrypt_at(
            &pkt[SECURE_INPUT_HEADER_LEN..SECURE_INPUT_HEADER_LEN + len],
            &aad,
            seq,
        ) {
            Ok(json) => {
                // 认证通过后才提交窗口（认证失败的包不得推进 highest）。
                self.window.commit(seq);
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
        self.window.highest()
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

/// 加密音频帧发送器（Host → Client，复用视频分片协议，stream=2、av_key）。
// 以下模块按规则 22（单代码文件 ≤800 行）拆出；父模块私有项对子模块可见。
mod audio;
pub mod rekey;
pub(crate) mod replay;
pub mod rotation;
#[cfg(test)]
mod tests_rotation;
#[cfg(test)]
mod tests_switch;
pub use self::audio::*;
use self::rotation::EpochWindow; // 原 pub 项保持 crate 外可达（integration/bench/runtime 在用）
mod command;
mod display;
pub use self::command::*;
pub use self::display::*;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_helpers;
#[cfg(test)]
mod tests_replay;
