//! 双端运行时会话（host/client 主循环）。
//! 实现按规则 22（单代码文件 ≤800 行）拆到 `runtime/` 子模块，公开路径不变。

use self::client_frames::*;
use self::control_arbitration::ControlDecision;
use self::frame::*;
use self::host_cpu::*;
use self::host_gpu::*;
use self::host_session::*;
use self::io::*;
use self::pipe::*;
use self::router::*;
use self::stream::*;
use self::types::*;
use crate::{tr, trf};

impl Runtime {
    pub fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            handles: Vec::new(),
            input_handle: Arc::new(Mutex::new(None)),
            display_handle: Arc::new(Mutex::new(None)),
            command_handle: Arc::new(Mutex::new(None)),
            audio_volume: Arc::new(AtomicU32::new(0.8f32.to_bits())),
            audio_on: Arc::new(AtomicBool::new(true)),
            input_target: Arc::new(Mutex::new(format!("127.0.0.1:{}", bind_port()))),
            video_settings: Arc::new(Mutex::new(VideoSettings::default())),
            audio_jitter_frames: Arc::new(AtomicU32::new(3)),
            host_pin: Arc::new(Mutex::new(String::new())),
            host_listen_actual: Arc::new(AtomicU32::new(0)),
            host_port_mode: hermitix_core::PortMode::Auto,
            // R-8：发现地址缓存（主机名 → 地址/端口），UI 每次 mDNS 轮询后发布。
            discovered_hosts: Arc::new(Mutex::new(HashMap::new())),
            revoked_peers: Arc::new(Mutex::new(HashSet::new())),
            producer_pool: Arc::new(crate::runtime::producer_pool::ProducerPool::new()),
            session_handles: Arc::new(Mutex::new(Vec::new())),
            host_clients: Arc::new(Mutex::new(BTreeMap::new())),
            // B1 阶段2b：批准管理器在 accept 循环外建一次（session 层阶段2a API），
            // Arc 共享——待批准记录跨连接/跨 responder 重建存活。
            approval_mgr: Arc::new(hermitix_session::ApprovalManager::new()),
            host_pin_guard: Arc::new(Mutex::new(hermitix_core::PinGuardRegistry::<
                std::net::IpAddr,
            >::new())),
        }
    }

    #[cfg(test)]
    pub(crate) fn producer_pool(&self) -> Arc<crate::runtime::producer_pool::ProducerPool> {
        self.producer_pool.clone()
    }

    /// 供 UI 获取输入发送句柄。
    pub fn input_handle(&self) -> InputHandle {
        self.input_handle.clone()
    }

    // 主机 accept 线程与 UI 都只拿得到句柄副本，不持有 &Runtime。

    /// 主机实际监听端口（0 = 未绑定）。UI 据此重新广播 mDNS。
    pub fn host_actual_port(&self) -> u16 {
        let raw = self.host_listen_actual.load(Ordering::Relaxed);
        if raw == 0 {
            0
        } else {
            (raw & 0xFFFF) as u16
        }
    }

    /// UI 调用：设置端口策略（设置页「端口模式」下拉）。
    /// 只影响**下次** `start_host`，不打断已在跑的会话。
    pub fn set_port_mode(&mut self, mode: hermitix_core::PortMode) {
        self.host_port_mode = mode;
    }

    /// 当前端口策略。
    pub fn port_mode(&self) -> hermitix_core::PortMode {
        self.host_port_mode
    }

    /// UI 调用：实时设置播放音量（线性 0.0–1.0，钳位）。
    pub fn set_volume(&self, volume: f32) {
        self.audio_volume
            .store(volume.clamp(0.0, 4.0).to_bits(), Ordering::Relaxed);
    }

    /// UI 调用：会话中热切换音频（采集/播放线程按需出声，无需重连）。
    pub fn set_audio_enabled(&self, on: bool) {
        self.audio_on.store(on, Ordering::Relaxed);
    }

    /// UI 调用：活动客户端在下一个 10ms 音频节拍应用新缓冲，无需重连。
    pub fn set_audio_jitter_ms(&self, jitter_ms: u32) {
        let frames = (jitter_ms / 10).clamp(1, 10);
        self.audio_jitter_frames.store(frames, Ordering::Relaxed);
    }

    /// 当前播放音量（诊断/UI 查询用）。
    #[allow(dead_code)]
    pub fn volume(&self) -> f32 {
        f32::from_bits(self.audio_volume.load(Ordering::Relaxed))
    }

    /// 设置页保存后调用：主机在下一帧边界重建采集/编码管线，客户端无需重连。
    pub fn set_video_settings(&self, settings: VideoSettings) {
        *self
            .video_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = settings;
    }

    /// 写入后由 accept 循环在下一次握手前读取——**在途会话不受影响**
    /// （正在推流的客户端继续用旧码直到断开；下一个客户端必须用新码）。
    /// 非法值（非 6 位数字）拒绝写入，UI 按钮入口已由 random_pin6 保证合法。
    /// B1 阶段2b PIN 可选化：空串 = 清空配对码 = 审批列表模式（approval_mode 开时
    /// 下一个陌生设备走挂起协议进待批准清单，而非 PIN 流程）；非空仍强制 6 位。
    pub fn set_host_pin(&self, pin: &str) -> Result<()> {
        let pin = pin.trim();
        let normalized = if pin.is_empty() {
            String::new()
        } else {
            normalize_pin6(pin).ok_or_else(|| HermitixError::Protocol(tr!("rt.pin_invalid")))?
        };
        *self.host_pin.lock().unwrap_or_else(|e| e.into_inner()) = normalized;
        Ok(())
    }

    /// 当前生效的主机配对码（诊断/测试查询用；客户端侧为空串）。
    // B1 阶段2b：配对码卡两态展示（sync_pin_card_mode）与 e2e 均消费。
    pub fn host_pin(&self) -> String {
        self.host_pin
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// B1 阶段2b：UI 读待批准清单（最旧在前）——审批卡片数据源。
    pub fn approval_pending(&self) -> Vec<hermitix_session::PendingApproval> {
        self.approval_mgr.list_pending()
    }

    /// B1 阶段2b：UI 批准按钮——先互信落账再唤醒挂起握手；Err = 无记录（已超时
    /// 移除等），条目保留可重试，UI 落错误反馈行。
    pub fn approval_approve(&self, fingerprint: &str) -> Result<hermitix_session::PendingApproval> {
        self.approval_mgr.approve(fingerprint)
    }

    /// B1 阶段2b：UI 拒绝按钮——拒绝记忆恒写（该指纹不再弹）；返回被摘除条目
    /// （None = 本就不在清单，预拒同样生效）。
    pub fn approval_reject(&self, fingerprint: &str) -> Option<hermitix_session::PendingApproval> {
        self.approval_mgr.reject(fingerprint)
    }

    /// P10：当前被 PIN 限速锁定的对端数量（0 = 无锁定）。分享本机页警示行的
    /// 数据源：UI 每秒 tick 进程内直查（不新造定时器）。
    pub fn pin_lock_status(&self) -> usize {
        self.host_pin_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .locked_peer_count(std::time::Instant::now())
    }

    /// P10：一键解锁（本地操作者显式动作）——清空全部锁定时长与失败计数，
    /// 对端立即可再试。仅 in-process UI 直调可达；远程对端无路径触发。
    pub fn unlock_pin_locks(&self) {
        self.host_pin_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .unlock_all();
    }

    /// UI 调用：发送一个输入事件（加密回传）。
    pub fn send_input(&self, event: InputEvent, target: &str) -> Result<()> {
        let mut guard = self
            .input_handle
            .lock()
            .map_err(|_| HermitixError::Protocol(tr!("rt.input_lock_poisoned")))?;
        match guard.as_mut() {
            Some(sender) => sender.send(&event, target),
            None => Err(HermitixError::Protocol(tr!("rt.no_handshake"))),
        }
    }

    /// v0.6 按键映射自检 ping：发送输入事件并回传其线序号（seq）。
    /// 主机注入失败以同一 seq 回 Nack，调用方据此把「哪条映射未生效」对上号。
    pub fn send_input_tracked(&self, event: InputEvent, target: &str) -> Result<u64> {
        let mut guard = self
            .input_handle
            .lock()
            .map_err(|_| HermitixError::Protocol(tr!("rt.input_lock_poisoned")))?;
        match guard.as_mut() {
            Some(sender) => sender.send_tracked(&event, target),
            None => Err(HermitixError::Protocol(tr!("rt.no_handshake"))),
        }
    }

    /// M4-E：发送显示模式切换请求（Client → Host，AEAD 加密通道）。
    /// UI 在观看页选择「复制/仅第二屏幕/扩展/仅电脑屏幕」时调用；
    /// 主机执行后经 av_key 域回传 `DisplayReport`（含拒绝/回退原因）。
    pub fn send_display_mode(&self, mode: DisplayMode, target: &str) -> Result<()> {
        let mut guard = self
            .display_handle
            .lock()
            .map_err(|_| HermitixError::Protocol(tr!("rt.display_lock_poisoned")))?;
        match guard.as_mut() {
            Some(sender) => sender.send_mode(mode, target),
            None => Err(HermitixError::Protocol(tr!("rt.display_no_session"))),
        }
    }

    /// R3：发送主机指令（Client → Host，AEAD 加密通道）。
    /// UI 在观看页「重启主机」确认后调用；主机先回执后执行。
    pub fn current_input_target(&self) -> String {
        self.input_target
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn request_key_rotation(&self, target: &str) -> Result<()> {
        crate::runtime::request_rotation(&self.command_handle, target)
    }
    pub fn send_host_command(&self, cmd: HostCommand, target: &str) -> Result<()> {
        let mut guard = self
            .command_handle
            .lock()
            .map_err(|_| HermitixError::Protocol(tr!("hostcmd.lock_poisoned")))?;
        match guard.as_mut() {
            Some(sender) => sender.send_command(&cmd, target),
            None => Err(HermitixError::Protocol(tr!("hostcmd.no_session"))),
        }
    }

    /// 启动真实 Host：绑定设备宣告端口（host_listen_port）→ 等待握手 →
    /// 加密捕获 + 输入注入（复用同一 socket）。
    /// `audio_enabled` 控制握手成功后是否派生音频采集线程（loopback 系统混音）。
    pub fn start_host(
        &mut self,
        tx: async_channel::Sender<UiMessage>,
        device: DeviceInfo,
        settings: VideoSettings,
        pin: &str,
        audio_enabled: bool,
    ) -> Result<()> {
        *self
            .video_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = settings;
        let video_settings = self.video_settings.clone();
        let stop = self.stop.clone();
        let audio_on = self.audio_on.clone();
        audio_on.store(audio_enabled, Ordering::Relaxed);
        let pin = pin.to_string();
        // 保证线程内读到的永远是当前生效码（而非启动时快照）。
        *self.host_pin.lock().unwrap_or_else(|e| e.into_inner()) = pin.clone();
        let host_pin = self.host_pin.clone();
        let host_actual = self.host_listen_actual.clone();
        let port_mode = self.host_port_mode;
        let tx_cap = tx.clone();
        let stop_cap = stop.clone();
        let revoked_peers = self.revoked_peers.clone();
        let session_handles = self.session_handles.clone();
        let host_clients = self.host_clients.clone();
        let producer_pool = self.producer_pool.clone();
        let approval_mgr = self.approval_mgr.clone();
        let host_pin_guard = self.host_pin_guard.clone();
        // 监听端口 = 设备宣告端口（config.port；对端——发现主机或
        // 静态主机/NAT 转发——按此端口连接）。恒绑默认端口是老缺陷：
        // 自定义端口下「宣告 X 却听 48010」，对端全部连不上。
        // 默认端口（48010）时保留测试钩子（HT_TEST_PORT：本机 48010
        // 被 Sunshine 等占用时 e2e/集成测试仍可跑空闲端口）。
        //
        // 探测与使用之间**不释放 socket**，消除生产环境同源的 TOCTOU
        // （全量回归曾因该竞态间歇失败，见 docs/需求细化/需求文档-
        // 端口策略按既有语义推导：宣告为默认端口/0 → Auto（自动退避）；
        // 自定义端口 → Fixed（被占用则明确报错，绝不静默换端口）。
        //
        // R6 缺陷修复（2026-12-16 缺陷轮）：绑定必须在 start_host 返回前同步完成。
        // 原先绑定在线程内做、UI 在 spawn 后立即读 host_actual_port() 几乎必然得 0，
        // 「重新广播实际端口」从不触发：首选端口被占（如 Sunshine）时 mDNS 仍宣告
        // 旧端口，发现到的客户端全部连不上（双实例测试实证：client 的 host 角色
        // 退避到 48011 而广播仍是 48010，端口更新日志从未出现）。同步绑定后
        // host_actual_port() 在返回时即有效，app_session 的重广播分支按设计工作。
        let preferred = host_listen_port(device.port);
        let port_mode = effective_port_mode(port_mode, device.port);
        let bound = hermitix_transport::portpick::bind_udp_port(
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            preferred,
            port_mode,
        )?;
        let listen_port = bound.actual_port;
        if bound.fell_back {
            tracing::warn!(
                "首选端口 {preferred} 不可用，已退避到 {listen_port}；已互信客户端需通过发现广播获取新端口"
            );
        }
        // 落实际端口供 UI 重新广播（R6：互信设备免重配对）。
        host_actual.store(listen_port as u32, Ordering::Relaxed);
        let socket = Arc::new(bound.socket);
        tune_udp_buffers(socket.as_ref());
        let h = std::thread::Builder::new()
            .name("host-capture".into())
            .spawn(move || {
                // 会话循环：一个主机进程服务先后多个客户端——客户端断开/超时后
                let result = (|| -> Result<()> {
                    let router = Arc::new(SessionRouter::new());

                    let _pump = HostPacketPump::start(socket.clone(), router.clone());
                    // 会话环境自检（本地控制台 / RDP / 锁屏/安全桌面）：桌面复制与
                    // 输入注入的可用性完全取决于此，先落一句人话，失败时不必猜。
                    tracing::info!("运行环境：{}", crate::winsession::session_kind());
                    let _ = tx_cap.send_blocking(UiMessage::Status(trf!(
                        "rt.session_env",
                        &[("k", &crate::winsession::session_kind())]
                    )));
                    // 把本机 PIN 交给 UI 展示。
                    let _ = tx_cap.send_blocking(UiMessage::Pin(pin.clone()));

                    // 一次加载（identity.key 落盘，重启不换密钥）——对端客户端
                    // 的互信记录才能跨重启命中。每次 accept 克隆复用，不再
                    // 重读磁盘。
                    let identity = DeviceIdentity::load_or_create()?;

                    // F-LOGIN-UNLOCK R1 保持登录状态（v0.8 后追加）：
                    // 被控端开启主机模式 = 进入「无人值守待命」窗口，此窗口内
                    // 锁屏/熄屏 = 客户端断线后无法找回机器。守卫在此处（accept
                    // 循环外）持有，覆盖「等待连接」与「推流中」两段——此前
                    // 常亮只在握手成功后生效，等连接期间照样锁屏掉登录。
                    // 生命周期 = host 线程（start_host 起、stop 触发 return 后
                    // Drop 恢复原策略）；SPI/电源 API 失败仅记日志不阻断。
                    // ES_DISPLAY_REQUIRED 是直接冲突的两个意图，同时启用会持续
                    // 打架（详见 hermitix_capture::power::blank_screen_allowed）。
                    let keep_awake = Config::load().keep_display_awake;
                    // 采集源是否虚拟显示器：VDD 帧通道存在即视为在推虚拟屏。
                    // 这是关屏的硬前提——若推的是物理屏，关掉它连画面都没了。
                    let vdd_active = crate::vdd_channel::VddChannel::probe().is_some();
                    let blank_ok = if Config::load().host_display.blank_screen {
                        match hermitix_capture::power::blank_screen_allowed(vdd_active, keep_awake)
                        {
                            hermitix_capture::power::BlankScreenVerdict::Allowed => true,
                            hermitix_capture::power::BlankScreenVerdict::Rejected(reason) => {
                                tracing::warn!("已请求关屏但未生效：{reason}");
                                let _ = tx_cap.send_blocking(UiMessage::Status(trf!(
                                    "rt.screen_off_fail",
                                    &[("r", &reason.to_string())]
                                )));
                                false
                            }
                        }
                    } else {
                        false
                    };

                    // 关屏与常亮互斥：真的关屏时就不再申请 ES_DISPLAY_REQUIRED，
                    // 但系统仍要保持清醒（否则机器休眠，串流直接断）。
                    let _keep_session_awake = if keep_awake && !blank_ok {
                        Some((
                            hermitix_capture::power::DisplayAwake::start(),
                            hermitix_capture::power::ScreenSaverOff::start(),
                        ))
                    } else {
                        None
                    };
                    // 熄屏守卫在 accept 循环外持有：覆盖「等连接」与「推流中」两段，
                    // stop 触发 return 后 Drop 恢复亮屏。
                    let _blank_monitor = if blank_ok {
                        Some(hermitix_capture::power::MonitorOff::start())
                    } else {
                        None
                    };

                    // F-DIS-004：PIN 尝试限速登记表（按对端 IP 计数）——Runtime 持有
                    // （host_pin_guard）、跨连接共享（每轮 clone 进 responder）；UI 经同一 Arc
                    // 查锁定数并一键解锁（P10）。必须活过循环：若随 responder 每轮重建而清零，
                    // 攻击者每次重连即重置计数、限速形同虚设（原代码误置于循环内，已修正）。
                    let pin_guard = host_pin_guard.clone();

                    loop {
                        if stop_cap.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        let _ = tx_cap.send_blocking(UiMessage::Status(trf!(
                            "rt.waiting_handshake",
                            &[("n", &device.name), ("p", &listen_port.to_string())]
                        )));

                        // 重建（M4-A 的会话状态探针一并重装）——UI 刷新/自动轮换后，
                        // 下一个客户端即时用上新码；在途会话用旧码直到断开，不受影响。
                        // 快速通道时，按长期公钥查信任库，确认互信才免 PIN。
                        let pin_now = host_pin.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        // 加密策略随配置读取（与 pin 同周期，用户改设置对下一个
                        // 客户端即时生效；在途会话不打断）。
                        let host_cfg = Config::load();
                        let responder =
                            HandshakeResponder::with_identity(identity.clone(), &pin_now)?
                                .with_state_probe(crate::winsession::host_session_state)
                                // 按键映射 P4 组合工具条预提示：ACK 尾字节回报主机输入
                                // 能力位，客户端据此在按钮发出前置灰不支持组合（Nack
                                // 保留为运行期兜底）。
                                .with_input_caps_probe(host_input_caps_bits)
                                // 与对端能力位协商；无交集则明确拒绝连接，绝不降级明文。
                                .with_cipher_choice(host_cfg.cipher_choice)
                                .with_trust_gate(host_peer_is_mutual)
                                .with_revocation_gate(host_peer_is_revoked)
                                .with_admission_gate(viewer_cap_gate(host_clients.clone()))
                                // F-DIS-004：注入 PIN 限速登记表（按对端 IP 计数）。
                                .with_pin_guard(pin_guard.clone());
                        // approval_mode 开 → 注入主机批准挂起注册表（阶段2a 挂起协议：陌生设备进
                        // 待批准清单、握手挂起等 UI 裁决；拒绝记忆/按 IP 限速由注册表内建）；
                        // 关 → 休眠（保持 PIN 路径，现有行为不变）。注册表在 accept 循环外建好、Arc 共享。
                        let responder = if host_cfg.approval_mode {
                            responder.with_approval_hold(approval_mgr.clone())
                        } else {
                            responder
                        };

                        // 容错 accept：上一会话残留包/配对码错误不计失败，继续等。
                        let (ctx, peer, client_name) = loop {
                            if stop_cap.load(Ordering::Relaxed) {
                                return Ok(());
                            }
                            let mut src = RouterSource::new(router.clone(), socket.clone());
                            match responder.accept_from(&mut src) {
                                Ok(v) => break v,

                                Err(HermitixError::Protocol(m)) if m.contains("非法 HELLO") => {
                                    continue; // 残留包（旧会话尾巴）
                                }
                                Err(HermitixError::PinMismatch) => {
                                    let secs =
                                        hermitix_core::config::PIN_REFRESH_DEFAULT_SECS.to_string();
                                    let _ = tx_cap.send_blocking(UiMessage::Status(trf!(
                                        "rt.pin_rejected",
                                        &[("s", &secs)]
                                    )));
                                    continue;
                                }
                                // F-DIS-004：来源已被限速锁定 → 如实告知剩余秒数。
                                Err(HermitixError::PinLocked { retry_after_secs }) => {
                                    let _ = tx_cap.send_blocking(UiMessage::Status(trf!(
                                        "rt.pin_rate_limited",
                                        &[("s", &retry_after_secs.to_string())]
                                    )));
                                    continue;
                                }
                                Err(HermitixError::Protocol(m))
                                    if m.contains("主机拒绝连接")
                                        || m.contains("加密算法协商失败") =>
                                {
                                    let _ = tx_cap.send_blocking(UiMessage::Status(trf!(
                                        "rt.client_rejected",
                                        &[("m", &m)]
                                    )));
                                    continue;
                                }
                                // （撤销/伪造）——非协议损坏，继续等待而非结束 accept。
                                Err(HermitixError::Protocol(m))
                                    if m.contains("信任模式校验失败") =>
                                {
                                    let _ = tx_cap.send_blocking(UiMessage::Status(tr!(
                                        "rt.trust_token_rejected"
                                    )));
                                    continue;
                                }
                                Err(HermitixError::Network(m)) if is_timeout_message(&m) => {
                                    continue; // 轮询停止标志；不完整握手的超时也由下一客户端重试
                                }
                                // 暂态连接重置（对端异常断线后内核排入的 ICMP
                                // 回执）：与主机服务能力无关，记录后继续 accept——
                                // 旧行为误判致命，一次 ICMP 回执即令主机停止服务。
                                Err(HermitixError::Network(m)) if is_conn_reset_message(&m) => {
                                    tracing::debug!(
                                        "accept 收到暂态连接重置（ICMP 回执），继续等待客户端: {m}"
                                    );
                                    continue;
                                }
                                // 陌生设备：进待批准清单（Pending）或被拒（Rejected）——不计失败，继续 accept。
                                // 批准状态机在 ApprovalManager；主机批准后该设备下次连接走互信快速通道。
                                Err(HermitixError::Protocol(m))
                                    if m.contains("待主机批准") || m.contains("主机拒绝该设备") =>
                                {
                                    continue;
                                }
                                Err(e) => return Err(e),
                            }
                        };

                        let _ = tx_cap.send_blocking(UiMessage::Secured(trf!(
                            "rt.handshake_done",
                            &[("p", &peer), ("s", &hex4(ctx.session_id))]
                        )));
                        // 覆盖 PIN 首配与快速通道 refresh 两条路径）——主机侧从此记住
                        // 该客户端公钥，下次其 HELLO 声明快速通道即可放行。
                        if let Err(e) = host_mark_peer_mutual(&ctx.peer_pubkey, &client_name) {
                            let _ = tx_cap.send_blocking(UiMessage::Status(trf!(
                                "rt.mutual_write_failed",
                                &[("e", &e.to_string())]
                            )));
                        }
                        let client_fp = hermitix_session::TrustStore::fingerprint(&ctx.peer_pubkey);
                        host_clients_register(
                            &host_clients,
                            HostClientInfo {
                                fingerprint: client_fp.clone(),
                                name: client_name.clone(),
                                addr: peer.clone(),
                            },
                        );
                        let _ = tx_cap.send_blocking(UiMessage::HostClients(
                            host_clients_snapshot(&host_clients),
                        ));
                        let _ = tx_cap.send_blocking(UiMessage::Phase(Phase::StreamingHost {
                            client: client_name.clone(),
                        }));

                        // F-LOGIN-UNLOCK R1 保持登录状态：常亮/屏保守卫已在
                        // host 线程启动处按 keep_display_awake 持有（覆盖等连接
                        // 与推流两段），此处不再重复申请——同一线程重复申请
                        // SetThreadExecutionState 只会刷新执行态标志，但屏保
                        // 原值会被第二次读到的「已禁用」态覆盖，退出恢复失效。

                        let peer_addr: std::net::SocketAddr =
                            peer.parse::<std::net::SocketAddr>().map_err(|e| {
                                HermitixError::Protocol(trf!(
                                    "rt.bad_peer",
                                    &[("p", &peer.to_string()), ("e", &e.to_string())]
                                ))
                            })?;
                        let (session_tx, session_rx) =
                            std::sync::mpsc::sync_channel(SESSION_QUEUE_LIMIT);
                        router.register(peer_addr, session_tx.clone());
                        for payload in router.drain_pending_for(peer_addr) {
                            let _ = session_tx.try_send(payload);
                        }
                        drop(session_tx);
                        tracing::info!(
                            sessions = router.session_count(),
                            pending = router.pending_len(),
                            "已登记会话路由（D-01 多客户端调度 ✓）"
                        );
                        let session_params = HostSessionParams {
                            stop_cap: stop_cap.clone(),
                            socket: socket.clone(),
                            router: router.clone(),
                            producer_pool: producer_pool.clone(),

                            host_clients: host_clients.clone(),
                            revoked_peers: revoked_peers.clone(),
                            tx_cap: tx_cap.clone(),
                            video_settings: video_settings.clone(),
                            audio_on: audio_on.clone(),
                            ctx,
                            peer: peer.clone(),
                            peer_addr,
                            client_fp: client_fp.clone(),
                            session_rx,
                        };
                        let tx_session_err = tx_cap.clone();
                        let session_handles = session_handles.clone();
                        let session_thread = std::thread::Builder::new()
                            .name("host-session".into())
                            .spawn(move || {
                                if let Err(e) = run_host_session(session_params) {
                                    let _ = tx_session_err.send_blocking(UiMessage::Error(trf!(
                                        "rt.session_thread_exit",
                                        &[("e", &e.to_string())]
                                    )));
                                }
                            })
                            .map_err(|e| HermitixError::Network(e.to_string()))?;
                        session_handles
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(session_thread);
                    }
                })();
                if let Err(e) = result {
                    let _ = tx_cap.send_blocking(UiMessage::Error(trf!(
                        "rt.host_thread_exit",
                        &[("e", &e.to_string())]
                    )));
                }
            })
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        self.handles.push(h);
        Ok(())
    }
    /// 停止所有线程。
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        #[cfg(windows)]
        crate::watch_wire::stop_vdd_watch();
        *self.input_handle.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .display_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        // R3：主机指令句柄同步释放。
        *self
            .command_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.host_pin
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
        for h in self
            .session_handles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            let _ = h.join();
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop();
    }
}

