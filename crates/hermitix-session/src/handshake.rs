//! hermitix-session/src/lib.rs 的一部分（按规则 22 拆出）。

use super::*;

/// 握手发起方（Client）。
pub struct HandshakeInitiator {
    identity: DeviceIdentity,
    salt: [u8; 16],
    pin: String,
    /// 是否在 HELLO 请求快速通道（v0.4.3）。仅「本机信任库有该主机 Mutual
    /// 记录」时置位；权威判定在主机侧查库，伪造标志无意义（§6.2-2）。
    trust_fast: bool,
    /// HELLO 尾部**媒体能力**位（v0.7，R1 HDR）。只承载 HEVC/HDR 等媒体语义，
    /// 不得与加密套件位复用同一字节。
    media_caps: u8,
    /// 客户端请求的 HDR 模式（R5）：随媒体字节的 bit1-2 下发，与能力位分位。
    /// 默认 Auto（跟随源）——与旧客户端行为一致（旧端不发此位=0=Auto）。
    hdr_request: HdrMode,
    /// HELLO 尾部**加密套件能力**位。`None` = 旧客户端语义（只支持 AES）；
    /// `Some(bitmap)` = 明确声明支持哪些套件。
    cipher_caps: Option<u8>,
}

impl HandshakeInitiator {
    /// 无 PIN 模式（兼容旧调用）：**临时身份**，不落盘。
    pub fn new() -> Result<Self> {
        Self::with_pin("")
    }

    /// 带 PIN 模式：**临时身份**（bench/e2e/单测用，不落盘、不锚定互信）。
    /// 生产客户端用 [`Self::with_identity`] 传长期 `DeviceIdentity`。
    pub fn with_pin(pin: &str) -> Result<Self> {
        Self::with_identity(DeviceIdentity::ephemeral(), pin)
    }

    /// 长期身份 + PIN（生产入口）：重启不换密钥，对端指纹跨连接稳定。
    pub fn with_identity(identity: DeviceIdentity, pin: &str) -> Result<Self> {
        let pin = pin.trim();
        if !pin.is_empty() && !(pin.len() == 6 && pin.bytes().all(|b| b.is_ascii_digit())) {
            return Err(HermitixError::InvalidArgument("PIN 必须是 6 位数字".into()));
        }
        Ok(Self {
            identity,
            salt: random_salt()
                .map_err(|e| HermitixError::Protocol(format!("生成会话盐失败: {e}")))?,
            pin: pin.to_string(),
            trust_fast: false,
            media_caps: 0,
            hdr_request: HdrMode::Auto,
            cipher_caps: None,
        })
    }

    /// 请求互信免 PIN 快速通道（v0.4.3）：主机确认则全程不接触配对码，
    /// 未确认自动回落 PIN + VERIFY（对旧主机/未互信主机透明）。
    pub fn with_trust_fast(mut self, on: bool) -> Self {
        self.trust_fast = on;
        self
    }

    /// 上报客户端**媒体能力**位（v0.7，R1 HDR）：按位或叠加（当前仅
    /// [`HELLO_CAP_FLAG_HEVC`]）。旧主机多收的尾字节被安全忽略。
    ///
    /// 本方法绝不写加密套件位——加密能力由 [`Self::with_cipher_choice`] 单独声明；
    /// 也绝不写 HDR 请求位——那由 [`Self::with_hdr_request`] 单独声明。
    /// 传入位一律按 [`HELLO_CAP_MASK`] 掩码，越界位直接丢弃（防止误占请求位）。
    pub fn with_client_caps(mut self, caps: u8) -> Self {
        self.media_caps |= caps & HELLO_CAP_MASK;
        self
    }

    /// 声明客户端请求的 HDR 模式（R5）：随媒体字节 bit1-2 下发。
    ///
    /// 与 HEVC 能力位分开——「能不能解」（能力）与「想不想要」（请求）是两种语义，
    /// 必须分位承载；旧主机只读 bit0，不受影响。
    pub fn with_hdr_request(mut self, mode: HdrMode) -> Self {
        self.hdr_request = mode;
        self
    }

    /// 按本端加密策略上报算法能力位（v0.14.0，R5）。
    ///
    /// 主机据此协商：Auto 客户端两种都报；强制档只报那一位——
    /// 主机若强制另一种，协商会失败并明确拒绝，而不是静默换算法。
    ///
    /// 加密位使用**独立尾字节**，与 HEVC 媒体能力位物理隔离。旧实现把两者
    /// OR 进同一个 u8，HEVC bit0 会被主机误读为「支持 AES」，从而静默破坏
    /// 客户端的强制 ChaCha 选择。
    pub fn with_cipher_choice(mut self, choice: hermitix_core::CipherChoice) -> Self {
        self.cipher_caps = Some(choice_to_cipher_bitmap(choice));
        self
    }

    /// 本端公钥（供调用方查信任库决定是否请求快速通道）。
    pub fn public_key(&self) -> [u8; 32] {
        self.identity.public_bytes()
    }

    /// 执行握手。`client_name` 随 HELLO 带给主机（主机界面显示"已连接：<名>"）。
    ///
    /// 成功返回会话上下文；**两端 PIN 不一致时本方法即返回
    /// [`HermitixError::PinMismatch`]**（校验往返保证），不会建立半可用会话。
    pub fn handshake(
        &self,
        socket: &UdpSocket,
        host: &str,
        client_name: &str,
    ) -> Result<SessionContext> {
        self.handshake_with_state(socket, host, client_name)
            .map(|(ctx, _state)| ctx)
    }

