//! # hermitix-client
//!
//! 平台无关的客户端串流管线（M3-T05 设计 P1a，从 hermitix-twin 抽取）：
//!
//! - **分发**（dispatch.rs）：单 socket 收包 → 按 stream 分流 → 视频分片重组
//!   解密 → unpack → 解码（BGRA8）→ 事件汇；音频分片 → 抖动缓冲；
//!   Nack/§10 轮换回执处理；看门狗（无首帧/播放中断 → 会话终断）。
//! - **音频**（audio.rs）：10ms 节拍 pop → 事件汇；欠载投递全零静音帧。
//! - **输入**（input.rs）：InputEvent → AEAD(stream=1) 发送，回线 seq。
//! - **keepalive**（keepalive.rs）：2s 心跳自送（主机 8s 判死）+ §10 轮换触发。
//! - **事件汇**（sink.rs）：MediaSink 推式回调 trait + 统计快照。
//!
//! 平台无关红线（设计 §3）：核心路径**禁止** cfg(windows)/egui/gdk/i18n/
//! async-channel/WASAPI——H.264/HEVC 解码差异由 hermitix-media 隐藏
//! （非 Windows 自动落 JPEG 软解/UnsupportedDecoder 显式报错），四 target
//! 交叉检查因此可过。twin 一期零改动：本 crate 与 twin 管线双份共存（R7），
//! 以回环测试镜像 twin 行为。
//!
//! 生命周期（设计 §2.3）：握手（hermitix-session，调用方完成）→
//! `MediaSession::new` → `start`（spawn 分发/音频/keepalive 三线程）→
//! 运行中（MediaSink 回调）→ `stop`（幂等 join）或 on_session_lost（终态）。
//! 重连 v1 归壳（O2 裁决）：on_session_lost 后壳决定重新握手再建会话。

pub mod sink;

mod audio;
mod dispatch;
mod input;
mod keepalive;
mod rotation;

pub use sink::{MediaSink, MediaStats};

use hermitix_audio::AudioJitterBuffer;
use hermitix_core::{
    AppEntry, HermitixError, HostCommand, HostCommandOutcome, HostCommandReport, InputEvent,
    Result, VideoDecoderChoice, PROTOCOL_VERSION,
};
use hermitix_session::SessionContext;
use hermitix_transport::secure::{CommandFlow, SecureCommandSender, SecureInputSender};
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 音频抖动缓冲预填充帧数（30ms 起播，twin client_start 同源默认值；
/// 容量 = 4× 预填充，jitter.rs set_prefill_frames 同口径）。
const AUDIO_PREFILL_FRAMES: usize = 3;

/// list_apps 回执等待上限（AppTile 数据链路②b）：主机限时未回应答
///（旧版本对端静默丢弃未知指令 / 丢包）按网络失败处理。
const LIST_APPS_TIMEOUT: Duration = Duration::from_secs(5);

/// start_app 回执等待上限（AppTile 数据链路②c + B 启动语义）：B 后主机侧
/// 附加或启动 + 等窗可达 10s（hostcmd LAUNCH_WINDOW_TIMEOUT），15s = 主机最坏
/// 情况 + 5s 余量；超时仍归网络域。（②c 纯附加口径原为 5s。）
const START_APP_TIMEOUT: Duration = Duration::from_secs(15);

