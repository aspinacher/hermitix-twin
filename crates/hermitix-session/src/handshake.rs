//! hermitix-session/src/lib.rs 的一部分（按规则 22 拆出）。

use super::*;

/// 握手发起方（Client）。
pub struct HandshakeInitiator {
    identity: DeviceIdentity,
    salt: [u8; 16],
    pin: String,
    /// 记录」时置位；权威判定在主机侧查库，伪造标志无意义（§6.2-2）。
    trust_fast: bool,
    /// HELLO 尾部**媒体能力**位（v0.7，R1 HDR）。只承载 HEVC/HDR 等媒体语义，
    media_caps: u8,
    /// 客户端请求的 HDR 模式（R5）：随媒体字节的 bit1-2 下发，与能力位分位。
    /// 默认 Auto（跟随源）——与旧客户端行为一致（旧端不发此位=0=Auto）。
    hdr_request: HdrMode,
    cipher_caps: Option<u8>,
    /// 批准挂起通知钩子（B1 阶段2b 客户端等待态）：收到 HOLD 帧时回调，
    /// 参数 = 批准等待窗口（秒）。只要求 Send 不要求 Sync：回调在握手线程
    /// 自身同步执行，钩子可持有 UI 通道（mpsc::Sender 非 Sync）。
    hold_hook: Option<Arc<dyn Fn(u64) + Send>>,
}

impl HandshakeInitiator {
    /// 无 PIN 模式（兼容旧调用）：**临时身份**，不落盘。
    pub fn new() -> Result<Self> {
        Self::with_pin("")
    }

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
            hold_hook: None,
        })
    }

    /// 未确认自动回落 PIN + VERIFY（对旧主机/未互信主机透明）。
    pub fn with_trust_fast(mut self, on: bool) -> Self {
        self.trust_fast = on;
        self
    }

    /// 上报客户端**媒体能力**位（v0.7，R1 HDR）：按位或叠加（当前仅
    /// [`HELLO_CAP_FLAG_HEVC`]）。旧主机多收的尾字节被安全忽略。
    ///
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

    ///
    /// 主机据此协商：Auto 客户端两种都报；强制档只报那一位——
    /// 主机若强制另一种，协商会失败并明确拒绝，而不是静默换算法。
    ///
    /// OR 进同一个 u8，HEVC bit0 会被主机误读为「支持 AES」，从而静默破坏
    /// 客户端的强制 ChaCha 选择。
    pub fn with_cipher_choice(mut self, choice: hermitix_core::CipherChoice) -> Self {
        self.cipher_caps = Some(choice_to_cipher_bitmap(choice));
        self
    }

    /// 注入批准挂起通知钩子（阶段2b）：收到 HOLD 帧（主机批准挂起）时回调，
    /// 参数 = 等待窗口秒数——主机应用据此向用户展示「等待主机批准」。
    /// None = 静默等待（旧行为零变化；不走批准流程的主机永不发 HOLD 帧）。
    pub fn with_hold_hook(mut self, hook: Arc<dyn Fn(u64) + Send>) -> Self {
        self.hold_hook = Some(hook);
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
        // 阶段2a 主机批准挂起：批准模式主机可能回 HOLD 帧（已进待批准清单、
        // 等待主机裁决）——收到后按帧携带的窗口延长等待，等继续帧（ACK 或最终
        // REJECT）。不走批准流程的主机永不发该帧：此路径行为零变化。
        let mut holding = false;
        let n = loop {
            let (n, _) = match socket.recv_from(&mut buf) {
                Ok(v) => v,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    return Err(if holding {
                        HermitixError::Protocol("待主机批准超时（等待确认期间主机无响应）".into())
                    } else {
                        HermitixError::Network(format!("等待 ACK 失败: {e}"))
                    });
                }
                Err(e) => {
                    return Err(HermitixError::Network(format!("等待 ACK 失败: {e}")));
                }
            };
            if let Some(wait_secs) = parse_approval_hold_frame(&buf, n) {
                // 阶段2b：HOLD 到达即通知调用方（UI 等待态展示；同步回调，勿阻塞）。
                if let Some(hook) = &self.hold_hook {
                    hook(wait_secs);
                }
                holding = true;
                socket
                    .set_read_timeout(Some(
                        std::time::Duration::from_secs(wait_secs)
                            + std::time::Duration::from_secs(HOLD_CLIENT_MARGIN_SECS),
                    ))
                    .map_err(|e| HermitixError::Network(e.to_string()))?;
                continue;
            }
            break n;
        };
        // 回归常规握手节奏：后续 VERIFY/TRUST_OK 往返有自己的重试预算。
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(HANDSHAKE_TIMEOUT_MS)))
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        if n >= 5 && buf[..4] == FRAME_MAGIC && buf[4] == CIPHER_FAIL_TAG {
            return Err(HermitixError::Protocol(
                "加密算法协商失败：主机与本机没有共同支持的加密套件".into(),
            ));
        }
        // 用户看到「已被撤销（0x9002）」而不是「收到非法握手响应」。
        if let Some(code) = parse_reject_frame(&buf, n) {
            return Err(reject_to_error_with_detail(
                code,
                parse_reject_detail(&buf, n),
            ));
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
        let cipher = parse_ack_cipher(&buf, n);
        // 客户端也必须校验主机选择：旧主机可能忽略新能力字节并静默改选 AES。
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
                    // 用户看到「已被撤销（0x9002）」而不是只看到一个超时。
                    REJECT_TAG => {
                        let code = parse_reject_frame(&buf, n).unwrap_or(0);
                        return Err(reject_to_error_with_detail(
                            code,
                            parse_reject_detail(&buf, n),
                        ));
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