    /// 握手 + 主机回报的会话状态（M4-A，v0.3.5）：见 [`HostSessionState`]。
    /// 状态仅用于客户端引导（M4-B），不影响握手成败与后续加解密。
    pub fn handshake_with_state(
        &self,
        socket: &UdpSocket,
        host: &str,
        client_name: &str,
    ) -> Result<(SessionContext, HostSessionState)> {
        self.handshake_full(socket, host, client_name)
            .map(|o| (o.ctx, o.host_state))
    }

    /// 完整握手（v0.4.3）：见 [`HandshakeOutcome`]——`fast_path` 标志供
    /// 调用方区分「互信直连」与「PIN 配对」，据此刷新互信账本。
    pub fn handshake_full(
        &self,
        socket: &UdpSocket,
        host: &str,
        client_name: &str,
    ) -> Result<HandshakeOutcome> {
        let name_bytes = sanitize_name(client_name);
        let mut hello = Vec::with_capacity(HELLO_NAMED_MIN + name_bytes.len() + 1);
        hello.extend_from_slice(&FRAME_MAGIC);
        hello.push(HELLO_TAG);
        hello.extend_from_slice(&self.identity.public_bytes());
        hello.extend_from_slice(&self.salt);
        hello.push(name_bytes.len() as u8);
        hello.extend_from_slice(&name_bytes);
        // v0.4.3：尾字节 flags（bit0=快速通道请求）。
        // v0.6：再加尾字节协议版本——新客户端恒附两尾字节（flags 恒存在，
        // 便于主机按位次解析版本）；旧主机多收的 1 字节被安全忽略。
        // v0.7：再加尾字节媒体能力位（R1 HDR）——旧主机/旧客户端均透明。
        hello.push(if self.trust_fast {
            HELLO_FLAG_TRUST_REQ
        } else {
            0
        });
        hello.push(PROTOCOL_VERSION);
        // 媒体字节 = 能力位（bit0）+ HDR 请求位（bit1-2），两者语义分位。
        hello.push(pack_hdr_request(self.media_caps, self.hdr_request));
        // v0.14.0：加密套件能力另占一字节（append-only 扩展）。旧主机忽略
        // 多出的尾字节并按 AES 工作；旧客户端不发此字节时新主机按 AES 兜底。
        if let Some(cipher_caps) = self.cipher_caps {
            hello.push(cipher_caps);
        }
        socket
            .send_to(&hello, host)
            .map_err(|e| HermitixError::Network(format!("发送 HELLO 失败: {e}")))?;

        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(HANDSHAKE_TIMEOUT_MS)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        let mut buf = [0u8; 256];
        let (n, _) = socket
            .recv_from(&mut buf)
            .map_err(|e| HermitixError::Network(format!("等待 ACK 失败: {e}")))?;
        if n >= 5 && buf[..4] == FRAME_MAGIC && buf[4] == CIPHER_FAIL_TAG {
            return Err(HermitixError::Protocol(
                "加密算法协商失败：主机与本机没有共同支持的加密套件".into(),
            ));
        }
        // R-26 / 协议 §9：主机在 ACK 之前就明确拒绝（撤销墓碑）→ 带上稳定错误码，
        // 用户看到「已被撤销（0x9002）」而不是「收到非法握手响应」。
        if let Some(code) = parse_reject_frame(&buf, n) {
            return Err(reject_to_error(code));
        }
        // F-DIS-004：主机在密钥派生前就判定本来源已被限速锁定 → 明确告知，
        // 不必等 ACK 超时才知道「又白等了一次」。
        if let Some(secs) = parse_pin_locked_frame(&buf, n) {
            return Err(HermitixError::PinLocked {
                retry_after_secs: secs,
            });
        }
        if n < ACK_LEN || buf[..4] != FRAME_MAGIC || buf[4] != ACK_TAG {
            return Err(HermitixError::Protocol("收到非法握手响应".into()));
        }
        let mut host_pub = [0u8; 32];
        host_pub.copy_from_slice(&buf[5..37]);
        let mut session_id = [0u8; 4];
        session_id.copy_from_slice(&buf[37..41]);
        // M4-A：ACK 尾部可选状态字节（缺失 = 旧主机，按 Available 保持旧行为）。
        let host_session_state = parse_ack_state(&buf, n);
        // v0.4.3：ACK 尾部可选 flags——主机确认快速通道才置位。
        let fast_path = parse_ack_flags(&buf, n) & ACK_FLAG_TRUST_ACK != 0;
        // v0.6：ACK 尾部可选协议版本——协商 = min(本端, 主机)，旧主机降级 v1。
        let negotiated = negotiate_version(PROTOCOL_VERSION, parse_ack_version(&buf, n));
        // v0.8：ACK 尾部可选主机输入能力（组合工具条预提示；旧主机 = 0）。
        let host_input_caps = parse_ack_input_caps(&buf, n);

        let shared = self.identity.diffie_hellman(host_pub);
        // 密钥路径二选一：信任模式用 hxp-v1t/* 标签（不含 PIN）；否则 PIN 路径。
        // 同一对端同一会话两条路径产出不同密钥（跨模式重放隔离）。
        let keys = if fast_path {
            derive_session_keys_trusted(&self.salt, &shared)
        } else {
            derive_session_keys(&pin_salt(&self.salt, &self.pin), &shared)
        }
        .map_err(|e| HermitixError::Protocol(format!("派生会话密钥失败: {e}")))?;
        // v0.14.0（R5）：ACK 尾部第 5 段是主机选定的加密算法；缺省按 AES 解释。
        let cipher = parse_ack_cipher(&buf, n);
        // 客户端也必须校验主机选择：旧主机可能忽略新能力字节并静默改选 AES。
        // 强制 ChaCha 客户端绝不能被悄悄降级成别的套件。
        if !selected_cipher_is_offered(self.cipher_caps, cipher) {
            return Err(HermitixError::Protocol(format!(
                "主机选择的加密算法不在本机声明的支持范围内（{cipher:?}）"
            )));
        }
        let ctx = SessionContext {
            session_id,
            epoch: 1,
            keys,
            peer_pubkey: host_pub,
            protocol_version: negotiated,
            peer_caps: 0,
            cipher,
        };

        if fast_path {
            // 信任模式：一次 AEAD 令牌往返确认双方密钥一致（替代 VERIFY 的
            // 快速通道确认）——fail-fast，全程不接触配对码。
            self.trust_round(socket, &ctx, host)?;
            tracing::info!(session_id = ?session_id, protocol = negotiated, "握手完成（Client，互信快速通道免配对码）");
            return Ok(HandshakeOutcome {
                ctx,
                host_state: host_session_state,
                fast_path,
                host_input_caps,
            });
        }

        // PIN 路径：配对校验往返——用派生的 input_key 封校验密文，等响应方
        // 用同一密钥解开。
        let mut vctx = verify_ctx(ctx.input_key(), session_id, ctx.cipher);
        let (ct, seq) = vctx
            .encrypt(VERIFY_PLAINTEXT, VERIFY_AAD)
            .map_err(|e| HermitixError::Protocol(format!("构造配对校验失败: {e}")))?;
        let mut verify = Vec::with_capacity(6 + ct.len());
        verify.extend_from_slice(&FRAME_MAGIC);
        verify.push(VERIFY_TAG);
        verify.extend_from_slice(&ct);

        for _ in 0..VERIFY_RETRIES {
            socket
                .send_to(&verify, host)
                .map_err(|e| HermitixError::Network(format!("发送配对校验失败: {e}")))?;
            match socket.recv_from(&mut buf) {
                Ok((n, _)) if n >= 5 && buf[..4] == FRAME_MAGIC => match buf[4] {
                    VERIFY_OK_TAG => {
                        // 响应方已用它的 input_key 解开校验（密钥一致=PIN 一致）；
                        // 再用 av_key 解它的回执，双保险。
                        let okctx = verify_ctx(ctx.av_key(), session_id, ctx.cipher);
                        return match okctx.decrypt_at(&buf[5..n], VERIFY_OK_AAD, seq) {
                            Ok(p) if p == VERIFY_OK_PLAINTEXT => {
                                tracing::info!(session_id = ?session_id, pin = !self.pin.is_empty(), "握手完成（Client，配对校验通过）");
                                Ok(HandshakeOutcome {
                                    ctx,
                                    host_state: host_session_state,
                                    fast_path: false,
                                    host_input_caps,
                                })
                            }
                            _ => Err(HermitixError::PinMismatch),
                        };
                    }
                    AUTH_FAIL_TAG => return Err(HermitixError::PinMismatch),
                    // R-26：主机明确拒绝（带稳定错误码）→ 如实转成领域错误，
                    // 用户看到「已被撤销（0x9002）」而不是只看到一个超时。
                    REJECT_TAG => {
                        let code = parse_reject_frame(&buf, n).unwrap_or(0);
                        return Err(reject_to_error(code));
                    }
                    // F-DIS-004：本次 PIN 错误触发了锁定 → 立即告知剩余秒数。
                    PIN_LOCKED_TAG => {
                        return Err(HermitixError::PinLocked {
                            retry_after_secs: parse_pin_locked_frame(&buf, n).unwrap_or(1),
                        });
                    }
                    _ => { /* 非握手包（如迟到的旧流量）：继续等 */ }
                },
                Ok(_) => { /* 过短包：继续等 */ }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                { /* 重发 */ }
                Err(e) => return Err(HermitixError::Network(format!("等待配对校验失败: {e}"))),
            }
        }
        Err(HermitixError::Network(format!(
            "等待配对校验超时（重试 {VERIFY_RETRIES} 次无响应）——主机可能未开启共享或防火墙拦截"
        )))
    }

