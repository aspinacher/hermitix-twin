//! 握手响应方（Host）—— 按规则 22 从 `handshake.rs` 拆出。
//!
//! 拆出理由：母件同时容纳发起方与响应方后超过 800 行上限。二者语义独立
//! （一侧发起握手、一侧应答），共享的常量/类型经 `use super::*` 取得。
//!
//! 公开路径经 `hermitix_session` 的 re-export 不变，调用方无需改 import。

use super::*;

/// 握手响应方（Host）。
pub struct HandshakeResponder {
    identity: DeviceIdentity,
    pin: String,
    /// None = 未配置探针（bench/e2e 等宿主）：按 Available 回报，
    state_probe: Option<fn() -> HostSessionState>,
    /// Mutual 才走免 PIN 快速通道。None = 不启用快速通道（一律 PIN 路径，
    /// 旧主机语义）。用 `fn` 指针：responder 跨线程共享，无需生命周期参数。
    trust_gate: Option<fn(&[u8; 32]) -> bool>,
    ///
    /// 例：只读观看者已满 4 路（共享同一编码帧，超限即拒）。
    ///
    /// 用 `Arc<dyn Fn>` 而非裸 fn 指针：门要读**运行期状态**（已连接客户端表）。
    admission_gate: Option<AdmissionGate>,
    /// 握手在密钥派生之前即被拒绝，并回 REJECT + 0x9002。
    revocation_gate: Option<fn(&[u8; 32]) -> bool>,
    /// v0.8 输入能力探针（按键映射 P4 收尾）：accept 时取一次附进 ACK
    /// 尾部（bit0 = [`ACK_INPUT_CAP_FLAG_NO_WIN`]）。None = 未配置
    /// （bench/e2e）：按 0 回报（无预置不支持，全部可发）。
    input_caps_probe: Option<fn() -> u8>,
    /// 拒绝连接，绝不降级明文。默认 Auto。
    cipher_choice: hermitix_core::CipherChoice,
    /// PIN 尝试限速登记（按对端 IP 计数，F-DIS-004：5 次/60s）。
    ///
    /// 状态必须**跨 accept 调用**存活（否则攻击者重连一次即清零），因此
    /// 由主机运行时持有并以共享引用注入；None = 不启用限速（bench/旧行为）。
    pin_guard:
        Option<std::sync::Arc<std::sync::Mutex<hermitix_core::PinGuardRegistry<std::net::IpAddr>>>>,
    /// 主机侧批准策略钩子：「陌生设备」（trust_gate 不认其公钥）连接时改走主机批准，
    /// 不再走 PIN 引导。None = 旧 PIN 行为。与 admission_gate 同为 `Arc<dyn Fn>`（读改 ApprovalManager 运行期状态）。
    approval_policy: Option<ApprovalPolicy>,
    /// 主机批准挂起注册表（阶段2a）：注入且本机 PIN 为空（批准模式主机=已移除 PIN）时，
    /// 陌生设备走「待批准清单 + 握手挂起」协议（见 [`ApprovalManager`]）。
    /// None = 旧行为（策略钩子立即 REJECT 或 PIN 路径）。
    approval_hold: Option<Arc<ApprovalManager>>,
}

