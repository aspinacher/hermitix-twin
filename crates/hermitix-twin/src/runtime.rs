//! 串流运行时（M2-T01 单端口 + M1.1 加密 + PIN + 信任库 + 输入回传）：
//! 握手 / 视频 / 输入全部复用 48010 一个 UDP 端口（对齐设计裁决的单端口语义），
//! 数据报由 `hermitix_transport::secure::stream_kind` 按 magic + stream 字节分流。
//! Host：绑定 48010 → 握手 → 加密捕获发送；同一 socket 上解密回传输入并注入系统。
//! Client：握手 → 校验信任库 → 解密显示；UI 事件经加密通道回传（与视频同一端口）。

use hermitix_audio::{
    frame_from_bytes, frame_to_bytes, AudioCapturer, AudioJitterBuffer, AudioPlayer,
    AUDIO_FRAME_SAMPLES,
};
use hermitix_capture::Capturer;
#[cfg(windows)]
use hermitix_capture::dxgi::DxgiCapturer;
#[cfg(windows)]
use hermitix_capture::gpu::GpuConverter;
use hermitix_core::{consts, tag_payload, unpack_payload, DeviceInfo, HermitixError, InputEvent, MediaKind, Result};
#[cfg(windows)]
use hermitix_media::mf::H264Encoder;
use hermitix_input::Injector;
use hermitix_media::{auto_decoder, auto_encoder, VideoDecoder, VideoEncoder};
use hermitix_session::{HandshakeInitiator, HandshakeResponder, SessionContext, TrustCheck, TrustStore};
use hermitix_transport::secure::{
    stream_kind, SecureAudioReceiver, SecureAudioSender, SecureFrameReceiver, SecureFrameSender,
    SecureInputReceiver, SecureInputSender, StreamKind,
};
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 分发循环读超时（毫秒）：兼顾停止标志响应与延迟。
const DISPATCH_TIMEOUT_MS: u64 = 200;
/// 对端存活判定：超过该时长未收到当前对端的认证输入包（含 keepalive）视为断开。
const PEER_STALE_MS: u64 = 8000;
/// 握手成功后仍无首帧，不能无限黑屏等待。
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
/// 已有画面后长时间无新帧，判定视频流中断并允许重连。
const FRAME_GAP_TIMEOUT: Duration = Duration::from_secs(12);

/// 当前 Unix 毫秒（对端存活时钟用）。
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
/// 音频帧节奏：10ms/帧（与传输格式一致）。
const AUDIO_TICK: Duration = Duration::from_millis(10);

/// 发给 UI 的消息。
#[derive(Debug)]
pub enum UiMessage {
    /// 解码后的视频帧：(frame_id, BGRA8 字节, 宽, 高)。
    /// 载荷按 MediaKind 解出的 BGRA8 直接对应 gdk MemoryTexture 的 B8g8r8a8。
    Frame(u64, Vec<u8>, u32, u32),
    Status(String),
    /// 握手完成 + 会话信息 + 信任校验描述。
    Secured(String),
    /// Host 侧生成的 PIN（需展示给用户，由用户在 Client 输入）。
    Pin(String),
    /// 每秒流统计快照（统计面板数据源）。
    Stats(StreamStats),
    /// 音频子系统状态文本（就绪 / 不可用 / 静音）。
    AudioStatus(String),
    /// Client 音频抖动缓冲水位（毫秒）。
    AudioLevel(u32),
    /// 会话阶段切换：UI 依此切页并更新大状态文本。
    Phase(Phase),
    /// 启动期失败（带类型，UI 决定展示位与文案）。
    Failed(FailKind, String),
    /// 运行期非致命错误（注入失败/解码失败等，仅状态栏提示）。
    Error(String),
}

/// 会话阶段（与交互原型 P1~P4 一一对应）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// 主机：共享已开启，等待客户端（首次进入或上一会话结束）。
    HostWaiting,
    /// 主机：配对校验通过，推流中（P2 后续态）。
    StreamingHost { client: String },
    /// 客户端：连接中（P3 按下连接后）。
    Connecting { target: String },
    /// 客户端：观看中（P4）。
    Watching,
}

/// 启动期失败分类（对应原型 P5 异常态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailKind {
    /// 配对码不一致（握手期校验往返拒绝）。
    PinMismatch,
    /// 连接/校验超时（网络不通、主机未开启、防火墙拦截）。
    Timeout,
    /// 其他错误。
    Other,
}

/// UI 模块使用的失败分类入口（保持 classify_failure 私有实现的稳定封装）。
pub fn classify_failure_public(e: &HermitixError) -> (FailKind, String) {
    classify_failure(e)
}

/// 把领域错误映射为 UI 失败分类与可读文案。
fn classify_failure(e: &HermitixError) -> (FailKind, String) {
    match e {
        HermitixError::PinMismatch => (
            FailKind::PinMismatch,
            "配对码不一致，握手被拒绝——请核对主机界面大字展示的 6 位配对码后重试".into(),
        ),
        HermitixError::Network(m) if is_timeout_message(m) => (
            FailKind::Timeout,
            format!("连接超时：{m}。请确认主机已开启共享；首次使用请检查防火墙是否放行 Hermitix Twin"),
        ),
        other => (FailKind::Other, format!("{other}")),
    }
}

/// accept/handshake 的暂态超时（含 Windows WSAETIMEDOUT / WSAEWOULDBLOCK）。
fn is_timeout_message(message: &str) -> bool {
    let lower = message.to_lowercase();
    message.contains("超时")
        || message.contains("资源暂时不可用")
        || lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("10060")
        || lower.contains("10035")
}

/// 客户端视频看门狗：区分“从未出首帧”和“播放中断”，避免观看页无限等待。
fn video_stall_reason(
    started: Instant, last_decoded: Option<Instant>, now: Instant,
) -> Option<&'static str> {
    match last_decoded {
        None if now.duration_since(started) >= FIRST_FRAME_TIMEOUT => Some(
            "已连接但 10 秒未收到可解码的首帧。请查看主机页的采集/编码状态；本次会话已退出，可修复后重连",
        ),
        Some(last) if now.duration_since(last) >= FRAME_GAP_TIMEOUT => Some(
            "视频流已中断超过 12 秒。请检查网络或主机采集状态后重新连接",
        ),
        _ => None,
    }
}