    /// 信任模式确认往返：发 TRUST_OK（input_key 令牌）→ 收 TRUST_OK_ACK
    /// （av_key 令牌）。解开 = 双方同路径密钥一致；解不开 = 疑似中间人/记录
    /// 不一致，明确失败（绝不静默建会话）。
    fn trust_round(&self, socket: &UdpSocket, ctx: &SessionContext, host: &str) -> Result<()> {
        let mut tctx = verify_ctx(ctx.input_key(), ctx.session_id, ctx.cipher);
        let (ct, seq) = tctx
            .encrypt(TRUST_OK_PLAINTEXT, TRUST_OK_AAD)
            .map_err(|e| HermitixError::Protocol(format!("构造信任令牌失败: {e}")))?;
        let mut tok = Vec::with_capacity(6 + ct.len());
        tok.extend_from_slice(&FRAME_MAGIC);
        tok.push(TRUST_OK_TAG);
        tok.extend_from_slice(&ct);

        let mut buf = [0u8; 256];
        for _ in 0..VERIFY_RETRIES {
            socket
                .send_to(&tok, host)
                .map_err(|e| HermitixError::Network(format!("发送信任令牌失败: {e}")))?;
            match socket.recv_from(&mut buf) {
                Ok((n, _)) if n >= 5 && buf[..4] == FRAME_MAGIC => match buf[4] {
                    TRUST_OK_ACK_TAG => {
                        let okctx = verify_ctx(ctx.av_key(), ctx.session_id, ctx.cipher);
                        return match okctx.decrypt_at(&buf[5..n], TRUST_OK_ACK_AAD, seq) {
                            Ok(p) if p == TRUST_OK_PLAINTEXT => Ok(()),
                            _ => Err(HermitixError::Protocol(
                                "信任模式令牌校验失败，会话拒绝（疑似中间人）".into(),
                            )),
                        };
                    }
                    AUTH_FAIL_TAG => {
                        return Err(HermitixError::Protocol(
                            "信任模式校验被主机拒绝（互信记录不一致）".into(),
                        ));
                    }
                    _ => { /* 非握手包：继续等 */ }
                },
                Ok(_) => { /* 过短包：继续等 */ }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                { /* 重发 */ }
                Err(e) => return Err(HermitixError::Network(format!("等待信任通道确认失败: {e}"))),
            }
        }
        Err(HermitixError::Network(format!(
            "等待信任通道确认超时（重试 {VERIFY_RETRIES} 次无响应）——主机可能未开启共享或防火墙拦截"
        )))
    }
}

