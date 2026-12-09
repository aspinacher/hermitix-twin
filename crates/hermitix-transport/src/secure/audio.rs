//! secure 的音频收发段（按规则 22 从 secure.rs 拆出）。

use super::rotation::EpochAnomaly;

use super::rotation::EpochWindow;
use super::*;

/// 音频帧为定长 10ms PCM（1920B 密文 1936B → 2 分片）。
pub struct SecureAudioSender {
    socket: Arc<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    frame_id: u64,
}

impl SecureAudioSender {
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
            .map_err(|e| HermitixError::Network(format!("绑定加密音频发送端失败: {e}")))?;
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

    /// 加密并发送一个音频帧（自动分片）。返回 (帧号, 分片数)。
    pub fn send_frame(&mut self, plaintext: &[u8], target: &str) -> Result<(u64, u16)> {
        self.frame_id = self.frame_id.wrapping_add(1);
        let aad = AeadContext::build_aad(
            self.session.session_id,
            self.epoch(),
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
            pkt.extend_from_slice(&self.epoch().to_be_bytes());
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
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    /// 协议 §10：轮换窗口（窗口内仍接受上一纪元的包 ✓）。
    epoch_window: EpochWindow,
    assembling: HashMap<u64, Assembler>,
    newest_frame: u64,
}

impl SecureAudioReceiver {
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

    /// 该纪元的包是否会被接受（协议 §10 的纪元窗口；测试与诊断用）。
    pub fn accepts_epoch(&self, epoch: u32) -> bool {
        self.epoch_window.accepts(epoch, self.epoch())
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
            .map_err(|e| HermitixError::Network(format!("绑定加密音频接收端失败: {e}")))?;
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
        if total == 0 || idx >= total || SECURE_AUDIO_HEADER_LEN + len > pkt.len() || {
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