/// 每秒流统计快照：Host 填推送侧字段，Client 填接收侧 + 音频字段。
#[derive(Debug, Clone, Default)]
pub struct StreamStats {
    /// true = Host 推送侧；false = Client 接收侧。
    pub host: bool,
    /// 每秒编码（Host）/ 渲染（Client）帧数。
    pub fps: f64,
    /// 每秒视频码率（Mbps）。
    pub mbps: f64,
    /// 每秒分片数。
    pub chunks: u64,
    /// Client：每秒检出丢帧数（frame_id 跳变）。
    pub lost: u64,
    /// Client：音频抖动缓冲水位（ms）。
    pub audio_ms: u32,
    /// Client：音频欠载累计次数。
    pub underruns: u64,
}

/// UI 侧发送输入事件的共享句柄。
pub type InputHandle = Arc<Mutex<Option<SecureInputSender>>>;

/// 运行时句柄，Drop 时通知所有线程停止。
pub struct Runtime {
    stop: Arc<AtomicBool>,
    handles: Vec<std::thread::JoinHandle<()>>,
    /// Client 握手成功后填入，UI 通过 send_input 发送事件。
    input_handle: InputHandle,
    /// 播放音量（f32 位模式存 AtomicU32，UI 滑块实时更新）。
    audio_volume: Arc<AtomicU32>,
    /// 音频开关（会话中热切换：采集/播放线程按需出声，线程常驻）。
    audio_on: Arc<AtomicBool>,
    /// 客户端输入/心跳目标（握手成功后由线程写入；keepalive 线程读取）。
    input_target: Arc<Mutex<String>>,
}