/// 媒体会话门面：一条已握手会话的完整客户端管线。
///
/// 线程模型（twin client_start.rs:374-481 抽取版，线程名 client-* → media-*）：
/// start 后三个线程——media-dispatch（收包/解码）、media-audio（10ms 节拍）、
/// media-keepalive（2s 心跳）；stop 置停 → 各线程按自身节拍退出 → 全部 join。
/// 分发线程异常终断（看门狗/网络错误）→ session_done 置位（另两线程随退）→
/// on_session_lost 上报（经 start 时持有的事件汇）。
pub struct MediaSession {
    /// 握手产物（会话 ID/纪元/密钥/协议版本）。
    ctx: SessionContext,
    /// 主机地址 "ip:port"（输入/keepalive/§10 应答目标）。
    peer: String,
    /// 握手 socket：分发收包与输入/指令发送共用（单端口语义）。
    socket: Arc<UdpSocket>,
    stop: Arc<AtomicBool>,
    /// 分发线程终断即置位（音频/keepalive 随退，twin session_done 语义）。
    session_done: Arc<AtomicBool>,
    audio_on: Arc<AtomicBool>,
    rotation_packets: Arc<AtomicU64>,
    rotation_jumps: Arc<AtomicU64>,
    rotation: Arc<rotation::RotationState>,
    input_handle: input::InputSenderHandle,
    command_handle: Arc<Mutex<Option<SecureCommandSender>>>,
    /// ②b：list_apps 回接待取槽——分发线程收到带 payload 的指令回执时填入，
    /// [`MediaSession::list_apps`] 阻塞等待并取走（单槽，后到覆盖先到）。
    pending_app_list: Arc<Mutex<Option<HostCommandReport>>>,
    /// ②c：start_app 回接待取槽——分发线程按 payload 形状分流（对象 = 采集
    /// 目标 echo，数组 = ②b 目录）后填入，[`MediaSession::start_app`] 阻塞等待
    /// 并取走（单槽，后到覆盖先到——与 list_apps 同口径，v1 壳 UI 单线程）。
    pending_capture_target: Arc<Mutex<Option<HostCommandReport>>>,
    audio: audio::AudioChannel,
    /// 活纪元（R4：§10 轮换后由分发线程更新；epoch() 读此值）。
    epoch_live: Arc<AtomicU32>,
    stats: Arc<sink::StatsCell>,
    /// 在跑线程句柄（stop 时 take 走并 join；幂等）。
    handles: Mutex<Vec<std::thread::JoinHandle<()>>>,
    started: AtomicBool,
    /// 存活管线线程计数（spawn +1 / 线程退出 -1；stop 后归 0，测试/诊断用）。
    active_threads: Arc<AtomicUsize>,
    /// 首帧宽限（host_guidance 决定 120s/10s，twin client_start 语义）。
    first_frame_grace: Duration,
}

impl MediaSession {
    /// 构造媒体会话（不启动线程）。
    ///
    /// - `ctx`：握手产物（hermitix-session 的 HandshakeInitiator::handshake）；
    /// - `socket`：握手用同一 UDP socket（单端口分流语义，Arc 共享）；
    /// - `peer`：主机地址 "ip:port"——**必须是握手真实端口**（静态主机可自定义
    ///   端口，回退默认端口会让输入/keepalive 失效，twin F-DIS-003 教训）；
    /// - `host_guidance`：主机桌面不可见（登录引导）时首帧宽限 120s，否则 10s。
    pub fn new(
        ctx: SessionContext,
        socket: Arc<UdpSocket>,
        peer: String,
        host_guidance: bool,
    ) -> Self {
        let first_frame_grace = if host_guidance {
            dispatch::GUIDE_FIRST_FRAME_GRACE
        } else {
            dispatch::FIRST_FRAME_TIMEOUT
        };
        let input_handle: input::InputSenderHandle = Arc::new(Mutex::new(Some(
            SecureInputSender::shared(socket.clone(), ctx.clone()),
        )));
        let command_handle: Arc<Mutex<Option<SecureCommandSender>>> = Arc::new(Mutex::new(Some(
            SecureCommandSender::shared(socket.clone(), ctx.clone(), CommandFlow::Command),
        )));
        let pending_app_list: Arc<Mutex<Option<HostCommandReport>>> = Arc::new(Mutex::new(None));
        let pending_capture_target: Arc<Mutex<Option<HostCommandReport>>> =
            Arc::new(Mutex::new(None));
        let jitter = Arc::new(Mutex::new(AudioJitterBuffer::with_limits(
            AUDIO_PREFILL_FRAMES,
            AUDIO_PREFILL_FRAMES * 4,
        )));
        Self {
            peer,
            socket,
            stop: Arc::new(AtomicBool::new(false)),
            session_done: Arc::new(AtomicBool::new(false)),
            audio_on: Arc::new(AtomicBool::new(false)),
            rotation_packets: Arc::new(AtomicU64::new(0)),
            rotation_jumps: Arc::new(AtomicU64::new(0)),
            rotation: Arc::new(rotation::RotationState::new()),
            input_handle,
            command_handle,
            pending_app_list,
            pending_capture_target,
            audio: audio::AudioChannel::new(jitter),
            epoch_live: Arc::new(AtomicU32::new(ctx.epoch)),
            ctx,
            stats: Arc::new(sink::StatsCell::default()),
            handles: Mutex::new(Vec::new()),
            started: AtomicBool::new(false),
            active_threads: Arc::new(AtomicUsize::new(0)),
            first_frame_grace,
        }
    }