/// 握手响应方（Host）。
pub struct HandshakeResponder {
    identity: DeviceIdentity,
    pin: String,
    /// M4-A 会话状态探针（v0.3.5）：accept 时取一次附进 ACK 尾部。
    /// None = 未配置探针（bench/e2e 等宿主）：按 Available 回报，
    /// 客户端不弹引导卡片，与旧版行为一致。
    state_probe: Option<fn() -> HostSessionState>,
    /// v0.4.3 信任门：HELLO 带 TRUST_FAST_REQ 时调用，fp(client_pub) 命中
    /// Mutual 才走免 PIN 快速通道。None = 不启用快速通道（一律 PIN 路径，
    /// 旧主机语义）。用 `fn` 指针：responder 跨线程共享，无需生命周期参数。
    trust_gate: Option<fn(&[u8; 32]) -> bool>,
    /// 接入门（R-27 / 协议 §12）：返回 Some((错误码, 原因)) = 拒绝该客户端。
    ///
    /// 例：只读观看者已满 4 路（共享同一编码帧，超限即拒）。
    ///
    /// 用 `Arc<dyn Fn>` 而非裸 fn 指针：门要读**运行期状态**（已连接客户端表）。
    admission_gate: Option<AdmissionGate>,
    /// 撤销门（R-26 / 协议 §9）：命中 = 该客户端已被主机**撤销**，
    /// 握手在密钥派生之前即被拒绝，并回 REJECT + 0x9002。
    revocation_gate: Option<fn(&[u8; 32]) -> bool>,
    /// v0.8 输入能力探针（按键映射 P4 收尾）：accept 时取一次附进 ACK
    /// 尾部（bit0 = [`ACK_INPUT_CAP_FLAG_NO_WIN`]）。None = 未配置
    /// （bench/e2e）：按 0 回报（无预置不支持，全部可发）。
    input_caps_probe: Option<fn() -> u8>,
    /// v0.14.0（R5）本端加密算法策略。与对端能力位协商；协商失败 =
    /// 拒绝连接，绝不降级明文。默认 Auto。
    cipher_choice: hermitix_core::CipherChoice,
    /// PIN 尝试限速登记（按对端 IP 计数，F-DIS-004：5 次/60s）。
    ///
    /// 状态必须**跨 accept 调用**存活（否则攻击者重连一次即清零），因此
    /// 由主机运行时持有并以共享引用注入；None = 不启用限速（bench/旧行为）。
    pin_guard:
        Option<std::sync::Arc<std::sync::Mutex<hermitix_core::PinGuardRegistry<std::net::IpAddr>>>>,
}

/// 收包等待是否超时 ✓（统一判定口径 ✓）。
///
/// 来源实现的超时错误文案统一带「超时」✓（`UdpSource` ✓ / 调度器队列源 ✓），
/// 这里同时认系统错误码 ✓（10060 = WSAETIMEDOUT ✓）。
fn is_wait_timeout(e: &HermitixError) -> bool {
    let m = e.to_string();
    m.contains("超时") || m.contains("timed out") || m.contains("10060")
}
impl HandshakeResponder {
    pub fn new() -> Result<Self> {
        Self::with_pin("")
    }

    /// 带 PIN 模式：**临时身份**（bench/e2e/单测用，不落盘）。
    /// 生产主机用 [`Self::with_identity`] 传长期 `DeviceIdentity`。
    pub fn with_pin(pin: &str) -> Result<Self> {
        Self::with_identity(DeviceIdentity::ephemeral(), pin)
    }