impl Runtime {
    pub fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            handles: Vec::new(),
            input_handle: Arc::new(Mutex::new(None)),
            audio_volume: Arc::new(AtomicU32::new(0.8f32.to_bits())),
            audio_on: Arc::new(AtomicBool::new(true)),
            input_target: Arc::new(Mutex::new(format!("127.0.0.1:{}", consts::DEFAULT_PORT))),
        }
    }

    /// 供 UI 获取输入发送句柄。
    pub fn input_handle(&self) -> InputHandle { self.input_handle.clone() }

    /// UI 调用：实时设置播放音量（线性 0.0–1.0，钳位）。
    pub fn set_volume(&self, volume: f32) {
        self.audio_volume.store(volume.clamp(0.0, 4.0).to_bits(), Ordering::Relaxed);
    }

    /// UI 调用：会话中热切换音频（采集/播放线程按需出声，无需重连）。
    pub fn set_audio_enabled(&self, on: bool) {
        self.audio_on.store(on, Ordering::Relaxed);
    }

    /// 当前播放音量（诊断/UI 查询用）。
    #[allow(dead_code)]
    pub fn volume(&self) -> f32 {
        f32::from_bits(self.audio_volume.load(Ordering::Relaxed))
    }

    /// UI 调用：发送一个输入事件（加密回传）。
    pub fn send_input(&self, event: InputEvent, target: &str) -> Result<()> {
        let mut guard = self.input_handle.lock()
            .map_err(|_| HermitixError::Protocol("输入句柄锁被污染".into()))?;
        match guard.as_mut() {
            Some(sender) => sender.send(&event, target),
            None => Err(HermitixError::Protocol("尚未握手，输入通道不可用".into())),
        }
    }

    /// 启动真实 Host：绑定 48010 → 等待握手 → 加密捕获 + 输入注入（复用同一 socket）。
    /// `audio_enabled` 控制握手成功后是否派生音频采集线程（loopback 系统混音）。
    pub fn start_host(
        &mut self, tx: async_channel::Sender<UiMessage>, device: DeviceInfo,
        fps: u32, quality: u8, pin: &str, audio_enabled: bool,
    ) -> Result<()> {
        let stop = self.stop.clone();
        let audio_on = self.audio_on.clone();
        audio_on.store(audio_enabled, Ordering::Relaxed);
        let pin = pin.to_string();
        let tx_cap = tx.clone();
        let stop_cap = stop.clone();
        let h = std::thread::Builder::new().name("host-capture".into()).spawn(move || {
            // 会话循环：一个主机进程服务先后多个客户端——客户端断开/超时后
            // 回到 accept，后续客户端免重启直连（v0.2.4 修复第二客户端连不上）。
            let result = (|| -> Result<()> {
                let socket = Arc::new(UdpSocket::bind(format!("0.0.0.0:{}", consts::DEFAULT_PORT))
                    .map_err(|e| HermitixError::Network(format!("绑定 48010 失败: {e}")))?);
                let responder = HandshakeResponder::with_pin(&pin)?;
                // 把本机 PIN 交给 UI 展示。
                let _ = tx_cap.send(UiMessage::Pin(pin.clone()));
                // 主机页在等待客户端时也应能看到真实桌面，而不是只有黑色画布。
                send_host_preview_snapshot(&tx_cap, quality);

                loop {
                    if stop_cap.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    let _ = tx_cap.send(UiMessage::Status(format!(
                        "主机 {} 等待客户端握手（单端口 48010）…", device.name)));

                    // 容错 accept：上一会话残留包/配对码错误不计失败，继续等。
                    let (ctx, peer, client_name) = loop {
                        if stop_cap.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        socket.set_read_timeout(Some(Duration::from_millis(DISPATCH_TIMEOUT_MS)))
                            .map_err(|e| HermitixError::Network(e.to_string()))?;
                        match responder.accept(&socket) {
                            Ok(v) => break v,
                            Err(HermitixError::Protocol(m)) if m.contains("非法 HELLO") => {
                                continue; // 残留包（旧会话尾巴）
                            }
                            Err(HermitixError::PinMismatch) => {
                                let _ = tx_cap.send(UiMessage::Status(
                                    "有客户端配对码错误，已拒绝（继续等待）".into()));
                                continue;
                            }
                            Err(HermitixError::Network(m)) if is_timeout_message(&m) => {
                                continue; // 轮询停止标志；不完整握手的超时也由下一客户端重试
                            }
                            Err(e) => return Err(e),
                        }
                    };

                    let _ = tx_cap.send(UiMessage::Secured(format!(
                        "与 {} 握手完成，会话 {}", peer, hex4(ctx.session_id))));
                    let _ = tx_cap.send(UiMessage::Phase(Phase::StreamingHost { client: client_name.clone() }));

                    // 每会话生命周期：session_stop 只结束本会话线程组；
                    // last_seen 由输入线程随当前对端的认证包刷新（含 keepalive）。
                    let session_stop = Arc::new(AtomicBool::new(false));
                    let last_seen = Arc::new(AtomicU64::new(now_millis()));

                    // 输入注入子线程（同一 socket 同一 ctx；顺带维护对端存活时钟）。
                    let ctx_in = ctx.clone();
                    let stop_in = stop_cap.clone();
                    let sess_in = session_stop.clone();
                    let seen_in = last_seen.clone();
                    let tx_in = tx_cap.clone();
                    let sock_in = socket.clone();
                    let peer_in = peer.clone();
                    let sess_done = session_stop.clone();
                    let it = std::thread::Builder::new().name("host-input".into()).spawn(move || {
                        let result = run_host_input(
                            stop_in, sess_in, seen_in, sock_in, ctx_in, &peer_in, &tx_in,
                        );
                        // 输入通道异常也意味着本会话不可用，主动结束捕获/音频，避免空推 8 秒。
                        sess_done.store(true, Ordering::Relaxed);
                        if let Err(e) = result {
                            let _ = tx_in.send(UiMessage::Error(format!("输入注入退出: {e}")));
                        }
                    }).map_err(|e| HermitixError::Network(e.to_string()))?;

                    // 音频采集子线程（常驻；开关由 Runtime.audio_on 热门控）。
                    let ctx_a = ctx.clone();
                    let stop_a = stop_cap.clone();
                    let sess_a = session_stop.clone();
                    let tx_a = tx_cap.clone();
                    let sock_a = socket.clone();
                    let peer_a = peer.clone();
                    let flag_a = audio_on.clone();
                    let at = std::thread::Builder::new().name("host-audio".into()).spawn(move || {
                        if let Err(e) = run_host_audio(stop_a, sess_a, sock_a, &peer_a, ctx_a, &tx_a, flag_a) {
                            let _ = tx_a.send(UiMessage::AudioStatus(format!("音频采集退出: {e}")));
                        }
                    }).map_err(|e| HermitixError::Network(e.to_string()))?;

                    let r = run_host_capture(stop_cap.clone(), session_stop.clone(), last_seen.clone(),
                                             socket.clone(), &peer, fps, quality, ctx, &tx_cap);
                    // 无论正常超时还是捕获/网络错误，都先唤醒本 session 的输入与音频线程；
                    // 否则 join 会永久等待，主机无法回到 accept。
                    session_stop.store(true, Ordering::Relaxed);
                    let _ = it.join();
                    let _ = at.join();

                    if stop_cap.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    if let Err(e) = r {
                        let _ = tx_cap.send(UiMessage::Error(format!(
                            "会话异常结束（{e}）——等待下一个客户端连接…")));
                    } else {
                        let _ = tx_cap.send(UiMessage::Status(
                            "客户端断开，会话结束——等待下一个客户端连接…".into()));
                    }
                    let _ = tx_cap.send(UiMessage::Phase(Phase::HostWaiting));
                }
            })();
            if let Err(e) = result {
                let _ = tx_cap.send(UiMessage::Error(format!("Host 线程退出: {e}")));
            }
        }).map_err(|e| HermitixError::Network(e.to_string()))?;
        self.handles.push(h);
        Ok(())
    }

    /// 启动真实 Client：单端口握手 + 信任校验 + 接收显示 + 输入发送器 + 音频播放。
    /// `audio_enabled` 控制握手成功后是否创建音频抖动缓冲并派生播放线程。
    pub fn start_client(
        &mut self, tx: async_channel::Sender<UiMessage>, host_addr: &str, host_name: &str,
        pin: &str, audio_enabled: bool, device_name: &str, jitter_ms: u32,
    ) -> Result<()> {
        let device_name = device_name.to_string();
        let jitter_frames = (jitter_ms / 10).clamp(1, 10) as usize;
        let stop = self.stop.clone();
        let tx_recv = tx.clone();
        let host = host_addr.to_string();
        let name = host_name.to_string();
        let pin = pin.to_string();
        let input_handle = self.input_handle.clone();
        let input_target_for_client = self.input_target.clone();
        let audio_volume = self.audio_volume.clone();
        let audio_on = self.audio_on.clone();
        audio_on.store(audio_enabled, Ordering::Relaxed);
        let h = std::thread::Builder::new().name("client-recv".into()).spawn(move || {
            // 初始连接自动重试（≤3 次，退避 1.5s×次数）：网络抖动容错。
            // 确定性错误（配对码不一致/参数非法/指纹变更）不重试——重试不会变好。
            // 会话建立后（Phase::Watching）不再自动重试：会话中断线重连需要
            // 协议心跳 + 主机重接受循环（预登记 M4，见里程碑 §12 遗留项）。
            let connect_once =
                |tx: &async_channel::Sender<UiMessage>| -> Result<(UdpSocket, SessionContext)> {
                    let socket = bind_preferred("0.0.0.0", consts::DEFAULT_PORT)?;
                    let initiator = HandshakeInitiator::with_pin(&pin)?;
                    let hs_target = format!("{}:{}", host, consts::DEFAULT_PORT);
                    let _ =
                        tx.send(UiMessage::Phase(Phase::Connecting { target: hs_target.clone() }));
                    let ctx = initiator.handshake(&socket, &hs_target, &device_name)?;

                    // 信任库校验（TOFU）。
                    let mut store = TrustStore::load();
                    let device_id = TrustStore::fingerprint(&ctx.peer_pubkey);
                    match store.check(&device_id, &ctx.peer_pubkey) {
                        TrustCheck::Changed { expected, got } => {
                            return Err(HermitixError::Protocol(format!(
                                "对端公钥变更（期望 {expected}，实际 {got}），疑似中间人，已拒绝")));
                        }
                        TrustCheck::New => {
                            store.trust(&device_id, &ctx.peer_pubkey, &name)?;
                            let _ = tx.send(UiMessage::Status(format!(
                                "首次连接，已信任设备指纹 {}",
                                &device_id[..8]
                            )));
                        }
                        TrustCheck::Trusted => {
                            let _ = tx.send(UiMessage::Status(format!(
                                "已信任设备，指纹 {}",
                                &device_id[..8]
                            )));
                        }
                    }
                    Ok((socket, ctx))
                };

            let mut attempt = 0u32;
            let established = loop {
                attempt += 1;
                match connect_once(&tx_recv) {
                    Ok(v) => break Ok(v),
                    Err(e) => {
                        let retryable = matches!(&e, HermitixError::Network(_))
                            && attempt < 3
                            && !stop.load(Ordering::Relaxed);
                        if !retryable {
                            break Err(e);
                        }
                        let _ = tx_recv.send(UiMessage::Status(format!(
                            "第 {attempt} 次连接失败（{e}）；1.5 秒后自动重试…"
                        )));
                        std::thread::sleep(Duration::from_millis(1500 * u64::from(attempt)));
                    }
                }
            };

            let result = established.and_then(|(socket, ctx)| {
                let _ = tx_recv.send(UiMessage::Secured(format!(
                    "已连接 {host}，会话 {}",
                    hex4(ctx.session_id)
                )));

                // 输入发送器（目标 = host 的 48010，与视频同一端口，共享同一 socket）。
                let sock = Arc::new(socket);
                let sender = SecureInputSender::shared(sock.clone(), ctx.clone());
                *input_handle.lock().unwrap() = Some(sender);
                *input_target_for_client.lock().unwrap() =
                    format!("{}:{}", host, consts::DEFAULT_PORT);
                let _ = tx_recv.send(UiMessage::Status(format!(
                    "输入回传已就绪 → {host}:{}",
                    consts::DEFAULT_PORT
                )));

                // 音频播放线程（常驻；开关由 audio_on 热门控，关闭期间写静音保时钟连续）。
                let mut audio_handles = Vec::new();
                let mut keepalive_handles = Vec::new();
                let session_done = Arc::new(AtomicBool::new(false));
                let jitter = Arc::new(Mutex::new(AudioJitterBuffer::with_limits(
                    jitter_frames,
                    jitter_frames * 4,
                )));
                let audio_on_flag = audio_on.clone();
                {
                    let stop_a = stop.clone();
                    let jitter_a = jitter.clone();
                    let vol_a = audio_volume.clone();
                    let tx_a = tx_recv.clone();
                    let flag_a = audio_on_flag.clone();
                    let done_a = session_done.clone();
                    let at = std::thread::Builder::new()
                        .name("client-audio".into())
                        .spawn(move || {
                            if let Err(e) =
                                run_client_audio(stop_a, done_a, jitter_a, vol_a, &tx_a, flag_a)
                            {
                                let _ = tx_a.send(UiMessage::AudioStatus(format!(
                                    "音频播放退出: {e}"
                                )));
                            }
                        })
                        .map_err(|e| HermitixError::Network(e.to_string()))?;
                    audio_handles.push(at);
                }
                let _ = tx_recv.send(UiMessage::Phase(Phase::Watching));

                // keepalive 心跳线程：每 2s 经同一加密输入通道发 Keepalive，
                // 供主机做对端存活检测（超过 8s 无认证输入包 → 会话结束、回到 accept）。
                {
                    let stop_k = stop.clone();
                    let done_k = session_done.clone();
                    let ih = input_handle.clone();
                    let target_k = input_target_for_client.clone();
                    let kt = std::thread::Builder::new().name("client-keepalive".into()).spawn(move || {
                        loop {
                            if stop_k.load(Ordering::Relaxed) || done_k.load(Ordering::Relaxed) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(2000));
                            if stop_k.load(Ordering::Relaxed) || done_k.load(Ordering::Relaxed) {
                                break;
                            }
                            let target = target_k.lock().unwrap().clone();
                            if let Ok(mut guard) = ih.lock() {
                                if let Some(sender) = guard.as_mut() {
                                    let _ = sender.send(&hermitix_core::InputEvent::Keepalive, &target);
                                } else {
                                    break;
                                }
                            }
                        }
                    }).map_err(|e| HermitixError::Network(e.to_string()))?;
                    keepalive_handles.push(kt);
                }

                let r = run_client_frames(stop, sock, ctx, &tx_recv, Some((jitter, audio_on_flag)));
                session_done.store(true, Ordering::Relaxed);
                for at in audio_handles {
                    let _ = at.join();
                }
                for kt in keepalive_handles {
                    let _ = kt.join();
                }
                r
            });
            if let Err(e) = result {
                let (kind, msg) = classify_failure(&e);
                let _ = tx_recv.send(UiMessage::Failed(kind, msg));
            }
        }).map_err(|e| HermitixError::Network(e.to_string()))?;

        self.handles.push(h);
        Ok(())
    }

    /// 停止所有线程。
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        *self.input_handle.lock().unwrap() = None;
        for h in self.handles.drain(..) { let _ = h.join(); }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) { self.stop(); }
}