    /// 启动媒体管线：spawn 分发/音频/keepalive 三线程。
    ///
    /// 幂等口径（设计 §2.2 UDL 契约）：运行期重复 start = InvalidArgument；
    /// stop 之后允许再次 start（新管线生命周期，停止标志复位）。
    /// `audio` = 音频门控初值（等价 twin audio_on，可 set_audio_enabled 热切；
    /// 音频线程常驻不随此撤——热切要求线程在场）。
    pub fn start(&self, sink: Arc<dyn MediaSink>, audio: bool) -> Result<()> {
        if self.started.swap(true, Ordering::AcqRel) {
            return Err(HermitixError::InvalidArgument(
                "媒体管线已启动（重复 start；先 stop 再 start）".into(),
            ));
        }
        // 新一轮生命周期：停止标志复位（stop→start 复用同一会话对象）。
        self.stop.store(false, Ordering::Relaxed);
        self.session_done.store(false, Ordering::Relaxed);
        self.audio_on.store(audio, Ordering::Relaxed);
        let mut handles = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        let outcome = self.spawn_all(sink, &mut handles);
        if outcome.is_err() {
            // 半启动清理：置停让已 spawn 的线程退出，started 复位允许重试。
            self.stop.store(true, Ordering::Relaxed);
            self.session_done.store(true, Ordering::Relaxed);
            self.started.store(false, Ordering::Relaxed);
        }
        outcome
    }