fn is_wait_timeout(e: &HermitixError) -> bool {
    let m = e.to_string();
    m.contains("超时") || m.contains("timed out") || m.contains("10060")
}
impl HandshakeResponder {
    pub fn new() -> Result<Self> {
        Self::with_pin("")
    }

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
            approval_policy: None,
            approval_hold: None,
        })
    }

    /// 结果随 ACK 尾部 1 字节回传客户端（驱动 M4-B 登录引导）。
    /// 用 `fn` 指针而非闭包：responder 跨线程共享，无需生命周期参数。
    pub fn with_state_probe(mut self, probe: fn() -> HostSessionState) -> Self {
        self.state_probe = Some(probe);
        self
    }

    /// 生产实现=「信任库 fp 命中 Mutual 且 level==Mutual」。
    ///
    /// 为什么撤销是**黏性**的：设备可能已丢失，PIN 可能被旁人看到——
    /// 被撤销的设备不得靠「知道当前 PIN」重新配对回来；只有主机侧显式解除撤销才恢复。
    pub fn with_admission_gate(mut self, gate: AdmissionGate) -> Self {
        self.admission_gate = Some(gate);
        self
    }

    /// 注入批准策略（生产主机挂 ApprovalManager）。未注入时维持旧 PIN 行为。
    pub fn with_approval_policy(mut self, policy: ApprovalPolicy) -> Self {
        self.approval_policy = Some(policy);
        self
    }

    /// 注入主机批准挂起注册表（阶段2a，生产主机挂 [`ApprovalManager`]）。
    /// 仅本机 PIN 为空（批准模式主机=已移除 PIN）时生效；PIN 非空时 PIN 流程原样保留。
    pub fn with_approval_hold(mut self, hold: Arc<ApprovalManager>) -> Self {
        self.approval_hold = Some(hold);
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

    ///
    /// S1.2（缺陷 D-01 修复）：主机要同时给多台客户端握手（协议 §12：只读观看者
    ///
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
        // 旧客户端帧长不变 → 无 flags → 走 PIN 路径，后向兼容）。
        let name_end = HELLO_NAMED_MIN + declared_len;
        let hello_flags = if n > name_end { buf[name_end] } else { 0 };
        // v0.6：flags 之后可选协议版本字节（新客户端恒附 flags+version 两尾字节；
        // 旧客户端至多 1 尾字节 → LEGACY）。
        let negotiated = negotiate_version(PROTOCOL_VERSION, parse_hello_version(buf, n, name_end));
        // v0.7：version 之后可选**媒体能力**字节（R1 HDR 发送门的客户端侧依据；
        // 缺失 = 旧客户端 = 0 = 按 8bit SDR 推流）。
        let client_media_caps = parse_hello_caps(buf, n, name_end);
        // 与媒体能力分字节，禁止复用同一 u8 的不同语义位。
        let client_cipher_caps = parse_hello_cipher_offer(buf, n, name_end);

        // 快速通道判定：客户端请求 **且** 本机信任库认这个公钥（Mutual）。
        // 伪造标志无意义——密钥路径由主机选定（§6.2-2）。
        let mut fast_path = hello_flags & HELLO_FLAG_TRUST_REQ != 0
            && self.trust_gate.is_some_and(|g| g(&client_pub));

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

        // 并如实回 REJECT + 稳定错误码（客户端看到原因，而不是一个超时）。
        if let Some(gate) = &self.admission_gate {
            if let Some((code, reason)) = gate(&client_pub) {
                let _ = src.send(&reject_frame(code), from);
                return Err(HermitixError::Protocol(format!(
                    "主机拒绝连接（0x{code:04X}）：{reason}"
                )));
            }
        }

        // 主机侧批准：陌生设备（信任库不认其公钥）→ 主机审批路由。
        // **仅本机 PIN 为空时生效**（批准模式主机=已移除 PIN）：PIN 非空则 PIN 流程
        // 原样保留（旧主机/既有测试/twin 现行 e2e 不受影响）。
        // 放在准入门之后、PIN 限速之前：批准接管后不再消耗 PIN 限速额度。
        let device_trusted = self.trust_gate.is_some_and(|g| g(&client_pub));
        if !device_trusted && self.pin.is_empty() {
            let sec_generic =
                hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SEC);
            // ① 批准挂起（阶段2a，注入注册表时）：待批准条目 + 握手挂起——
            // 客户端收 HOLD 帧等待继续；批准→握手继续/拒绝→拒绝/超时→超时拒绝。
            let mut approval_held = false;
            if let Some(hold) = &self.approval_hold {
                // 策略钩子优先（若注入）：Rejected → 立即拒（限速/拒绝记忆路由不变）；
                // Pending（或无策略）→ 进挂起注册表等待。
                if let Some(policy) = &self.approval_policy {
                    if policy(&client_pub, &client_name, from) == ApprovalDecision::Rejected {
                        let _ = src.send(
                            &reject_frame_with_detail(sec_generic, REJECT_DETAIL_HOST_REJECTED),
                            from,
                        );
                        return Err(HermitixError::Protocol("主机拒绝该设备连接".into()));
                    }
                }
                match hold.route(&client_pub, &client_name, from) {
                    crate::approval::HoldRoute::Rejected => {
                        // 拒绝记忆/限速：不弹，直接拒。
                        let _ = src.send(
                            &reject_frame_with_detail(sec_generic, REJECT_DETAIL_HOST_REJECTED),
                            from,
                        );
                        return Err(HermitixError::Protocol("主机拒绝该设备连接".into()));
                    }
                    crate::approval::HoldRoute::Wait(rx) => {
                        // HOLD 帧：告知客户端「已进待批准清单，窗口内等待主机裁决」
                        // （客户端按窗口延长 ACK 等待，不在 3 秒处超时）。
                        let _ = src.send(&approval_hold_frame(hold.timeout().as_secs()), from);
                        let outcome = match rx.recv_timeout(hold.timeout()) {
                            Ok(o) => o,
                            // 超时 / 条目被其他路径清掉（断连）→ 均按批准超时收场。
                            Err(_) => crate::approval::HoldOutcome::TimedOut,
                        };
                        // 超时/断连：摘除待批准条目（不写拒绝记忆——可重试再弹）。
                        if matches!(outcome, crate::approval::HoldOutcome::TimedOut) {
                            hold.expire(&client_pub);
                        }
                        match outcome {
                            crate::approval::HoldOutcome::Approved => {
                                // 互信已落账：快速通道重评（TRUST_REQ + 信任门；
                                // 库已含新记录——客户端请求快速通道即命中）。
                                fast_path = hello_flags & HELLO_FLAG_TRUST_REQ != 0
                                    && self.trust_gate.is_some_and(|g| g(&client_pub));
                                tracing::info!(
                                    peer = %from,
                                    client = %client_name,
                                    "主机批准陌生设备：握手继续，互信已落账"
                                );
                                approval_held = true;
                            }
                            crate::approval::HoldOutcome::Rejected => {
                                let _ = src.send(
                                    &reject_frame_with_detail(
                                        sec_generic,
                                        REJECT_DETAIL_HOST_REJECTED,
                                    ),
                                    from,
                                );
                                return Err(HermitixError::Protocol("主机拒绝该设备连接".into()));
                            }
                            crate::approval::HoldOutcome::TimedOut => {
                                let _ = src.send(
                                    &reject_frame_with_detail(
                                        sec_generic,
                                        REJECT_DETAIL_APPROVAL_TIMEOUT,
                                    ),
                                    from,
                                );
                                return Err(HermitixError::Protocol(
                                    "新设备待主机批准超时（主机未在时限内确认）".into(),
                                ));
                            }
                        }
                    }
                }
            }
            // ② 旧路径（未注入挂起注册表——twin 现状）：策略钩子立即 REJECT
            // （Pending → +0x01 待批准 detail，客户端退避重试；Rejected → +0x02）。零行为变化。
            if !approval_held {
                if let Some(policy) = &self.approval_policy {
                    match policy(&client_pub, &client_name, from) {
                        ApprovalDecision::Pending => {
                            let _ = src.send(
                                &reject_frame_with_detail(
                                    sec_generic,
                                    REJECT_DETAIL_APPROVAL_PENDING,
                                ),
                                from,
                            );
                            return Err(HermitixError::Protocol("新设备待主机批准".into()));
                        }
                        ApprovalDecision::Rejected => {
                            let _ = src.send(
                                &reject_frame_with_detail(sec_generic, REJECT_DETAIL_HOST_REJECTED),
                                from,
                            );
                            return Err(HermitixError::Protocol("主机拒绝该设备连接".into()));
                        }
                    }
                }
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
        ack.push(if fast_path { ACK_FLAG_TRUST_ACK } else { 0 });
        // v0.6：再附协议版本字节（新客户端按位次协商；旧客户端安全忽略）。
        ack.push(PROTOCOL_VERSION);
        // v0.8：再附主机输入能力位（组合工具条预提示；旧客户端安全忽略）。
        let input_caps = self.input_caps_probe.map_or(0, |p| p());
        ack.push(input_caps);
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