/// 等待连接时抓取一张真实桌面供主机页预览。预览失败不阻止客户端尝试连接，
/// 但必须把原因显示出来，不再用无说明的黑色画布掩盖采集故障。
fn send_host_preview_snapshot(tx: &async_channel::Sender<UiMessage>, quality: u8) {
    let result = Capturer::new(quality)
        .and_then(|mut capturer| capturer.capture_rgba_scaled(1280));
    match result {
        Ok((rgba, w, h)) => {
            let _ = tx.send(UiMessage::Frame(0, rgba_to_bgra(&rgba), w, h));
        }
        Err(e) => {
            let _ = tx.send(UiMessage::Status(format!(
                "本机预览采集失败：{e}。请检查桌面会话/锁屏状态，客户端连接后会再次尝试采集"
            )));
        }
    }
}

/// RGBA → BGRA（主机本机预览用：捕获输出为 RGBA，GDK 纹理要 B8g8r8a8）。
fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut bgra = rgba.to_vec();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    bgra
}

/// 单端口绑定：优先固定端口（对外可发现/可连），被占用则回退临时端口。
/// 回环演示中 Client 与 Host 同机，Host 已占 48010，Client 自动走临时端口。
fn bind_preferred(ip: &str, port: u16) -> Result<UdpSocket> {
    UdpSocket::bind(format!("{ip}:{port}"))
        .or_else(|_| UdpSocket::bind(format!("{ip}:0")))
        .map_err(|e| HermitixError::Network(format!("绑定 {ip}:{port} 失败: {e}")))
}

/// GPU 捕获是实验 opt-in：初始化成功并不等于真实驱动能持续产出可解码帧。
#[cfg(windows)]
fn gpu_capture_enabled() -> bool {
    std::env::var("HT_GPU").is_ok_and(|value| value == "1")
}