// ================= 按规则 22 拆出的子模块（公开路径经 re-export 不变） =================
mod stream;
mod types;

#[allow(unused_imports)] // 供 runtime/tests_* 经 crate::runtime::* 取用
pub(crate) use self::types::*;
mod pipe;
#[allow(unused_imports)] // 供 runtime/tests_* 经 crate::runtime::* 取用
pub(crate) use self::pipe::*;
mod host_cpu;
#[allow(unused_imports)] // 供 runtime/tests_* 经 crate::runtime::* 取用
pub(crate) use self::host_cpu::*;
mod host_gpu;
#[allow(unused_imports)] // 供 runtime/tests_* 经 crate::runtime::* 取用
pub(crate) use self::host_gpu::*;
mod frame;
#[allow(unused_imports)] // 供 runtime/tests_* 经 crate::runtime::* 取用
pub(crate) use self::frame::*;
mod client_frames;
#[allow(unused_imports)] // 供 runtime/tests_* 经 crate::runtime::* 取用
pub(crate) use self::client_frames::*;
mod client_start;
mod io;
#[allow(unused_imports)] // 供 runtime/tests_* 经 crate::runtime::* 取用
pub(crate) use self::io::*;
mod control_arbitration;
mod rotation;
pub(crate) use self::rotation::*;
mod permission_gate;
pub(crate) use self::control_arbitration::*;
#[allow(unused_imports)] // 供 runtime/tests_* 经 crate::runtime::* 取用
pub(crate) use self::permission_gate::*;
mod frame_bus;
mod host_session;
mod producer_pool;
mod router;
#[cfg(test)]
mod tests_a;
#[cfg(test)]
mod tests_admin_permission;
#[cfg(test)]
mod tests_approval_e2e;
#[cfg(test)]
mod tests_audio_permission;
#[cfg(test)]
mod tests_auth_switch;
#[cfg(test)]
mod tests_b;
#[cfg(test)]
mod tests_c;
#[cfg(test)]
mod tests_capture_target;
#[cfg(test)]
mod tests_control;
#[cfg(test)]
mod tests_control_e2e;
#[cfg(test)]
mod tests_host_clients;
#[cfg(test)]
mod tests_host_rotation;
#[cfg(test)]
// pub(crate)：hostcmd 的②b 单测共用 TestHome 隔离夹具（同一把环境变量锁）。
pub(crate) mod tests_iso;
#[cfg(test)]
mod tests_list_apps;
#[cfg(test)]
mod tests_multi_client_e2e;
#[cfg(test)]
mod tests_permissions;
#[cfg(test)]
mod tests_pin_lock;
#[cfg(test)]
mod tests_reconnect_discovery;
#[cfg(test)]
mod tests_revoke;
#[cfg(test)]
mod tests_rotation;
#[cfg(test)]
mod tests_rotation_multi;
#[cfg(test)]
mod tests_two_viewers;