    /// 长期身份 + PIN（生产入口）：重启不换密钥，客户端互信库才能跨连接命中。
    pub fn with_identity(identity: DeviceIdentity, pin: &str) -> Result<Self> {
        let pin = pin.trim();
        if !pin.is_empty() && !(pin.len() == 6 && pin.bytes().all(|b| b.is_ascii_digit())) {
            return Err(HermitixError::InvalidArgument("PIN 必须是 6 位数字".into()));
        }
        Ok(Self {
            identity,
            pin: pin.to_string(),
            state_probe: None,
            trust_gate: None,
            revocation_gate: None,
            admission_gate: None,
            input_caps_probe: None,
            cipher_choice: hermitix_core::CipherChoice::Auto,
            // 默认不启用 PIN 限速（bench/旧调用方）；生产主机经
            // `with_pin_guard` 注入共享登记表。
            pin_guard: None,
        })
    }

    /// 配置会话状态探针（M4-A，v0.3.5）：每次 accept 时调用一次，
    /// 结果随 ACK 尾部 1 字节回传客户端（驱动 M4-B 登录引导）。
    /// 用 `fn` 指针而非闭包：responder 跨线程共享，无需生命周期参数。
    pub fn with_state_probe(mut self, probe: fn() -> HostSessionState) -> Self {
        self.state_probe = Some(probe);
        self
    }

    /// 配置信任门（v0.4.3）：只有门返回 true 的对端公钥可走免 PIN 快速通道。
    /// 生产实现=「信任库 fp 命中 Mutual 且 level==Mutual」。
    /// 注入**撤销门**（R-26 / 协议 §9）：命中即拒绝握手并回 REJECT + 0x9002。
    ///
    /// 为什么撤销是**黏性**的：设备可能已丢失，PIN 可能被旁人看到——
    /// 被撤销的设备不得靠「知道当前 PIN」重新配对回来；只有主机侧显式解除撤销才恢复。
    /// 注入**接入门**（R-27 / 协议 §12）：命中即在密钥派生前拒绝并回 REJECT + 码。
    pub fn with_admission_gate(mut self, gate: AdmissionGate) -> Self {
        self.admission_gate = Some(gate);
        self
    }

    pub fn with_revocation_gate(mut self, gate: fn(&[u8; 32]) -> bool) -> Self {
        self.revocation_gate = Some(gate);
        self
    }

    pub fn with_trust_gate(mut self, gate: fn(&[u8; 32]) -> bool) -> Self {
        self.trust_gate = Some(gate);
        self
    }

    /// 配置输入能力探针（v0.8 按键映射 P4 收尾）：accept 时取一次附进 ACK
    /// 尾字节——主机侧一定不可注入的修饰位（bit0 = WIN）。客户端组合工具条
    /// 据此预置灰化按钮，不必逐个发送去撞 Nack。语义边界见
    /// [`ACK_INPUT_CAP_FLAG_NO_WIN`]：OS 级吞键不在此列（Nack 兜底）。
    pub fn with_input_caps_probe(mut self, probe: fn() -> u8) -> Self {
        self.input_caps_probe = Some(probe);
        self
    }

    /// 设置本端加密算法策略（v0.14.0 R5）。
    ///
    /// 与 HELLO 里的对端能力位协商出实际算法；无交集则**拒绝连接**
    /// （`accept` 返回 Protocol 错误），绝不降级明文。
    /// 默认 Auto：双方都支持时优先 AES（有硬件加速，吞吐与延迟都更好）。
    pub fn with_cipher_choice(mut self, choice: hermitix_core::CipherChoice) -> Self {
        self.cipher_choice = choice;
        self
    }

    /// 本 host 的公钥（供 UI 显示指纹）。
    pub fn public_key(&self) -> [u8; 32] {
        self.identity.public_bytes()
    }

    /// 接受握手，返回（会话上下文，对端地址，客户端设备名）。
    ///
    /// 尊重调用方预设的 socket 读超时：默认阻塞等待；常驻 Host 可设置短超时，
    /// 周期性检查停止标志，避免“停止共享”卡在等待 HELLO。
    /// 客户端配对码错误（校验往返解不开）时返回 [`HermitixError::PinMismatch`]，
    /// 主机不会进入串流状态。
    /// 接受握手，返回（会话上下文，对端地址，客户端设备名）。
    ///
    /// 尊重调用方预设的 socket 读超时：默认阻塞等待；常驻 Host 可设置短超时，
    /// 周期性检查停止标志，避免“停止共享”卡在等待 HELLO。
    /// 客户端配对码错误（校验往返解不开）时返回 [`HermitixError::PinMismatch`]，
    /// 主机不会进入串流状态。
    pub fn accept(&self, socket: &UdpSocket) -> Result<(SessionContext, String, String)> {
        let mut src = UdpSource::new(socket);
        self.accept_from(&mut src)
    }