/// Host 捕获循环（默认 CPU 兼容路径；HT_GPU=1 时启用三级 GPU 链）：
/// - Tier1 GPU 纹理直送：DXGI 桌面纹理 → VideoProcessor 缩放/色彩转换 →
///   MF H.264 编码器 D3D 纹理样本（零 CPU 像素拷贝，编码器 D3D-aware 时）；
/// - Tier2 GPU 转换 + NV12 回读：编码器非 D3D-aware 时回读喂 CPU 样本
///   （缩放/色彩转换仍在 GPU，省掉 GDI 捕获与 CPU resize）；
/// - Tier3 现有 GDI 捕获 + CPU resize + 软编（任何一级中断/不可用即降级）。
/// 非 Windows 平台直接走 CPU 路径。
fn run_host_capture(
    stop: Arc<AtomicBool>, session_stop: Arc<AtomicBool>, last_seen: Arc<AtomicU64>,
    socket: Arc<UdpSocket>, target: &str, fps: u32, quality: u8,
    ctx: SessionContext, tx: &async_channel::Sender<UiMessage>,
) -> Result<()> {
    #[cfg(windows)]
    {
        // v0.2.5 可靠性优先：部分 DXGI/硬件 MFT 组合可初始化但持续不产帧。
        // 默认走每次主动抓屏的 CPU 兼容路径；GPU 仅显式实验启用。
        if !gpu_capture_enabled() {
            let _ = tx.send(UiMessage::Status(
                "使用 CPU 兼容捕获（默认可靠路径；HT_GPU=1 可实验启用 GPU）".into()));
        } else if let Ok(encoder) = H264Encoder::new(quality) {
            match HostGpu::start(encoder) {
                Ok(pipe) => {
                    let r = host_gpu_loop(
                        pipe, stop.clone(), session_stop.clone(), last_seen.clone(),
                        socket.clone(), target, fps, ctx.clone(), tx,
                    );
                    match r {
                        Ok(()) => return Ok(()),
                        Err(e) => {
                            let _ = tx.send(UiMessage::Status(format!(
                                "GPU 管线中断，回退 CPU 路径（{e}）")));
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(UiMessage::Status(format!(
                        "GPU 管线不可用，回退 CPU 路径（{e}）")));
                }
            }
        }
    }
    host_cpu_loop(stop, session_stop, last_seen, socket, target, fps, quality, ctx, tx)
}

/// Host CPU 捕获路径（Tier3，全平台）：抓屏→缩放→按 MediaKind 编码→加密分片发送
/// （目标=握手来源地址）。编码器由 `auto_encoder` 能力探测：Windows MF H.264
/// （含硬件）优先，JPEG 软编回退。
fn host_cpu_loop(
    stop: Arc<AtomicBool>, session_stop: Arc<AtomicBool>, last_seen: Arc<AtomicU64>,
    socket: Arc<UdpSocket>, target: &str, fps: u32, quality: u8,
    ctx: SessionContext, tx: &async_channel::Sender<UiMessage>,
) -> Result<()> {
    let mut capturer = Capturer::new(quality)?;
    let mut encoder = auto_encoder(quality);
    let mut encoder_started = Instant::now();
    let mut encoder_has_output = false;
    let mut sender = SecureFrameSender::shared(socket, ctx);
    let interval = Duration::from_millis(1000 / fps.max(1) as u64);
    let mut ticker = HostTicker::new();
    let caps = hermitix_media::encoder_capabilities().join(" / ");
    let _ = tx.send(UiMessage::Status(format!(
        "加密捕获开始: {}x{}，编码器 {}（能力: {}）",
        capturer.size().0, capturer.size().1, encoder.name(), caps)));
    let mut preview_tick = 0u64;
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        if now_millis().saturating_sub(last_seen.load(Ordering::Relaxed)) > PEER_STALE_MS {
            let _ = tx.send(UiMessage::Status(
                "客户端超时未活动，本会话结束——等待重连或新客户端…".into()));
            return Ok(());
        }
        let t0 = Instant::now();
        let (rgba, w, h) = capturer.capture_rgba_scaled(1280)?;
        let mut encoded = encoder.encode(&rgba, w, h);
        let stalled = matches!(&encoded, Ok((_, media)) if media.is_empty())
            && !encoder_has_output
            && encoder_started.elapsed() >= Duration::from_secs(2);
        if encoded.is_err() || stalled {
            let reason = match &encoded {
                Err(e) => format!("编码失败：{e}"),
                Ok(_) => "连续 2 秒未产出视频帧".into(),
            };
            let _ = tx.send(UiMessage::Status(format!(
                "{} 不可用（{reason}），自动切换 JPEG 兼容编码", encoder.name())));
            encoder = Box::new(hermitix_media::encoder::JpegEncoder::new(quality));
            encoder_started = Instant::now();
            encoder_has_output = false;
            encoded = encoder.encode(&rgba, w, h);
        }
        let (kind, media) = encoded?;
        let used = t0.elapsed();
        if !media.is_empty() {
            encoder_has_output = true;
            let payload = tag_payload(kind, &media);
            let (fid, chunk_n) = sender.send_frame(&payload, target)?;
            ticker.tick(payload.len(), chunk_n, fid, tx);
            preview_tick += 1;
            if preview_tick % 20 == 1 {
                let bgra = rgba_to_bgra(&rgba);
                let _ = tx.send(UiMessage::Frame(0, bgra, w as u32, h as u32));
            }
        }
        if used < interval { std::thread::sleep(interval - used); }
    }
    Ok(())
}

/// GPU Host 管线（Windows，Tier1/Tier2）：DXGI 捕获器 + VideoProcessor 转换器 +
/// MF H.264 编码器。`texture` = Tier1 纹理直送；false = Tier2 NV12 回读
/// （编码器非 D3D-aware）。分辨率变化时重建转换器（编码器按尺寸自动重配）。
#[cfg(windows)]
struct HostGpu {
    dx: DxgiCapturer,
    conv: Option<GpuConverter>,
    in_size: (u32, u32),
    out_size: (u32, u32),
    encoder: H264Encoder,
    texture: bool,
}

#[cfg(windows)]
impl HostGpu {
    /// 探测并组装 GPU 管线；任一级不可用即 Err（上层回退 CPU 路径）。
    fn start(mut encoder: H264Encoder) -> Result<Self> {
        let mut dx = DxgiCapturer::new()?;
        let in_size = dx.current_size();
        let out_size = target_size(in_size.0, in_size.1);
        let texture = encoder.enable_d3d(dx.d3d_device());
        let conv = GpuConverter::new(
            dx.d3d_device(), dx.d3d_context(),
            in_size.0, in_size.1, out_size.0, out_size.1,
        )?;
        Ok(Self { dx, conv: Some(conv), in_size, out_size, encoder, texture })
    }
}

/// GPU Host 主循环：取 GPU 桌面纹理 → VP 转换 NV12 → MF 编码 → 加密分片发送。
/// 桌面纹理的 DXGI 生命周期约束：VP Blt 与编码必须在 release_frame 前完成
/// （resource 纹理仅在两次 ReleaseFrame 之间有效）。
#[cfg(windows)]
fn host_gpu_loop(
    mut pipe: HostGpu, stop: Arc<AtomicBool>, session_stop: Arc<AtomicBool>,
    last_seen: Arc<AtomicU64>, socket: Arc<UdpSocket>, target: &str,
    fps: u32, ctx: SessionContext, tx: &async_channel::Sender<UiMessage>,
) -> Result<()> {
    let interval = Duration::from_millis(1000 / fps.max(1) as u64);
    let mut sender = SecureFrameSender::shared(socket, ctx);
    let mut ticker = HostTicker::new();
    let caps = hermitix_media::encoder_capabilities().join(" / ");
    let path = if pipe.texture { "GPU 纹理直送" } else { "GPU VP 转换 + NV12 回读" };
    let _ = tx.send(UiMessage::Status(format!(
        "加密捕获开始: {}x{}，{}，编码器 {}（能力: {}）",
        pipe.out_size.0, pipe.out_size.1, path, pipe.encoder.name(), caps)));
    let mut preview_tick = 0u64;
    let mut last_gpu_output = Instant::now();
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        if last_gpu_output.elapsed() >= Duration::from_secs(2) {
            return Err(HermitixError::Capture(
                "GPU 连续 2 秒未产出新帧（静止桌面或编码器不产出），切换 CPU".into(),
            ));
        }
        if now_millis().saturating_sub(last_seen.load(Ordering::Relaxed)) > PEER_STALE_MS {
            let _ = tx.send(UiMessage::Status(
                "客户端超时未活动，本会话结束——等待重连或新客户端…".into()));
            return Ok(());
        }
        let t0 = Instant::now();
        let tex = match pipe.dx.frame_texture() {
            Ok(Some(t)) => t,
            Ok(None) => { std::thread::sleep(Duration::from_millis(3)); continue; }
            Err(e) => return Err(e),
        };
        // 分辨率切换：转换器 CONTENT_DESC 绑定输入尺寸，必须重建（编码器自动重配）。
        let cur = pipe.dx.current_size();
        if cur != pipe.in_size || pipe.conv.is_none() {
            let out = target_size(cur.0, cur.1);
            match GpuConverter::new(
                pipe.dx.d3d_device(), pipe.dx.d3d_context(),
                cur.0, cur.1, out.0, out.1,
            ) {
                Ok(c) => {
                    pipe.conv = Some(c);
                    pipe.in_size = cur;
                    pipe.out_size = out;
                    let _ = tx.send(UiMessage::Status(format!(
                        "分辨率变化 → GPU 管线重建（输入 {cur:?} → 输出 {out:?}）")));
                }
                Err(e) => return Err(e),
            }
        }
        let (tw, th) = pipe.out_size;
        // GPU 转换：环池纹理引用（编码器持有期由 4 环池隔离）。
        let nv12 = pipe.conv.as_mut()
            .ok_or_else(|| HermitixError::Capture("GPU 转换器缺失".into()))?
            .convert(&tex)?;
        // 编码：Tier1 纹理直送；失败降级 Tier2 NV12 回读（CPU 样本）。
        let media = if pipe.texture {
            match pipe.encoder.encode_texture(nv12, tw, th) {
                Ok(m) => m,
                Err(e) => {
                    let _ = tx.send(UiMessage::Status(format!(
                        "GPU 纹理编码失败，降级 NV12 回读（{e}）")));
                    pipe.texture = false;
                    tier2_encode(&mut pipe, tw, th)?
                }
            }
        } else {
            tier2_encode(&mut pipe, tw, th)?
        };
        pipe.dx.release_frame();
        let used = t0.elapsed();
        if !media.is_empty() {
            last_gpu_output = Instant::now();
            let payload = tag_payload(MediaKind::H264, &media);
            let (fid, chunk_n) = sender.send_frame(&payload, target)?;
            ticker.tick(payload.len(), chunk_n, fid, tx);
            // 主机本机预览：约每 20 帧回读一帧送 UI（NV12→BGRA），让投屏方
            // 也能看到画面（单人试用/自检场景），带宽零成本（不进网络）。
            preview_tick += 1;
            if preview_tick % 20 == 1 {
                if let Ok((bytes, _pitch)) =
                    pipe.conv.as_mut().expect("GPU 转换器缺失").readback_nv12()
                {
                    let (tw, th) = pipe.out_size;
                    let y_len = (tw * th) as usize;
                    if bytes.len() >= y_len + y_len / 2 {
                        let bgra = hermitix_media::nv12::nv12_to_bgra(
                            &bytes[..y_len], &bytes[y_len..y_len + y_len / 2], tw, th);
                        let _ = tx.send(UiMessage::Frame(0, bgra, tw, th));
                    }
                }
            }
        }
        if used < interval { std::thread::sleep(interval - used); }
    }
    Ok(())
}

