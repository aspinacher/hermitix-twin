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
use crate::{tr, trf}; // R-200 ✓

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
            // R-11：撤销的对端指纹集合（设计 §9 撤销语义）。
            revoked_peers: Arc::new(Mutex::new(HashSet::new())),
            // S5.2b：主机级产帧池 ✓（按客户端能力分桶 ✓ → 同桶共享同一份编码 ✓）。
            producer_pool: Arc::new(crate::runtime::producer_pool::ProducerPool::new()),
            // 会话线程句柄表 ✓（主机线程内部派生 ✓ → 与 Runtime 共享 ✓）。
            session_handles: Arc::new(Mutex::new(Vec::new())),
            // R-14：主机侧已连接客户端（UI 设备页显示「谁正在看」+ 一键撤销）。
            host_clients: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    /// 主机级产帧池句柄 ✓（**测试**观测产帧次数与桶数 ✓）。
    ///
    /// 仅测试用 ✓：生产侧统计走帧总线自身的信息 ✓（FrameBus ✓）与产帧池的
    /// 累计计数 ✓（会话收尾日志 ✓）→ 无需从 Runtime 暴露 ✓。
    #[cfg(test)]
    pub(crate) fn producer_pool(&self) -> Arc<crate::runtime::producer_pool::ProducerPool> {
        self.producer_pool.clone()
    }

    /// 供 UI 获取输入发送句柄。
    pub fn input_handle(&self) -> InputHandle {
        self.input_handle.clone()
    }

    // R-14 的登记/注销/快照走 host_clients_* 自由函数（共享句柄）：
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

    /// v0.4.0「刷新配对码」：UI 的手动刷新按钮与 30s 自动轮换调用。
    /// 写入后由 accept 循环在下一次握手前读取——**在途会话不受影响**
    /// （正在推流的客户端继续用旧码直到断开；下一个客户端必须用新码）。
    /// 非法值（非 6 位数字）拒绝写入，UI 按钮入口已由 random_pin6 保证合法。
    pub fn set_host_pin(&self, pin: &str) -> Result<()> {
        let normalized = normalize_pin6(pin)
            .ok_or_else(|| HermitixError::Protocol("配对码必须是 6 位数字".into()))?;
        *self.host_pin.lock().unwrap_or_else(|e| e.into_inner()) = normalized;
        Ok(())
    }

    /// 当前生效的主机配对码（诊断/测试查询用；客户端侧为空串）。
    #[allow(dead_code)]
    pub fn host_pin(&self) -> String {
        self.host_pin
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// UI 调用：发送一个输入事件（加密回传）。
    pub fn send_input(&self, event: InputEvent, target: &str) -> Result<()> {
        let mut guard = self
            .input_handle
            .lock()
            .map_err(|_| HermitixError::Protocol("输入句柄锁被污染".into()))?;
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
            .map_err(|_| HermitixError::Protocol("输入句柄锁被污染".into()))?;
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
            .map_err(|_| HermitixError::Protocol("显示模式句柄锁被污染".into()))?;
        match guard.as_mut() {
            Some(sender) => sender.send_mode(mode, target),
            None => Err(HermitixError::Protocol(
                "会话未建立，显示模式通道不可用——请先连接主机".into(),
            )),
        }
    }

    /// R3：发送主机指令（Client → Host，AEAD 加密通道）。
    /// UI 在观看页「重启主机」确认后调用；主机先回执后执行。
    /// 当前客户端会话的目标地址（协议 §10 的手动轮换需要 ✓；无会话 → 空串 ✓）。
    pub fn current_input_target(&self) -> String {
        self.input_target
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 协议 §10：**发起会话密钥轮换**（客户端侧 ✓）。
    ///
    /// 流程：生成新 ephemeral ✓ → 组 REKEY 载荷（目标纪元 = 当前 + 1 ✓）→ 经控制通道
    /// 发出 ✓ → 等对端确认（`RekeyAck` ✓）→ 派生新密钥 ✓ → 各端切换 ✓。
    pub fn request_key_rotation(&self, target: &str) -> Result<()> {
        crate::runtime::request_rotation(&self.command_handle, target)
    }
    pub fn send_host_command(&self, cmd: HostCommand, target: &str) -> Result<()> {
        let mut guard = self
            .command_handle
            .lock()
            .map_err(|_| HermitixError::Protocol("主机指令句柄锁被污染".into()))?;
        match guard.as_mut() {
            Some(sender) => sender.send_command(&cmd, target),
            None => Err(HermitixError::Protocol(
                "会话未建立，主机指令通道不可用——请先连接主机".into(),
            )),
        }
    }

    /// 端口模式裁定（v0.14.0 R4）：配置档优先，但**自定义端口恒按 Fixed**。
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
        // v0.4.0：初始配对码入库——accept 循环与「刷新配对码」共用这把锁，
        // 保证线程内读到的永远是当前生效码（而非启动时快照）。
        *self.host_pin.lock().unwrap_or_else(|e| e.into_inner()) = pin.clone();
        let host_pin = self.host_pin.clone();
        let host_actual = self.host_listen_actual.clone();
        let port_mode = self.host_port_mode;
        let tx_cap = tx.clone();
        let stop_cap = stop.clone();
        // R-11：撤销集合句柄（主机会话期的撤销监视用；在线程外克隆）。
        let revoked_peers = self.revoked_peers.clone();
        // 会话线程句柄表 ✓（主机线程内部派生会话 ✓ → 需要与 Runtime 共享 ✓）。
        let session_handles = self.session_handles.clone();
        // R-14：主机侧已连接客户端登记表（UI 设备页显示 + 一键撤销）。
        let host_clients = self.host_clients.clone();
        // S5.2b：产帧池句柄在线程外克隆 ✓（闭包是 move 的 ✓ → 不能在闭包内取 self ✓）。
        let producer_pool = self.producer_pool.clone();
        let h = std::thread::Builder::new()
            .name("host-capture".into())
            .spawn(move || {
                // 会话循环：一个主机进程服务先后多个客户端——客户端断开/超时后
                // 回到 accept，后续客户端免重启直连（v0.2.4 修复第二客户端连不上）。
                let result = (|| -> Result<()> {
                    // 监听端口 = 设备宣告端口（config.port；对端——发现主机或
                    // 静态主机/NAT 转发——按此端口连接）。恒绑默认端口是老缺陷：
                    // 自定义端口下「宣告 X 却听 48010」，对端全部连不上。
                    // 默认端口（48010）时保留测试钩子（HT_TEST_PORT：本机 48010
                    // 被 Sunshine 等占用时 e2e/集成测试仍可跑空闲端口）。
                    // 监听端口 = 设备宣告端口（config.port；对端——发现主机或
                    // 静态主机/NAT 转发——按此端口连接）。恒绑默认端口是老缺陷：
                    // 自定义端口下「宣告 X 却听 48010」，对端全部连不上。
                    // 默认端口（48010）时保留测试钩子（HT_TEST_PORT：本机 48010
                    // 被 Sunshine 等占用时 e2e/集成测试仍可跑空闲端口）。
                    //
                    // v0.14.0（R4 端口自动选择）：改用 `portpick::bind_udp_port`——
                    // 探测与使用之间**不释放 socket**，消除生产环境同源的 TOCTOU
                    // （全量回归曾因该竞态间歇失败，见 docs/需求细化/需求文档-
                    // 双端显示与端口加密可配置-2026-12-06.md §四）。
                    // 端口策略按既有语义推导：宣告为默认端口/0 → Auto（自动退避）；
                    // 自定义端口 → Fixed（被占用则明确报错，绝不静默换端口）。
                    let preferred = host_listen_port(device.port);
                    // v0.14.0（R4）：端口模式取自配置；裁定规则见
                    // `effective_port_mode`（自定义端口恒按 Fixed，保 v0.9.7 修复）。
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
                    // D-01（S1.1/S1.2）：收包泵是主机 socket 的**唯一**读者 ✓。
                    // 握手与会话都从路由表取包 ✓ → 新客户端的 HELLO 不会被会话线程抢读 ✓。
                    let router = Arc::new(SessionRouter::new());
                    // S5.2b：主机级产帧池 ✓（按客户端能力分桶 ✓ → 同桶共享同一份编码 ✓）。


                    let _pump = HostPacketPump::start(socket.clone(), router.clone());
                    // 会话环境自检（本地控制台 / RDP / 锁屏/安全桌面）：桌面复制与
                    // 输入注入的可用性完全取决于此，先落一句人话，失败时不必猜。
                    tracing::info!("运行环境：{}", crate::winsession::session_kind());
                    let _ = tx_cap.send_blocking(UiMessage::Status(format!(
                        "运行环境：{}（桌面复制与键鼠注入可用性取决于此）",
                        crate::winsession::session_kind()
                    )));
                    // 把本机 PIN 交给 UI 展示。
                    let _ = tx_cap.send_blocking(UiMessage::Pin(pin.clone()));

                    // v0.4.3 互信机制·身份层：本机长期身份在 host 会话开始前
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
                    // v0.14.0（R1 关屏）：先把「保持屏幕常亮」读出来——熄屏与
                    // ES_DISPLAY_REQUIRED 是直接冲突的两个意图，同时启用会持续
                    // 打架（详见 hermitix_capture::power::blank_screen_allowed）。
                    let keep_awake = Config::load().keep_display_awake;
                    // 采集源是否虚拟显示器：VDD 帧通道存在即视为在推虚拟屏。
                    // 这是关屏的硬前提——若推的是物理屏，关掉它连画面都没了。
                    let vdd_active = crate::vdd_channel::VddChannel::probe().is_some();
                    let blank_ok = if Config::load().host_display.blank_screen {
                        match hermitix_capture::power::blank_screen_allowed(vdd_active, keep_awake) {
                            hermitix_capture::power::BlankScreenVerdict::Allowed => true,
                            hermitix_capture::power::BlankScreenVerdict::Rejected(reason) => {
                                tracing::warn!("已请求关屏但未生效：{reason}");
                                let _ = tx_cap.send_blocking(UiMessage::Status(
                                    trf!("rt.screen_off_fail", &[("r", &reason.to_string())]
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

                    loop {
                        if stop_cap.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        let _ = tx_cap.send_blocking(UiMessage::Status(format!(
                            "主机 {} 等待客户端握手（监听 {} 端口）…",
                            device.name, listen_port
                        )));

                        // v0.4.0「刷新配对码」：responder 每次 accept 前按当前生效码
                        // 重建（M4-A 的会话状态探针一并重装）——UI 刷新/自动轮换后，
                        // 下一个客户端即时用上新码；在途会话用旧码直到断开，不受影响。
                        // v0.4.3 互信机制：同时装长期身份与信任门——客户端 HELLO 声明
                        // 快速通道时，按长期公钥查信任库，确认互信才免 PIN。
                        let pin_now = host_pin
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        // 加密策略随配置读取（与 pin 同周期，用户改设置对下一个
                        // 客户端即时生效；在途会话不打断）。
                        let host_cfg = Config::load();
                        // F-DIS-004：PIN 尝试限速登记表（按对端 IP 计数）。
                        // **必须活过 accept 循环**——若随 responder 重建而清零，
                        // 攻击者每次重连即可重置计数，限速形同虚设。
                        let pin_guard = std::sync::Arc::new(std::sync::Mutex::new(
                            hermitix_core::PinGuardRegistry::<std::net::IpAddr>::new(),
                        ));
                        let responder = HandshakeResponder::with_identity(
                            identity.clone(),
                            &pin_now,
                        )?
                        .with_state_probe(crate::winsession::host_session_state)
                        // 按键映射 P4 组合工具条预提示：ACK 尾字节回报主机输入
                        // 能力位，客户端据此在按钮发出前置灰不支持组合（Nack
                        // 保留为运行期兜底）。
                        .with_input_caps_probe(host_input_caps_bits)
                        // v0.14.0（R5 加密可切换）：把配置的算法策略带进握手。
                        // 与对端能力位协商；无交集则明确拒绝连接，绝不降级明文。
                        .with_cipher_choice(host_cfg.cipher_choice)
                        .with_trust_gate(host_peer_is_mutual)
                        // R-26 / 协议 §9：撤销墓碑 = 黏性前置拒绝（回 REJECT + 0x9002）。
                        .with_revocation_gate(host_peer_is_revoked)
                        // R-27 / 协议 §12：只读观看者最多 4 路——超限在握手阶段拒。
                        .with_admission_gate(viewer_cap_gate(host_clients.clone()))
                        // F-DIS-004：注入 PIN 限速登记表（按对端 IP 计数）。
                        .with_pin_guard(pin_guard.clone());

                        // 容错 accept：上一会话残留包/配对码错误不计失败，继续等。
                        let (ctx, peer, client_name) = loop {
                            if stop_cap.load(Ordering::Relaxed) {
                                return Ok(());
                            }
                            // S1.2：握手从**路由表**取包 ✓（不再自己读 socket ✓）。
                            let mut src = RouterSource::new(router.clone(), socket.clone());
                            match responder.accept_from(&mut src) {
                                Ok(v) => break v,

                                Err(HermitixError::Protocol(m)) if m.contains("非法 HELLO") => {
                                    continue; // 残留包（旧会话尾巴）
                                }
                                Err(HermitixError::PinMismatch) => {
                                    // 主机码每 N 秒轮换（默认 60 ✓）→ 对方可能用了过期码 ✓；
                                    // 不说「客户端输错了」——主机用户会误怪对方 ✓。
                                    let _ = tx_cap.send_blocking(UiMessage::Status(format!(
                                        "有客户端提交的配对码未被接受，已拒绝（继续等待）——注意本机配对码每 {} 秒轮换一次，对方可能用了过期码",
                                        hermitix_core::config::PIN_REFRESH_DEFAULT_SECS
                                    )));
                                    continue;
                                }
                                // F-DIS-004：来源已被限速锁定 → 如实告知剩余秒数。
                                Err(HermitixError::PinLocked { retry_after_secs }) => {
                                    let _ = tx_cap.send_blocking(UiMessage::Status(format!(
                                        "客户端配对码错误次数过多，已限速锁定（{retry_after_secs} 秒后可再试）"
                                    )));
                                    continue;
                                }
                                // **针对单个客户端**的拒绝 ✓ → 只拒这一位 ✓，主机**继续服务** ✓。
                                // 旧实现把它们当致命错误 ✓ → 主机线程直接退出 ✓（外部可触发 DoS ✓：
                                // 任意客户端发一个不兼容的加密套件 ✓ 或撞上只读路数上限 ✓，
                                // 就能把整台主机的共享服务打死 ✓）。2026-12-10 端到端用例实测 ✓。
                                Err(HermitixError::Protocol(m))
                                    if m.contains("主机拒绝连接") || m.contains("加密算法协商失败") =>
                                {
                                    let _ = tx_cap.send_blocking(UiMessage::Status(format!(
                                        "{m}（该客户端已被拒绝，主机继续服务 ✓）"
                                    )));
                                    continue;
                                }
                                // v0.4.3：客户端声明互信但信任门未放行/令牌校验失败
                                // （撤销/伪造）——非协议损坏，继续等待而非结束 accept。
                                Err(HermitixError::Protocol(m))
                                    if m.contains("信任模式校验失败") =>
                                {
                                    let _ = tx_cap.send_blocking(UiMessage::Status(
                                        "有客户端互信令牌校验失败，已拒绝（继续等待）".into(),
                                    ));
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
                                Err(e) => return Err(e),
                            }
                        };

                        let _ = tx_cap.send_blocking(UiMessage::Secured(format!(
                            "与 {} 握手完成，会话 {}",
                            peer,
                            hex4(ctx.session_id)
                        )));
                        // v0.4.3 互信账本：accept 成功后无条件落一笔 Mutual（幂等，
                        // 覆盖 PIN 首配与快速通道 refresh 两条路径）——主机侧从此记住
                        // 该客户端公钥，下次其 HELLO 声明快速通道即可放行。
                        if let Err(e) = host_mark_peer_mutual(&ctx.peer_pubkey, &client_name) {
                            let _ = tx_cap.send_blocking(UiMessage::Status(format!(
                                "互信记录写入失败（{e}），本会话仍可用，重启后需重新配对"
                            )));
                        }
                        // R-14：登记「谁正在看本机画面」——UI 设备页据此标注，
                        // 并把该行的删除按钮升级为「撤销并断开」（R-11 机制）。
                        let client_fp =
                            hermitix_session::TrustStore::fingerprint(&ctx.peer_pubkey);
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

                        // S2：为该会话建独立收包队列并登记到路由表 ✓
                        // （之后该客户端的包只进这个队列 ✓ → 两个会话互不串台 ✓）。
                        let peer_addr: std::net::SocketAddr = peer.parse::<std::net::SocketAddr>().map_err(|e| {
                            HermitixError::Protocol(trf!("rt.bad_peer", &[("p", &peer.to_string()), ("e", &e.to_string())]))
                        })?;
                        let (session_tx, session_rx) =
                            std::sync::mpsc::sync_channel(SESSION_QUEUE_LIMIT);
                        router.register(peer_addr, session_tx.clone());
                        // 登记前到达的包（客户端握手完就发首个包 ✓）→ 排空进本会话队列 ✓，
                        // 否则这些包会留在待握手队列里**丢失** ✓（表现为指令无回执 ✓）。
                        for payload in router.drain_pending_for(peer_addr) {
                            let _ = session_tx.try_send(payload);
                        }
                        drop(session_tx);
                        tracing::info!(
                            sessions = router.session_count(),
                            pending = router.pending_len(),
                            "已登记会话路由（D-01 多客户端调度 ✓）"
                        );
                        // S3：会话整体挪进独立线程 ✓ → accept 循环立即继续 ✓
                        // （第二个客户端可在第一个会话存活期间接入 ✓ → D-01 核心症状消除 ✓）。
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
                        // 报错通道单独克隆 ✓：会话线程的 move 闭包不得夺走外层的 tx_cap ✓。
                        let tx_session_err = tx_cap.clone();
                        let session_handles = session_handles.clone();
                        let session_thread = std::thread::Builder::new()
                            .name("host-session".into())
                            .spawn(move || {
                                if let Err(e) = run_host_session(session_params) {
                                    let _ = tx_session_err.send_blocking(UiMessage::Error(format!(
                                        "会话线程退出: {e}"
                                    )));
                                }
                            })
                            .map_err(|e| HermitixError::Network(e.to_string()))?;
                        // 会话线程句柄入共享表 ✓ → Runtime::stop() 统一 join ✓
                        // （此前就地丢弃 ✓ → 线程游离 ✓ → stop() 等不到它退出 ✓）。
                        session_handles
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(session_thread);
                    }
                })();
                if let Err(e) = result {
                    let _ = tx_cap.send_blocking(UiMessage::Error(trf!("rt.host_thread_exit", &[("e", &e.to_string())])));
                }
            })
            .map_err(|e| HermitixError::Network(e.to_string()))?;
        self.handles.push(h);
        Ok(())
    }
    /// 停止所有线程。
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // R-176 ✓：VDD 拓扑监听线程随会话停止 ✓（停止位 ✓ 单例防叠加 ✓）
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
        // v0.4.0：配对码随会话清空（下次启动必是新码，绝不复用旧码）。
        self.host_pin
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
        // 会话线程一并回收 ✓（句柄在共享表 ✓ → 主机线程退出后仍能 join ✓）。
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
mod tests_audio_permission;
#[cfg(test)]
mod tests_auth_switch;
#[cfg(test)]
mod tests_b;
#[cfg(test)]
mod tests_c;
#[cfg(test)]
mod tests_control;
#[cfg(test)]
mod tests_control_e2e;
#[cfg(test)]
mod tests_host_clients;
#[cfg(test)]
mod tests_iso;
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
mod tests_two_viewers;
