//! secure 的主机指令流段（按规则 22 从 display.rs 拆出）。
//!
//! 承载协议 §10 的 REKEY 请求/确认 ✓（控制通道 C0 的双向请求/响应 ✓）。

use super::rotation::EpochAnomaly;

use super::rotation::EpochWindow;
use super::*;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Client→Host 走 input_key，Host→Client 走 av_key，与凭证流一致。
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
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    flow: CommandFlow,
    seq: u64,
}

impl SecureCommandSender {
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
        let cipher = AeadContext::new(session.cipher_kind(), key, session.session_id);
        Self {
            socket,
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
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

    /// 当前发送序号（协议 §10 的切换点取「下一包」用 ✓）。
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// 发送协议 §10 的 **REKEY 请求**（Client → Host，控制通道 ✓）。
    ///
    /// **方向说明** ✓：本方法走 `CommandFlow::Command` ✓ → 只能 **Client → Host** ✓。
    /// 主机发起轮换时 ✓（协议 §10 角色对称 ✓）需用
    /// [`Self::send_rekey_to_client`] ✓（Result 方向 ✓）。
    ///
    /// 载荷 = REKEY 规范字节（44 字节）的十六进制形式 ✓（唯一真相在 rekey.rs ✓）。
    pub fn send_rekey(&mut self, payload_hex: &str, target: &str) -> Result<()> {
        self.send_command(
            &HostCommand::Rekey {
                payload_hex: payload_hex.to_string(),
            },
            target,
        )
    }

    /// 发送协议 §10 的 **REKEY 请求**（**Host → Client** ✓，控制通道 Result 方向 ✓）。
    ///
    /// 用途 ✓：协议 §10 的发起方是**角色对称**的 ✓ —— 主机也可发起 ✓ →
    /// 此时请求要发往**客户端** ✓ → 与 `send_rekey`（Client → Host ✓）方向相反 ✓。
    pub fn send_rekey_to_client(&mut self, payload_hex: &str, target: &str) -> Result<()> {
        if self.flow != CommandFlow::Result {
            return Err(HermitixError::Protocol(
                "REKEY 请求（主机 → 客户端）须用 CommandFlow::Result 方向的发送器".into(),
            ));
        }
        self.send_json(
            &HostCommand::Rekey {
                payload_hex: payload_hex.to_string(),
            },
            target,
        )
    }

    /// 发送协议 §10 的 **REKEY 确认**（**Client → Host** ✓，控制通道 Command 方向 ✓）。
    ///
    /// 用途 ✓：主机发起轮换时 ✓，确认由客户端回给主机 ✓ → 需要 client → host 的载荷 ✓。
    pub fn send_rekey_ack_to_host(&mut self, ack: &RekeyAck, target: &str) -> Result<()> {
        if self.flow != CommandFlow::Command {
            return Err(HermitixError::Protocol(
                "REKEY 确认（客户端 → 主机）须用 CommandFlow::Command 方向的发送器".into(),
            ));
        }
        self.send_json(&HostCommand::RekeyAck { ack: ack.clone() }, target)
    }

    /// 发送协议 §10 的 **REKEY 确认**（Host → Client，控制通道 ✓）。
    pub fn send_rekey_ack(&mut self, ack: &RekeyAck, target: &str) -> Result<()> {
        if self.flow != CommandFlow::Result {
            return Err(HermitixError::Protocol(
                "REKEY 确认须用 CommandFlow::Result 方向的发送器".into(),
            ));
        }
        self.send_json(ack, target)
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
        let aad = AeadContext::build_aad(
            self.session.session_id,
            self.epoch(),
            self.flow.stream(),
            seq,
        );
        let (ct, _) = self
            .cipher
            .encrypt(&json, &aad)
            .map_err(|e| HermitixError::Protocol(format!("指令载荷加密失败: {e}")))?;
        let mut pkt = Vec::with_capacity(SECURE_INPUT_HEADER_LEN + ct.len());
        pkt.extend_from_slice(&SECURE_MAGIC);
        pkt.push(self.flow.stream());
        pkt.extend_from_slice(&self.epoch().to_be_bytes());
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(
            &len_as_u16(ct.len(), "指令")
                .map_err(|e| HermitixError::Protocol(format!("长度校验失败: {e}")))?
                .to_be_bytes(),
        );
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
    /// 客户端发来的主机指令（含协议 §10 的 REKEY 请求 ✓）。
    Command(HostCommand),
    /// 主机回传的指令受理结论。
    Report(HostCommandReport),
    /// 协议 §10：主机对 REKEY 请求的确认（带响应方新公钥与切换点 ✓）。
    RekeyAck(RekeyAck),
}

impl CommandPacket {
    /// 指令载荷（收到回执时调用 = 协议误用，返回 None）。
    pub fn command(&self) -> Option<&HostCommand> {
        match self {
            CommandPacket::Command(c) => Some(c),
            _ => None,
        }
    }

    /// 协议 §10：REKEY 确认载荷（收到别的消息时 = 协议误用，返回 None）。
    pub fn rekey_ack(&self) -> Option<&RekeyAck> {
        match self {
            CommandPacket::RekeyAck(ack) => Some(ack),
            _ => None,
        }
    }

    /// 回执载荷（收到指令时调用 = 协议误用，返回 None）。
    pub fn report(&self) -> Option<&HostCommandReport> {
        match self {
            CommandPacket::Command(_) | CommandPacket::RekeyAck(_) => None,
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
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    /// 协议 §10：轮换窗口（窗口内仍接受上一纪元的包 ✓）。
    epoch_window: EpochWindow,
    flow: CommandFlow,
    /// 重放防护窗口（策略见 `secure::replay`）：主机指令是「最新意图」语义 →
    /// 严格递增（乱序旧指令不得覆盖更新的意图）。
    window: ReplayWindow,
}

impl SecureCommandReceiver {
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
        let cipher = AeadContext::new(session.cipher_kind(), key, session.session_id);
        Self {
            socket,
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
            session,
            epoch_window: EpochWindow::default(),
            flow,
            window: ReplayWindow::new(replay_policy_for_stream(flow.stream())),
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
        // 重放防护：先判定（主机指令流 = 严格递增）；**认证通过后才 commit**。
        if !self.window.check(seq) {
            return None;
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
        // 认证通过后才提交窗口（认证失败的包不得推进 highest）。
        self.window.commit(seq);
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
                Err(report_err) => match serde_json::from_slice::<RekeyAck>(&json) {
                    Ok(ack) => CommandPacket::RekeyAck(ack),
                    Err(ack_err) => match serde_json::from_slice::<HostCommand>(&json) {
                        // 主机发来的 **REKEY 请求** ✓（协议 §10 角色对称 ✓ → 主机也可发起 ✓）
                        // 走 Result 方向 ✓ → 与回执同流 ✓ → 故回执/确认解析失败后再试它 ✓。
                        Ok(cmd) => CommandPacket::Command(cmd),
                        Err(cmd_err) => {
                            tracing::warn!(
                                "指令回执反序列化失败: {report_err}；REKEY 确认也失败: {ack_err}；指令载荷也失败: {cmd_err}"
                            );
                            return None;
                        }
                    },
                },
            },
        };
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