/// Tier2 编码：NV12 回读（GPU→CPU）→ CPU 样本编码。
#[cfg(windows)]
fn tier2_encode(pipe: &mut HostGpu, tw: u32, th: u32) -> Result<Vec<u8>> {
    let (bytes, _pitch) = pipe.conv.as_mut()
        .ok_or_else(|| HermitixError::Capture("GPU 转换器缺失".into()))?
        .readback_nv12()?;
    pipe.encoder.encode_nv12(&bytes, tw, th)
}

/// 流目标尺寸：超过 1280 宽等比缩窄；宽高取偶（NV12 要求）。
fn target_size(w: u32, h: u32) -> (u32, u32) {
    let (w, h) = if w > 1280 { (1280u32, h * 1280 / w) } else { (w, h) };
    (w & !1, h & !1)
}

/// Host 侧每秒统计上报器（GPU/CPU 路径共用）：攒帧数/字节/分片数，每秒一次
/// Stats + Status 上报（发送失败静默——UI 通道关闭时不应影响管线）。
struct HostTicker {
    frames: u64,
    bytes: u64,
    chunks: u64,
    last: Instant,
}

impl HostTicker {
    fn new() -> Self {
        Self { frames: 0, bytes: 0, chunks: 0, last: Instant::now() }
    }