    /// 三线程 spawn 编排（start 的实体；handles 由调用方持锁传入）。
    fn spawn_all(
        &self,
        sink: Arc<dyn MediaSink>,
        handles: &mut Vec<std::thread::JoinHandle<()>>,
    ) -> Result<()> {
        // 分发线程：Err → on_session_lost（会话终断唯一出口）。
        let dispatch_thread = self.spawn_thread("media-dispatch", {
            let stop = self.stop.clone();
            let socket = self.socket.clone();
            let ctx = self.ctx.clone();
            let sink = sink.clone();
            let audio = self.audio.clone();
            let audio_on = self.audio_on.clone();
            let decoder_choice = VideoDecoderChoice::default();
            let first_frame_grace = self.first_frame_grace;
            let rotation = self.rotation.clone();
            let rotation_packets = self.rotation_packets.clone();
            let rotation_jumps = self.rotation_jumps.clone();
            let command_handle = self.command_handle.clone();
            let pending_app_list = self.pending_app_list.clone();
            let pending_capture_target = self.pending_capture_target.clone();
            let rekey_target = self.peer.clone();
            let input_handle = self.input_handle.clone();
            let epoch_live = self.epoch_live.clone();
            let stats = self.stats.clone();
            let session_done = self.session_done.clone();
            move || {
                let r = dispatch::run_dispatch(dispatch::DispatchParams {
                    stop,
                    socket,
                    ctx,
                    sink: sink.clone(),
                    audio,
                    audio_on,
                    decoder_choice,
                    first_frame_grace,
                    rotation,
                    rotation_packets,
                    rotation_jumps,
                    command_handle,
                    pending_app_list,
                    pending_capture_target,
                    rekey_target,
                    input_handle,
                    epoch_live,
                    stats,
                });
                // 分发退出（无论何种原因）→ 音频/keepalive 随退。
                session_done.store(true, Ordering::Relaxed);
                if let Err(e) = r {
                    tracing::warn!("媒体管线终断: {e}（码 0x{:04X}）", e.code());
                    sink.on_session_lost(e.code(), &e.to_string());
                }
            }
        })?;
        handles.push(dispatch_thread);
        // 音频线程：常驻热切（audio=false 只关门控不撤线程，set_audio_enabled 可开）。
        let audio_thread = self.spawn_thread("media-audio", {
            let stop = self.stop.clone();
            let session_done = self.session_done.clone();
            let audio = self.audio.clone();
            let audio_on = self.audio_on.clone();
            let sink = sink.clone();
            let stats = self.stats.clone();
            move || {
                if let Err(e) =
                    audio::run_audio_ticker(stop, session_done, audio, audio_on, sink, stats)
                {
                    tracing::warn!("音频节拍线程异常退出: {e}");
                }
            }
        })?;
        handles.push(audio_thread);
        // keepalive 线程：2s 心跳 + §10 轮换触发（核心自送，不暴露）。
        let keepalive_thread = self.spawn_thread("media-keepalive", {
            let stop = self.stop.clone();
            let session_done = self.session_done.clone();
            let input_handle = self.input_handle.clone();
            let target = self.peer.clone();
            let rotation = self.rotation.clone();
            let rotation_packets = self.rotation_packets.clone();
            let rotation_jumps = self.rotation_jumps.clone();
            let command_handle = self.command_handle.clone();
            let key_started_at = Instant::now();
            move || {
                keepalive::run_keepalive(
                    stop,
                    session_done,
                    input_handle,
                    target,
                    rotation,
                    rotation_packets,
                    rotation_jumps,
                    command_handle,
                    key_started_at,
                );
            }
        })?;
        handles.push(keepalive_thread);
        Ok(())
    }

    /// 音频热开关（Runtime::set_audio_enabled 语义，twin runtime.rs:83-85）。
    /// 关闭期间分发不填缓冲、音频线程不投递（水位停滞）；开启后从新帧继续。
    pub fn set_audio_enabled(&self, on: bool) {
        self.audio_on.store(on, Ordering::Relaxed);
    }

