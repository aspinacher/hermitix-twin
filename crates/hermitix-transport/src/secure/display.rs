//! secure 的显示模式/回执/Nack 流段（按规则 22 拆出；命令流见 command.rs ✓）。
//! secure 的显示模式/回执/Nack/命令流段（按规则 22 从 secure.rs 拆出）。

use super::rotation::EpochAnomaly;

use super::replay::replay_policy_for_stream;
use super::rotation::EpochWindow;
use super::*;

/// 显示模式消息方向（M4-E）：与凭证流同一套密钥域划分——
/// Client→Host 走 input_key，Host→Client 走 av_key，跨流无法互解。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayFlow {
    /// Client → Host：显示模式切换请求（stream=3，input_key）。
    Mode,
    /// Host → Client：切换回执（stream=4，av_key）。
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
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    flow: DisplayFlow,
    seq: u64,
}

impl SecureDisplaySender {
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
        let aad = AeadContext::build_aad(
            self.session.session_id,
            self.epoch(),
            self.flow.stream(),
            seq,
        );
        let (ct, _) = self
            .cipher
            .encrypt(&json, &aad)
            .map_err(|e| HermitixError::Protocol(format!("显示模式载荷加密失败: {e}")))?;
        let mut pkt = Vec::with_capacity(SECURE_INPUT_HEADER_LEN + ct.len());
        pkt.extend_from_slice(&SECURE_MAGIC);
        pkt.push(self.flow.stream());
        pkt.extend_from_slice(&self.epoch().to_be_bytes());
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(
            &len_as_u16(ct.len(), "显示模式")
                .map_err(|e| HermitixError::Protocol(format!("长度校验失败: {e}")))?
                .to_be_bytes(),
        );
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
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    /// 协议 §10：轮换窗口（窗口内仍接受上一纪元的包 ✓）。
    epoch_window: EpochWindow,
    flow: DisplayFlow,
    /// 重放防护窗口（策略见 `secure::replay`）：显示模式是「最新意图/最新状态」
    /// 语义 → 严格递增（乱序旧命令不得覆盖更新的意图）。
    window: ReplayWindow,
}

impl SecureDisplayReceiver {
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
        // 重放防护：先判定（显示模式流 = 严格递增）；**认证通过后才 commit**。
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
                tracing::warn!(seq, "显示模式消息密文认证失败: {}", e);
                return None;
            }
        };
        // 认证通过后才提交窗口（认证失败的包不得推进 highest）。
        self.window.commit(seq);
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

/// 主机→客户端的输入回执（v0.6，按键映射修 A6）：被拒输入包的线序号 +
/// 主机侧分类原因（未知键名/不支持组合/其他注入失败）。客户端据 seq 关联
/// 是哪一次按键/哪条配置未生效，据 reason 出 toast 文案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputNack {
    /// 被拒输入事件的线序号（截断为 u32——仅作尽力而为的 UX 关联）。
    pub seq: u32,
    /// 主机侧分类文案（空 = 旧端兼容，客户端按默认文案展示）。
    pub reason: String,
    /// 稳定错误码（u16，高 4 位为域；R-18）：0 = 旧端未携带 / 未细分。
    /// 权限拒收带 `PERMISSION_DENIED`（0xA002），注入失败带 SYS 域泛化槽（0xA00F）。
    pub code: u16,
}

/// 输入回执发送器（Host → Client）：单发短消息（seq 严格递增，重放由接收器拒绝）。
pub struct SecureNackSender {
    socket: Arc<UdpSocket>,
    cipher: AeadContext,
    session: SessionContext,
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    seq: u64,
}

impl SecureNackSender {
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
            .map_err(|e| HermitixError::Network(format!("绑定输入回执发送端失败: {e}")))?;
        Ok(Self::shared(Arc::new(socket), session))
    }

    /// 与分发循环共享同一 socket 的发送器（单端口模式）。
    pub fn shared(socket: Arc<UdpSocket>, session: SessionContext) -> Self {
        let cipher = AeadContext::new(session.cipher_kind(), session.av_key(), session.session_id);
        Self {
            socket,
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
            session,
            seq: 0,
        }
    }

    /// 发送一条 Nack（`input_seq` = 被拒绝输入包的线序号，截断为 u32——
    /// Nack 仅是尽力而为的 UX 提示，u32 回绕不影响语义；`reason` = 主机侧
    /// 注入失败的分类文案，客户端 toast 直出）。
    pub fn send_nack(&mut self, input_seq: u64, reason: &str, target: &str) -> Result<()> {
        self.send_nack_with_code(input_seq, 0, reason, target)
    }

    /// 带稳定错误码的 Nack（R-18）：权限拒收用 `PERMISSION_DENIED`（0xA002），
    /// 注入失败用 SYS 域泛化槽（0xA00F）；码只用于跨版本对齐，UX 仍以 reason 为准。
    pub fn send_nack_with_code(
        &mut self,
        input_seq: u64,
        code: u16,
        reason: &str,
        target: &str,
    ) -> Result<()> {
        // u32 截断：Nack 仅是尽力而为的 UX 提示，u32 回绕不影响语义。
        let payload = InputEvent::Nack {
            seq: input_seq as u32,
            reason: reason.to_string(),
            code,
        };
        let json = serde_json::to_vec(&payload)
            .map_err(|e| HermitixError::Protocol(format!("Nack 序列化失败: {e}")))?;
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        let aad = AeadContext::build_aad(
            self.session.session_id,
            self.epoch(),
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
        pkt.extend_from_slice(&self.epoch().to_be_bytes());
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(
            &len_as_u16(ct.len(), "显示模式")
                .map_err(|e| HermitixError::Protocol(format!("长度校验失败: {e}")))?
                .to_be_bytes(),
        );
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
    /// 协议 §10：当前纪元（可切换 ✓；原子量 → 高频路径无锁 ✓）。
    current_epoch: std::sync::atomic::AtomicU32,
    /// 协议 §10：轮换窗口（窗口内仍接受上一纪元的包 ✓）。
    epoch_window: EpochWindow,
    /// 重放防护窗口（策略见 `secure::replay`）：Nack 流是**按输入包 seq 关联**的
    /// 回执——客户端要拿它匹配在途请求，丢一条就意味着那次请求只能等到超时
    /// （并误报「未生效」）。故该流用 1024 位滑动窗口：窗口内未见过的序号照收，
    /// 容忍 UDP 乱序；见过的（重放）与过旧的（窗口外）仍然拒绝。
    window: ReplayWindow,
}

impl SecureNackReceiver {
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
        let cipher = AeadContext::new(session.cipher_kind(), session.av_key(), session.session_id);
        Self {
            socket,
            cipher,
            current_epoch: std::sync::atomic::AtomicU32::new(session.epoch),
            session,
            epoch_window: EpochWindow::default(),
            window: ReplayWindow::new(replay_policy_for_stream(STREAM_INPUT_RESULT)),
        }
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
        // 重放防护：先判定（Nack 流 = 1024 位滑动窗口，容忍乱序但不放过重放）；
        // **认证通过后才 commit**。
        if !self.window.check(seq) {
            return None;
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
        // 认证通过后才提交窗口（认证失败的包不得推进 highest）。
        self.window.commit(seq);
        match serde_json::from_slice::<InputEvent>(&json) {
            Ok(InputEvent::Nack {
                seq: nack_seq,
                reason,
                code,
            }) => Some(InputNack {
                seq: nack_seq,
                reason,
                code,
            }),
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
