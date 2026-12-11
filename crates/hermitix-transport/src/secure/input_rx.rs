//! secure 的输入接收端（按规则 22 从 secure.rs 拆出 ✓ —— 母件超 800 行 ✓）。

use super::*;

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