    /// 停止媒体（幂等）：置停 → 三线程按自身节拍退出（分发 ≤200ms/音频 ≤10ms/
    /// keepalive ≤100ms）→ 全部 join。重复调用无副作用；未 start 调用亦 Ok。
    /// join 完成后复位 started——stop→start 可开新管线生命周期。
    pub fn stop(&self) -> Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        self.session_done.store(true, Ordering::Relaxed);
        let handles = std::mem::take(&mut *self.handles.lock().unwrap_or_else(|e| e.into_inner()));
        for h in handles {
            let _ = h.join();
        }
        self.started.store(false, Ordering::Relaxed);
        Ok(())
    }

    /// 当前纪元（**活值**，R4）：§10 轮换后随接收器切换漂移，非握手快照。
    pub fn epoch(&self) -> u64 {
        self.epoch_live.load(Ordering::Acquire) as u64
    }

    /// 发送输入事件，回传线 seq（主机 Nack 以同一 seq 关联）。
    /// Keepalive 由核心层自动发送，不经此口（设计 §2.2）。
    pub fn send_input(&self, event: InputEvent) -> Result<u64> {
        input::send_input(&self.input_handle, &self.peer, &self.stats, &event)
    }

    /// 应用目录查询（AppTile 数据链路②b）：发 [`HostCommand::ListApps`] →
    /// 主机经既有指令回执通道（CommandFlow::Result）回 `HostCommandReport`，其
    /// `payload` 域 = `Vec<AppEntry>` 的 serde JSON → 本方法解析后返回（逐字段一致）。
    ///
    /// 错误口径：
    /// - 管线未启动（分发线程不在线，无人收回执）→ InvalidArgument；
    /// - 对端协议版本低于当前（旧版本不识别本指令，发了也只会被丢弃）→
    ///   Protocol（显式拒绝不空等，Chord/Touch v2 门同口径）；
    /// - 等待 [`LIST_APPS_TIMEOUT`] 无应答 → Network；
    /// - 回执照旧（outcome 非 Accepted）或 payload 解析失败 → Protocol；
    /// - 等待期间会话终断 → Network。
    ///
    /// 并发口径：单槽后到覆盖——两个并发 list_apps 可能串扰；v1 壳为 UI
    /// 单线程触发，不在本层做请求关联。
    pub fn list_apps(&self) -> Result<Vec<AppEntry>> {
        if !self.started.load(Ordering::Acquire) {
            return Err(HermitixError::InvalidArgument(
                "媒体管线未启动：list_apps 无回执接收方（先 start）".into(),
            ));
        }
        if self.ctx.protocol_version < PROTOCOL_VERSION {
            return Err(HermitixError::Protocol(format!(
                "对端协议版本 {} 不支持应用目录查询（需 v{PROTOCOL_VERSION}）",
                self.ctx.protocol_version,
            )));
        }
        // 清旧回执再发令（避免上一轮滞留回执被当成本轮应答）。
        {
            let mut slot = self
                .pending_app_list
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *slot = None;
        }
        {
            let mut guard = self
                .command_handle
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match guard.as_mut() {
                Some(sender) => sender.send_command(&HostCommand::ListApps, &self.peer)?,
                None => {
                    return Err(HermitixError::Protocol("命令通道不可用".into()));
                }
            }
        }
        let deadline = Instant::now() + LIST_APPS_TIMEOUT;
        let report = loop {
            if self.session_done.load(Ordering::Acquire) {
                return Err(HermitixError::Network(
                    "会话已终断，应用目录查询中止".into(),
                ));
            }
            {
                let mut slot = self
                    .pending_app_list
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(report) = slot.take() {
                    break report;
                }
            }
            if Instant::now() >= deadline {
                return Err(HermitixError::Network(format!(
                    "应用目录查询超时（{}s 无应答）",
                    LIST_APPS_TIMEOUT.as_secs()
                )));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if report.outcome != HostCommandOutcome::Accepted {
            return Err(HermitixError::Protocol(format!(
                "主机无法回传应用目录：{}",
                report.detail
            )));
        }
        let payload = report
            .payload
            .ok_or_else(|| HermitixError::Protocol("回执缺 payload".to_string()))?;
        serde_json::from_str(&payload)
            .map_err(|e| HermitixError::Protocol(format!("应用目录载荷解析失败: {e}")))
    }

    /// 应用窗口采集目标切换（AppTile 数据链路②c + B 启动语义）：发
    /// [`HostCommand::CaptureTarget`] → 主机**附加或启动**：条目已有可见窗口 →
    /// 切采集源到该窗口（PrintWindow 采集）；无窗口 → 主机按条目 command 启动
    /// 进程并等窗 ≤10s 后切换；`app_id = "desktop"`（
    /// [`hermitix_core::CAPTURE_TARGET_DESKTOP`]）= 回桌面采集（默认态）。
    /// 主机侧切换于下一帧边界生效（帧循环每帧读采集源原子，不拆管线）。
    ///
    /// 错误口径（与 [`MediaSession::list_apps`] 同族）：
    /// - 管线未启动（分发线程不在线，无人收回执）→ InvalidArgument；
    /// - 对端协议版本低于当前（旧版本不识别本指令，发了也只会被丢弃）→
    ///   Protocol（显式拒绝不空等）；
    /// - 等待 [`START_APP_TIMEOUT`] 无应答 → Network（15s 覆盖主机启动等窗 ≤10s）；
    /// - 回执照旧（outcome 非 Accepted：启动失败/进程即退/超窗不见/目录无此
    ///   条目等，主机文案直出）→ Protocol；
    /// - 等待期间会话终断 → Network。
    ///
    /// 并发口径：单槽后到覆盖（与 list_apps 同）——两个并发 start_app 可能串扰；
    /// v1 壳为 UI 单线程触发，不在本层做请求关联。
    pub fn start_app(&self, app_id: &str) -> Result<()> {
        if !self.started.load(Ordering::Acquire) {
            return Err(HermitixError::InvalidArgument(
                "媒体管线未启动：start_app 无回执接收方（先 start）".into(),
            ));
        }
        if self.ctx.protocol_version < PROTOCOL_VERSION {
            return Err(HermitixError::Protocol(format!(
                "对端协议版本 {} 不支持应用窗口采集（需 v{PROTOCOL_VERSION}）",
                self.ctx.protocol_version,
            )));
        }
        // 清旧回执再发令（避免上一轮滞留回执被当成本轮应答）。
        {
            let mut slot = self
                .pending_capture_target
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *slot = None;
        }
        {
            let mut guard = self
                .command_handle
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match guard.as_mut() {
                Some(sender) => sender.send_command(
                    &HostCommand::CaptureTarget {
                        app_id: app_id.to_string(),
                    },
                    &self.peer,
                )?,
                None => {
                    return Err(HermitixError::Protocol("命令通道不可用".into()));
                }
            }
        }
        let deadline = Instant::now() + START_APP_TIMEOUT;
        let report = loop {
            if self.session_done.load(Ordering::Acquire) {
                return Err(HermitixError::Network(
                    "会话已终断，应用窗口采集中止".into(),
                ));
            }
            {
                let mut slot = self
                    .pending_capture_target
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(report) = slot.take() {
                    break report;
                }
            }
            if Instant::now() >= deadline {
                return Err(HermitixError::Network(format!(
                    "应用窗口采集超时（{}s 无应答）",
                    START_APP_TIMEOUT.as_secs()
                )));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if report.outcome != HostCommandOutcome::Accepted {
            return Err(HermitixError::Protocol(format!(
                "主机无法切换采集目标：{}",
                report.detail
            )));
        }
        Ok(())
    }

    /// 管线统计快照（诊断/壳侧状态行）。
    pub fn stats(&self) -> MediaStats {
        self.stats.snapshot()
    }

    /// 存活管线线程数（start 后为 3；stop join 完成后为 0；测试/诊断用）。
    pub fn active_threads(&self) -> usize {
        self.active_threads.load(Ordering::Relaxed)
    }

    /// 会话 ID（4 字节 hex，诊断用）。
    pub fn session_id_hex(&self) -> String {
        self.ctx
            .session_id
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// spawn 包装：线程名 media-*（twin client-* 抽取版改名）；
    /// active_threads 计数 +1，线程体退出时 -1。
    fn spawn_thread(
        &self,
        name: &'static str,
        body: impl FnOnce() + Send + 'static,
    ) -> Result<std::thread::JoinHandle<()>> {
        self.active_threads.fetch_add(1, Ordering::Relaxed);
        let counter = self.active_threads.clone();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                body();
                counter.fetch_sub(1, Ordering::Relaxed);
            })
            .map_err(|e| {
                self.active_threads.fetch_sub(1, Ordering::Relaxed);
                HermitixError::Network(format!("启动线程 {name} 失败: {e}"))
            })
    }
}

impl Drop for MediaSession {
    /// 兜底：忘记 stop 时置停标志，线程在各自节拍窗口内自然退出（≤200ms）。
    /// 不在 Drop 里 join——Drop 可能发生在管线线程自身上下文，join 自己会死锁；
    /// 调用方仍应显式 stop（幂等）拿 join 保证。
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.session_done.store(true, Ordering::Relaxed);
    }
}