    /// 接受握手（**收包来源可插拔** ✓）。
    ///
    /// S1.2（缺陷 D-01 修复）：主机要同时给多台客户端握手（协议 §12：只读观看者
    /// 最多 4 路 ✓），而一个 UDP socket 只能有**一个**读者 ✓ → 握手若自己
    /// `recv_from` ✓，就会与已建立会话的线程**抢读** ✓（谁先读到谁处理 ✓），
    /// 新客户端的 HELLO 会被吞掉 ✓ → 表现为「配对失败」✓。
    ///
    /// 因此握手改为从 [`PacketSource`] 取包 ✓：单客户端路径用 [`UdpSource`] ✓
    ///（语义与旧实现完全一致 ✓），多客户端路径用调度器队列 ✓。
    pub fn accept_from(
        &self,
        src: &mut dyn PacketSource,
    ) -> Result<(SessionContext, String, String)> {
        let (payload, from) = src
            .recv()
            .map_err(|e| HermitixError::Network(format!("等待 HELLO 失败: {e}")))?;
        let n = payload.len();
        let buf = payload.as_slice();
        if n < HELLO_LEN || buf[..4] != FRAME_MAGIC || buf[4] != HELLO_TAG {
            return Err(HermitixError::Protocol("收到非法 HELLO".into()));
        }
        let mut client_pub = [0u8; 32];
        client_pub.copy_from_slice(&buf[5..37]);
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&buf[37..53]);
        // 设备名：新格式（n >= 54）解析；旧格式/空名回退。
        let mut client_name = String::new();
        let mut declared_len = 0usize;
        if n >= HELLO_NAMED_MIN {
            declared_len = (buf[53] as usize).min(n - HELLO_NAMED_MIN).min(NAME_MAX);
            client_name =
                String::from_utf8_lossy(&buf[HELLO_NAMED_MIN..HELLO_NAMED_MIN + declared_len])
                    .trim()
                    .to_string();
        }
        if client_name.is_empty() {
            client_name = "未知设备".to_string();
        }
        // v0.4.3：设备名之后可选 1 字节 flags（恰好多 1 字节时才解析，
        // 旧客户端帧长不变 → 无 flags → 走 PIN 路径，后向兼容）。
        let name_end = HELLO_NAMED_MIN + declared_len;
        let hello_flags = if n > name_end { buf[name_end] } else { 0 };
        // v0.6：flags 之后可选协议版本字节（新客户端恒附 flags+version 两尾字节；
        // 旧客户端至多 1 尾字节 → LEGACY）。
        let negotiated = negotiate_version(PROTOCOL_VERSION, parse_hello_version(buf, n, name_end));
        // v0.7：version 之后可选**媒体能力**字节（R1 HDR 发送门的客户端侧依据；
        // 缺失 = 旧客户端 = 0 = 按 8bit SDR 推流）。
        let client_media_caps = parse_hello_caps(buf, n, name_end);
        // v0.14.0：再之后可选**加密套件能力**字节。缺失 = 旧客户端（只支持 AES）；
        // 与媒体能力分字节，禁止复用同一 u8 的不同语义位。
        let client_cipher_caps = parse_hello_cipher_offer(buf, n, name_end);

        // 快速通道判定：客户端请求 **且** 本机信任库认这个公钥（Mutual）。
        // 伪造标志无意义——密钥路径由主机选定（§6.2-2）。
        let fast_path = hello_flags & HELLO_FLAG_TRUST_REQ != 0
            && self.trust_gate.is_some_and(|g| g(&client_pub));

        // 协议 §9 / R-26：撤销墓碑 = **黏性拒绝**（在密钥派生与 PIN 限速之前）——
        // 被撤销的设备不得靠 PIN 重新配对回来；主机如实回 REJECT + 0x9002，
        // 客户端据此显示「已被撤销」而不是只看到一个超时。
        if self.revocation_gate.is_some_and(|g| g(&client_pub)) {
            let _ = src.send(
                &reject_frame(hermitix_core::error_codes::DEVICE_REVOKED),
                from,
            );
            return Err(HermitixError::TrustRevoked(
                "该设备已被主机撤销（协议 §9 撤销墓碑）".into(),
            ));
        }

        // R-27 / 协议 §12：接入门（如只读观看者已满 4 路）→ 在密钥派生前拒绝，
        // 并如实回 REJECT + 稳定错误码（客户端看到原因，而不是一个超时）。
        if let Some(gate) = &self.admission_gate {
            if let Some((code, reason)) = gate(&client_pub) {
                let _ = src.send(&reject_frame(code), from);
                return Err(HermitixError::Protocol(format!(
                    "主机拒绝连接（0x{code:04X}）：{reason}"
                )));
            }
        }

        // F-DIS-004 PIN 限速：本来源仍在锁定期 → **在密钥派生之前**就拒绝。
        // 提前拒绝的意义：锁定窗口内攻击者拿不到任何密码学反馈（连派生都不做），
        // 猜码的边际成本为零；也避免拿不到 PIN 却消耗主机 CPU 做 X25519。
        // 信任快速通道不受 PIN 限速约束（它根本不用 PIN，且公钥由信任库背书）。
        if !fast_path {
            if let Some(guard) = &self.pin_guard {
                let mut g = guard.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(remaining) = g.lock_remaining(&from.ip(), std::time::Instant::now()) {
                    let secs = remaining.as_secs().max(1) as u32;
                    let _ = src.send(&pin_locked_frame(secs), from);
                    return Err(HermitixError::PinLocked {
                        retry_after_secs: secs,
                    });
                }
            }
        }

        let shared = self.identity.diffie_hellman(client_pub);
        let keys = if fast_path {
            derive_session_keys_trusted(&salt, &shared)
        } else {
            derive_session_keys(&pin_salt(&salt, &self.pin), &shared)
        }
        .map_err(|e| HermitixError::Protocol(format!("派生会话密钥失败: {e}")))?;
        let mut session_id = [0u8; 4];
        session_id.copy_from_slice(&salt[0..4]);