    fn tick(
        &mut self,
        payload_len: usize,
        chunk_n: u16,
        fid: u64,
        tx: &async_channel::Sender<UiMessage>,
    ) {
        self.frames += 1;
        self.bytes += payload_len as u64;
        self.chunks += chunk_n as u64;
        let now = Instant::now();
        let elapsed = now.duration_since(self.last);
        if elapsed < Duration::from_secs(1) { return; }
        let secs = elapsed.as_secs_f64().max(1e-6);
        let _ = tx.send(UiMessage::Stats(StreamStats {
            host: true,
            fps: self.frames as f64 / secs,
            mbps: self.bytes as f64 * 8.0 / secs / 1e6,
            chunks: self.chunks,
            ..Default::default()
        }));
        let _ = tx.send(UiMessage::Status(format!(
            "Host 加密推送 {:.1} fps（帧 #{fid}，分片 {}/s）",
            self.frames as f64 / secs, self.chunks)));
        self.last = now;
        self.frames = 0;
        self.bytes = 0;
        self.chunks = 0;
    }
}

/// Client 分发循环：同一 socket 收包 → 按 stream_kind 分流：
/// 视频分片重组解密 → 按 MediaKind 解码 → BGRA8 → UI；音频分片 → 抖动缓冲。
/// `jitter` 为 Some 时启用音频通道（分发与视频共用同一 UDP 端口）。
/// 解码器按 MediaKind 懒创建并跨帧复用（H.264 解码器需维持参考帧/SPS 状态）。
fn run_client_frames(
    stop: Arc<AtomicBool>, socket: Arc<UdpSocket>, ctx: SessionContext,
    tx: &async_channel::Sender<UiMessage>,
    jitter: Option<(Arc<Mutex<AudioJitterBuffer>>, Arc<AtomicBool>)>,
) -> Result<()> {
    let mut receiver = SecureFrameReceiver::detached(ctx.clone());
    let mut audio_rx = jitter.as_ref().map(|_| SecureAudioReceiver::detached(ctx));
    let mut jpeg_dec: Option<Box<dyn VideoDecoder>> = None;
    let mut h264_dec: Option<Box<dyn VideoDecoder>> = None;
    socket.set_read_timeout(Some(Duration::from_millis(DISPATCH_TIMEOUT_MS)))
        .map_err(|e| HermitixError::Network(e.to_string()))?;
    let _ = tx.send(UiMessage::Status("加密 Client 已监听（单端口 48010）".into()));
    let mut buf = vec![0u8; 65535];
    let mut last_stat = Instant::now();
    let mut frames = 0u64;
    let mut lost = 0u64;
    let mut bytes = 0u64;
    let mut prev_fid: Option<u64> = None;
    let mut audio_frames = 0u64;
    let mut decoder_named = false;
    let started = Instant::now();
    let mut last_decoded: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        if let Some(reason) = video_stall_reason(started, last_decoded, Instant::now()) {
            return Err(HermitixError::Network(reason.into()));
        }
        let (n, _) = match socket.recv_from(&mut buf) {
            Ok(v) => v,
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
                || e.kind() == std::io::ErrorKind::TimedOut => continue,
            Err(e) => return Err(HermitixError::Network(format!("接收加密帧失败: {e}"))),
        };
        // 音频分流：解密 → 抖动缓冲（seq = 音频帧号，晚到/空洞由缓冲处理）。
        if let Some(audio_rx) = audio_rx.as_mut() {
            if stream_kind(&buf[..n]) == StreamKind::Audio {
                if let Some((seq, plain)) = audio_rx.feed_packet(&buf[..n]) {
                    audio_frames += 1;
                    if let Some((jb, gate)) = jitter.as_ref() {
                        // 音频关闭期间不填缓冲（水位停滞），开启后从新帧继续。
                        if gate.load(Ordering::Relaxed) {
                            if let Ok(mut jb) = jb.lock() {
                                jb.push(seq, frame_from_bytes(&plain));
                            }
                        }
                    }
                    if audio_frames % 100 == 0 {
                        let level = jitter.as_ref()
                            .and_then(|(j, _)| j.lock().ok().map(|g| g.level_ms()))
                            .unwrap_or(0);
                        let _ = tx.send(UiMessage::AudioLevel(level));
                    }
                }
                continue;
            }
        }
        if let Some((fid, payload)) = receiver.feed_packet(&buf[..n]) {
            bytes += payload.len() as u64;
            let (kind, data) = match unpack_payload(&payload) {
                Some(v) => v,
                None => {
                    let _ = tx.send(UiMessage::Error("视频载荷格式非法（缺 MediaKind 标签）".into()));
                    continue;
                }
            };
            let slot = match kind {
                MediaKind::Jpeg => &mut jpeg_dec,
                MediaKind::H264 => &mut h264_dec,
            };
            if slot.is_none() { *slot = Some(auto_decoder(kind)); }
            if let Some(dec) = slot.as_mut() {
                // 首帧时上报解码器（编码器指示，统计面板常驻信息）。
                if !decoder_named {
                    decoder_named = true;
                    let _ = tx.send(UiMessage::Status(format!(
                        "加密 Client 接收中（解码器 {}）", dec.name())));
                }
                match dec.decode(data) {
                    Ok(Some((w, h, bgra))) => {
                        last_decoded = Some(Instant::now());
                        // frame_id 跳变 = 丢帧（分片丢失/解密失败/超时清除）。
                        if let Some(p) = prev_fid {
                            if fid > p + 1 { lost += fid - p - 1; }
                        }
                        prev_fid = Some(fid);
                        frames += 1;
                        if last_stat.elapsed() >= Duration::from_secs(1) {
                            let secs = last_stat.elapsed().as_secs_f64();
                            let (audio_ms, underruns) = jitter
                                .as_ref()
                                .and_then(|(j, _)| j.lock().ok())
                                .map(|g| {
                                    let s = g.stats();
                                    (g.level_ms(), s.underruns)
                                })
                                .unwrap_or((0, 0));
                            let _ = tx.send(UiMessage::Stats(StreamStats {
                                host: false,
                                fps: frames as f64 / secs,
                                mbps: bytes as f64 * 8.0 / secs / 1e6,
                                chunks: 0,
                                lost,
                                audio_ms,
                                underruns,
                            }));
                            last_stat = Instant::now();
                            frames = 0;
                            lost = 0;
                            bytes = 0;
                        }
                        let _ = tx.send(UiMessage::Frame(fid, bgra, w, h));
                    }
                    Ok(None) => {}
                    Err(e) => {
                        let _ = tx.send(UiMessage::Error(format!(
                            "{} 解码失败: {e}", kind.label())));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Host 输入分发循环：同一 socket 收包 → 输入事件解密 → 注入系统。
fn run_host_input(
    stop: Arc<AtomicBool>, session_stop: Arc<AtomicBool>, last_seen: Arc<AtomicU64>,
    socket: Arc<UdpSocket>, ctx: SessionContext, peer: &str,
    tx: &async_channel::Sender<UiMessage>,
) -> Result<()> {
    let expected_peer = peer.parse::<std::net::SocketAddr>()
        .map_err(|e| HermitixError::Protocol(format!("非法对端地址 {peer}: {e}")))?;
    let mut receiver = SecureInputReceiver::detached(ctx);
    let mut injector = Injector::new()?;
    socket.set_read_timeout(Some(Duration::from_millis(DISPATCH_TIMEOUT_MS)))
        .map_err(|e| HermitixError::Network(e.to_string()))?;
    let _ = tx.send(UiMessage::Status("输入注入已就绪（单端口）".into()));
    let mut buf = vec![0u8; 4096];
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        let (n, from) = match socket.recv_from(&mut buf) {
            Ok(v) => v,
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
                || e.kind() == std::io::ErrorKind::TimedOut => continue,
            Err(e) => return Err(HermitixError::Network(format!("接收加密输入失败: {e}"))),
        };
        // 仅当前对端且 AEAD 认证通过的输入包刷新存活时钟；旧会话尾巴、
        // 其他来源的噪声包不能阻止超时回收。
        if from != expected_peer {
            continue;
        }
        if let Some(event) = receiver.feed_packet(&buf[..n]) {
            last_seen.store(now_millis(), Ordering::Relaxed);
            if let Err(e) = injector.apply(&event) {
                let _ = tx.send(UiMessage::Error(format!("注入失败: {e}")));
            }
        }
    }
    Ok(())
}

fn hex4(b: [u8; 4]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

/// Host 音频采集线程：WASAPI loopback（系统混音）→ 定长 10ms PCM → 加密分片发送。
/// read_frame 返回 None = 当前无音频活动（静默期不上传，省带宽；Client 侧补静音）。
fn run_host_audio(
    stop: Arc<AtomicBool>, session_stop: Arc<AtomicBool>, socket: Arc<UdpSocket>, target: &str,
    ctx: SessionContext, tx: &async_channel::Sender<UiMessage>,
    audio_on: Arc<AtomicBool>,
) -> Result<()> {
    let mut capturer = AudioCapturer::new()?;
    let fmt = capturer.device_format();
    let _ = tx.send(UiMessage::AudioStatus(format!(
        "音频采集中（loopback {}Hz {}ch，48k 立体声 i16/10ms）",
        fmt.sample_rate, fmt.channels)));
    let mut sender = SecureAudioSender::shared(socket, ctx);
    let mut frames = 0u64;
    let mut last_stat = Instant::now();
    while !stop.load(Ordering::Relaxed) && !session_stop.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        if !audio_on.load(Ordering::Relaxed) {
            // 关闭期间保持读时钟（丢弃样本），恢复时无陈旧数据突刺。
            let _ = capturer.read_frame();
            std::thread::sleep(AUDIO_TICK);
            continue;
        }
        match capturer.read_frame() {
            Ok(Some(frame)) => {
                sender.send_frame(&frame_to_bytes(&frame), target)?;
                frames += 1;
            }
            Ok(None) => { /* 静默/未到周期：稍等再读 */ }
            Err(e) => {
                let _ = tx.send(UiMessage::Error(format!("音频采集失败: {e}")));
                break;
            }
        }
        if last_stat.elapsed() >= Duration::from_secs(1) {
            let f = frames as f64 / last_stat.elapsed().as_secs_f64();
            let _ = tx.send(UiMessage::AudioStatus(format!("音频推送 {f:.1} fps")));
            last_stat = Instant::now(); frames = 0;
        }
        // 节奏控制：一帧 10ms；读耗时超过则立即继续（追帧）。
        let used = t0.elapsed();
        if used < AUDIO_TICK { std::thread::sleep(AUDIO_TICK - used); }
    }
    Ok(())
}

/// Client 音频播放线程：抖动缓冲 pop → WASAPI 渲染（独立 10ms 节奏）。
/// 欠载/未起播时写静音，保持设备时钟连续；音量由 UI 经 AtomicU32 实时调整。
fn run_client_audio(
    stop: Arc<AtomicBool>, session_done: Arc<AtomicBool>,
    jitter: Arc<Mutex<AudioJitterBuffer>>,
    volume: Arc<AtomicU32>, tx: &async_channel::Sender<UiMessage>,
    audio_on: Arc<AtomicBool>,
) -> Result<()> {
    let mut player = AudioPlayer::new()?;
    let _ = tx.send(UiMessage::AudioStatus("音频播放中（默认输出设备）".into()));
    let silence = vec![0i16; AUDIO_FRAME_SAMPLES];
    let mut last_level = Instant::now();
    while !stop.load(Ordering::Relaxed) && !session_done.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        let gain = f32::from_bits(volume.load(Ordering::Relaxed));
        let frame = if !audio_on.load(Ordering::Relaxed) {
            // 关闭期间：不消费缓冲（防清空）、写静音保设备时钟连续。
            None
        } else {
            let mut jb = jitter.lock()
                .map_err(|_| HermitixError::Protocol("音频抖动缓冲锁被污染".into()))?;
            jb.pop()
        };
        if let Err(e) = player.write_frame(&frame.unwrap_or_else(|| silence.clone()), gain) {
            let _ = tx.send(UiMessage::Error(format!("音频播放失败: {e}")));
            break;
        }
        if last_level.elapsed() >= Duration::from_millis(500) {
            let level = jitter.lock().map(|g| g.level_ms()).unwrap_or(0);
            let _ = tx.send(UiMessage::AudioLevel(level));
            last_level = Instant::now();
        }
        let used = t0.elapsed();
        if used < AUDIO_TICK { std::thread::sleep(AUDIO_TICK - used); }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_watchdog_distinguishes_first_frame_and_playback_stall() {
        let started = Instant::now();
        assert_eq!(video_stall_reason(started, None, started), None);
        assert!(video_stall_reason(started, None, started + FIRST_FRAME_TIMEOUT)
            .is_some_and(|reason| reason.contains("首帧")));

        let decoded = started + Duration::from_secs(2);
        assert_eq!(video_stall_reason(started, Some(decoded), decoded), None);
        assert!(video_stall_reason(started, Some(decoded), decoded + FRAME_GAP_TIMEOUT)
            .is_some_and(|reason| reason.contains("中断")));
        // 有新解码帧后，首帧超时不能误杀正常会话。
        assert_eq!(
            video_stall_reason(started, Some(decoded), started + FIRST_FRAME_TIMEOUT),
            None
        );
    }
}