        let mut ack = Vec::with_capacity(ACK_CIPHER_LEN);
        ack.extend_from_slice(&FRAME_MAGIC);
        ack.push(ACK_TAG);
        ack.extend_from_slice(&self.identity.public_bytes());
        ack.extend_from_slice(&session_id);
        // M4-A：尾部附主机会话状态（探针未配置 = Available）。旧客户端只按
        // 最小长度解析 ACK，这 1 个额外字节被安全忽略——向后兼容的关键。
        let state = self
            .state_probe
            .map_or(HostSessionState::Available, |p| p());
        ack.push(state.to_byte());
        // v0.4.3：再附 flags（确认位）。同样被旧客户端安全忽略。
        ack.push(if fast_path { ACK_FLAG_TRUST_ACK } else { 0 });
        // v0.6：再附协议版本字节（新客户端按位次协商；旧客户端安全忽略）。
        ack.push(PROTOCOL_VERSION);
        // v0.8：再附主机输入能力位（组合工具条预提示；旧客户端安全忽略）。
        let input_caps = self.input_caps_probe.map_or(0, |p| p());
        ack.push(input_caps);
        // v0.14.0（R5）：按客户端**加密套件能力**协商，并把选定值回传。
        // 协商失败 = 明确拒绝，绝不降级明文，也绝不静默换成别的算法。
        let cipher = negotiate_cipher_from_offer(self.cipher_choice, client_cipher_caps)
            .ok_or_else(|| {
                let peer_desc = match client_cipher_caps {
                    None => "旧客户端（仅 AES-GCM）".to_string(),
                    Some(bitmap) => format!("对端仅支持 {bitmap:#04x} 位"),
                };
                let err = HermitixError::Protocol(format!(
                    "加密算法协商失败：本端要求 {:?}，{peer_desc}",
                    self.cipher_choice
                ));
                // 回一个明确的拒绝帧，客户端不必等 ACK 超时才知道原因。
                let _ = src.send(&[FRAME_MAGIC.as_ref(), &[CIPHER_FAIL_TAG]].concat(), from);
                err
            })?;
        ack.push(cipher.bit());
        src.send(&ack, from)
            .map_err(|e| HermitixError::Network(format!("发送 ACK 失败: {e}")))?;

        // 校验往返（PIN 路径）或信任令牌往返（快速通道）——同一把 socket 同一 ctx。
        let ctx = SessionContext {
            session_id,
            epoch: 1,
            keys,
            peer_pubkey: client_pub,
            protocol_version: negotiated,
            peer_caps: client_media_caps,
            cipher,
        };
        let outcome = if fast_path {
            self.trust_round(src, &ctx, from)
        } else {
            self.verify_round(src, &ctx, from)
        };
        match outcome {
            VerifyOutcome::Ok => {
                // F-DIS-004：配对成功 → 清零该来源的失败计数（凭据正确就不该累计）。
                // 只在 PIN 路径清：快速通道本来就不计入 PIN 失败。
                if !fast_path {
                    if let Some(guard) = &self.pin_guard {
                        guard
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .record_success(&from.ip());
                    }
                }
                if fast_path {
                    tracing::info!(session_id = ?session_id, client = %client_name, "握手完成（Host，互信快速通道免配对码）");
                } else {
                    tracing::info!(session_id = ?session_id, pin = !self.pin.is_empty(), client = %client_name, "握手完成（Host，配对校验通过）");
                }
                Ok((ctx, from.to_string(), client_name))
            }
            VerifyOutcome::Rejected => {
                if fast_path {
                    // 快速通道令牌解不开 = 对端密钥不同 = 疑似中间人/记录不一致：
                    // 明确拒绝（不同于 PIN 错误的文案，UI 映射到「重新配对」）。
                    Err(HermitixError::Protocol(
                        "信任模式校验失败：对端无法用互信密钥确认，已拒绝".into(),
                    ))
                } else {
                    Err(HermitixError::PinMismatch)
                }
            }
            VerifyOutcome::Timeout => Err(HermitixError::Network(
                "等待客户端配对校验超时——网络丢包或对端异常退出".into(),
            )),
            VerifyOutcome::Locked(secs) => Err(HermitixError::PinLocked {
                retry_after_secs: secs,
            }),
        }
    }

    /// 注入 PIN 尝试限速登记表（按对端 IP 计数）。
    ///
    /// 主机运行时持有该对象并跨 accept 循环复用——限速状态若随 responder
    /// 重建而清零，攻击者每次重连即可重置计数，限速形同虚设。
    pub fn with_pin_guard(
        mut self,
        guard: std::sync::Arc<std::sync::Mutex<hermitix_core::PinGuardRegistry<std::net::IpAddr>>>,
    ) -> Self {
        self.pin_guard = Some(guard);
        self
    }

    /// 信任模式确认往返（快速通道）：收 TRUST_OK（input_key 令牌）→ 解密 →
    /// 回 TRUST_OK_ACK（av_key 令牌）。解不开 = 对端密钥不同：AUTH_FAIL + 拒绝。
    fn trust_round(
        &self,
        src: &mut dyn PacketSource,
        ctx: &SessionContext,
        peer: std::net::SocketAddr,
    ) -> VerifyOutcome {
        src.set_wait_limit(Duration::from_millis(VERIFY_TIMEOUT_MS));
        let tctx = verify_ctx(ctx.input_key(), ctx.session_id, ctx.cipher);
        // 总等待 ≈ VERIFY_TIMEOUT_MS × (VERIFY_RETRIES + 1)，容忍客户端重发间隔。
        for _ in 0..(VERIFY_RETRIES + 1) {
            match src.recv_from_peer(peer) {
                Ok((payload, from)) => {
                    let n = payload.len();
                    let buf = payload.as_slice();
                    if n >= 5 && buf[..4] == FRAME_MAGIC && buf[4] == TRUST_OK_TAG {
                        let opened = tctx
                            .decrypt_at(&buf[5..n], TRUST_OK_AAD, 0)
                            .map(|p| p == TRUST_OK_PLAINTEXT)
                            .unwrap_or(false);
                        if opened {
                            let mut okctx = verify_ctx(ctx.av_key(), ctx.session_id, ctx.cipher);
                            if let Ok((ct, _)) = okctx.encrypt(TRUST_OK_PLAINTEXT, TRUST_OK_ACK_AAD)
                            {
                                let mut ok = Vec::with_capacity(6 + ct.len());
                                ok.extend_from_slice(&FRAME_MAGIC);
                                ok.push(TRUST_OK_ACK_TAG);
                                ok.extend_from_slice(&ct);
                                let _ = src.send(&ok, from);
                            }
                            return VerifyOutcome::Ok;
                        }
                        let _ = src.send(&[FRAME_MAGIC.as_ref(), &[AUTH_FAIL_TAG]].concat(), from);
                        return VerifyOutcome::Rejected;
                    }
                    // 其他包（含迟到 VERIFY）：继续等 ✓
                }
                Err(ref e) if is_wait_timeout(e) => { /* 继续等 */ }
                Err(_) => return VerifyOutcome::Timeout,
            }
        }
        VerifyOutcome::Timeout
    }

    /// 校验往返实现：收 VERIFY → 解密 → 回 VERIFY_OK / AUTH_FAIL。
    fn verify_round(
        &self,
        src: &mut dyn PacketSource,
        ctx: &SessionContext,
        peer: std::net::SocketAddr,
    ) -> VerifyOutcome {
        src.set_wait_limit(Duration::from_millis(VERIFY_TIMEOUT_MS));
        let vctx = verify_ctx(ctx.input_key(), ctx.session_id, ctx.cipher);
        // 总等待 ≈ VERIFY_TIMEOUT_MS × (VERIFY_RETRIES + 1)，容忍客户端重发间隔。
        for _ in 0..(VERIFY_RETRIES + 1) {
            match src.recv_from_peer(peer) {
                Ok((payload, from)) => {
                    let n = payload.len();
                    let buf = payload.as_slice();
                    if n >= 5 && buf[..4] == FRAME_MAGIC && buf[4] == VERIFY_TAG {
                        let opened = vctx
                            .decrypt_at(&buf[5..n], VERIFY_AAD, 0)
                            .map(|p| p == VERIFY_PLAINTEXT)
                            .unwrap_or(false);
                        if opened {
                            // 用 av_key 封回执（与校验密文不同密钥，双密钥确认）。
                            let mut okctx = verify_ctx(ctx.av_key(), ctx.session_id, ctx.cipher);
                            if let Ok((ct, _)) = okctx.encrypt(VERIFY_OK_PLAINTEXT, VERIFY_OK_AAD) {
                                let mut ok = Vec::with_capacity(6 + ct.len());
                                ok.extend_from_slice(&FRAME_MAGIC);
                                ok.push(VERIFY_OK_TAG);
                                ok.extend_from_slice(&ct);
                                let _ = src.send(&ok, from);
                            }
                            return VerifyOutcome::Ok;
                        }
                        // 解不开 = 对端密钥不同 = PIN 不一致：明确告知后拒绝。
                        // F-DIS-004：登记一次失败；达到阈值即锁定并回锁定帧（带剩余秒数）。
                        let mut locked_secs = None;
                        if let Some(guard) = &self.pin_guard {
                            let mut g = guard.lock().unwrap_or_else(|e| e.into_inner());
                            let outcome = g.record_failure(&from.ip(), std::time::Instant::now());
                            if let hermitix_core::PinAttemptOutcome::Locked { retry_after_secs } =
                                outcome
                            {
                                locked_secs = Some(retry_after_secs as u32);
                            }
                        }
                        match locked_secs {
                            Some(secs) => {
                                let _ = src.send(&pin_locked_frame(secs), from);
                                return VerifyOutcome::Locked(secs);
                            }
                            None => {
                                let _ = src
                                    .send(&[FRAME_MAGIC.as_ref(), &[AUTH_FAIL_TAG]].concat(), from);
                            }
                        }
                        return VerifyOutcome::Rejected;
                    }
                    // 其他包：继续等 ✓
                }
                Err(ref e) if is_wait_timeout(e) => { /* 继续等 */ }
                Err(_) => return VerifyOutcome::Timeout,
            }
        }
        VerifyOutcome::Timeout
    }
}

/// 校验往返结果。
enum VerifyOutcome {
    Ok,
    Rejected,
    /// PIN 错误次数达阈值 → 已锁定并回锁定帧（携带剩余秒数）。
    Locked(u32),
    Timeout,
}
